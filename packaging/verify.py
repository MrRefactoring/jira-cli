import hashlib
import json
from pathlib import Path
import sys
import tarfile
import tomllib


dist = Path("dist")
license_lines = Path("LICENSE").read_bytes().splitlines()
manifest = json.loads(Path("npm/package.json").read_text())
version = manifest["version"]
cargo = tomllib.loads(Path("Cargo.toml").read_text())
assert cargo["workspace"]["package"]["version"] == version
assert not sys.argv[1:] or sys.argv[1] in ("", version)
targets = manifest["optionalDependencies"]
assert len(targets) == 8
expected = set()


def verify_package(name):
    filename = f"{name[1:].replace('/', '-')}-{version}.tgz"
    expected.add(filename)
    with tarfile.open(dist / filename) as package:
        info = json.load(package.extractfile("package/package.json"))
        assert (info["name"], info["version"]) == (name, version)
        assert package.extractfile("package/LICENSE").read().splitlines() == license_lines
        if name == manifest["name"]:
            assert info["optionalDependencies"] == targets
            for launcher in info["bin"].values():
                assert package.getmember("package/" + launcher).isfile()
            return
        target = name.removeprefix(manifest["name"] + "-")
        platform, cpu, *libc = target.split("-")
        assert info["os"] == [platform] and info["cpu"] == [cpu]
        if libc:
            assert info["libc"] == ["glibc" if libc == ["gnu"] else "musl"]
        archive = f"jira-cli-{version}-{target}.tar.gz"
        expected.add(archive)
        suffix = ".exe" if platform == "win32" else ""
        with tarfile.open(dist / archive) as native:
            for command in ("jira", "jrs"):
                member = native.getmember(command + suffix)
                assert member.isfile() and member.size > 0
                assert suffix or member.mode & 0o111
            assert native.extractfile("LICENSE").read().splitlines() == license_lines
            assert native.extractfile("jira" + suffix).read() == package.extractfile("package/bin/jira" + suffix).read()


for name, requirement in targets.items():
    assert requirement == version
    verify_package(name)
verify_package(manifest["name"])
assert {p.name for p in dist.iterdir()} == expected
with (dist / "SHA256SUMS").open("w") as sums:
    for name in sorted(expected):
        with (dist / name).open("rb") as file:
            print(hashlib.file_digest(file, "sha256").hexdigest(), name, sep="  ", file=sums)
