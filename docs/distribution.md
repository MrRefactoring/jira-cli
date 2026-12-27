# Distribution rehearsal

The workspace produces a native Rust binary and an alternate executable named `jrs`. When another package owns `jira`, install only the alternate executable from the source checkout.

```sh
cargo install --locked --path crates/cli --bin jrs
```

The npm package selects one platform package at the same version. Both npm command names use the same launcher. A global npm install needs both names to be available. Do not force npm to overwrite another CLI.

## Build a local package

1. Run `cargo build --locked --release --bins` from the workspace root.
2. Run `npm --prefix npm test` with Node.js 22 or later. Set `JIRA_PACKAGE_DIR` to an absolute output directory to keep the tested platform tarball and the native archive.

The test packs both tarballs, installs them offline with scripts disabled, and checks a version query and an offline request. The test removes its own temporary directory. It does not publish.

## Rehearse a release

Run **Package rehearsal** in GitHub Actions with the **release** field empty. This mode does not request registry credentials or publish packages. Six native runners and two Alpine Linux containers build and test the CLI. The native runners use a disposable profile and a local HTTP server to verify login, retrieval in a new process and deletion in the system credential store. Linux uses an isolated D-Bus session with GNOME Keyring.

Download the `release-candidate` workflow artifact. It contains eight native archives, eight platform packages, the npm wrapper and `SHA256SUMS`. Run `sha256sum --check SHA256SUMS` from the extracted directory. The verification job compares the packaged executables, checks licenses and versions, installs the Linux wrapper offline and rehearses publication with Cargo and npm.

On ARM64 Linux with musl, the workspace sets `CFLAGS_aarch64_unknown_linux_musl=-mno-outline-atomics`. This lets the bundled D-Bus library use inline atomic operations without a GCC runtime helper. Set the same variable when building outside the workspace with GCC on this target.

## Publish with approval

1. Confirm ownership of the five crate names and write access to the nine packages in the `@jira.js` scope. Check the version and changelog in the release commit.
2. Configure the GitHub `release` environment for the `master` branch only and require a maintainer review. Add `CARGO_REGISTRY_TOKEN` with permission to create the five crates and a granular `NPM_TOKEN` with read access to the jira.js organization, package write access to its scope and permission for unattended publishing. Use short-lived tokens. Keep them out of source control and build artifacts.
3. After CI passes, run **Package rehearsal** on `master` with the exact workspace version, without a leading `v`. Inspect the candidate, checksums and commit before approving the deployment. Cancel if the commit has changed.
4. The protected job checks the branch tip, tag and npm membership. It attests the archives and publishes the Cargo workspace in dependency order. Cargo handles `atlassian-text`, `jira-rs-cli-api`, `jira-rs-cli-core`, `jira-rs-cli-tui` and `jira-rs-cli`. npm publishes all eight platform packages with provenance before `@jira.js/cli`.
5. The job installs the public wrapper in a clean directory, verifies `jira` and `jrs`, then creates the GitHub release and tag with the archives and checksums. Revoke bootstrap tokens after the first release.

Registry uploads are irreversible. If a job stops after an upload, compare the published versions and checksums with the candidate before continuing. Do not retry the entire publish job blindly.

## Rehearse shell completion

After the release build, run `sh packaging/install.sh target/release` to install both binaries in `~/.local/bin`. Set `JIRA_BIN_DIR` to choose another directory on your PATH. The installer refuses to overwrite either executable. It runs completion setup without prompts. Run `jira version` interactively to approve any required profile changes.

The unpublished HEAD formula in `packaging/jira-cli.rb` installs scripts for Bash, Zsh, Fish and PowerShell under Homebrew's prefix. The formula includes a marker to skip automatic user setup. Homebrew owns these files across upgrades and removal. Follow [Homebrew shell setup](https://docs.brew.sh/Shell-Completion) to enable the relevant search paths.

Run `python3 crates/cli/tests/completion.py target/release` to test both command names in temporary home directories. The test skips shells that are absent from PATH.
