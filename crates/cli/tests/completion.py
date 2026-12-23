import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path


binaries = Path(sys.argv[1]).resolve()
checks = {
    "bash": [
        "--noprofile", "--norc", "-c",
        'source ~/.bashrc; COMP_WORDS=("$1" api cloud issues get --fi); COMP_CWORD=5; '
        'COMP_TYPE=9; "_clap_complete_$1"; printf "%s\\n" "${COMPREPLY[@]}"',
        "completion",
    ],
    "zsh": [
        "-f", "-c",
        'source ~/.zshrc; words=("$1" api cloud issues get --fi); CURRENT=6; '
        '_describe() { print -l -- "$other[@]"; }; "_clap_dynamic_completer_$1"',
        "completion",
    ],
    "fish": ["-c", 'complete -C "$argv[1] api cloud issues get --fi"'],
    "powershell": [
        "-NoLogo", "-NonInteractive", "-Command",
        '$line = "$env:TEST_BIN api cloud issues get --fi"; '
        '(TabExpansion2 $line $line.Length).CompletionMatches.CompletionText',
    ],
}

for shell, command in checks.items():
    executable = shutil.which("pwsh" if shell == "powershell" else shell)
    if not executable:
        print("Skipped", shell)
        continue
    with tempfile.TemporaryDirectory(prefix="jira shell ") as home:
        env = dict(HOME=home, SHELL=executable, POWERSHELL_TELEMETRY_OPTOUT="1",
                   PATH=str(binaries) + os.pathsep + os.environ["PATH"])
        args = ["jira", "completion", "install", "--shell", shell, "--yes"]
        if shell == "bash":
            args.append("--activate")
        subprocess.run(args, cwd=home, env=env, check=True, stdout=subprocess.PIPE)
        for name in ("jira", "jrs"):
            argv = [executable, *command]
            if shell != "powershell":
                argv.append(name)
            output = subprocess.check_output(argv, cwd=home, env={**env, "TEST_BIN": name}, text=True)
            assert "--fields" in output and "--fields-by-keys" in output, (shell, name, output)
        print("Verified", shell)
