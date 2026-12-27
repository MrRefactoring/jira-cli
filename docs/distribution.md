# Distribution rehearsal

The workspace produces a native Rust binary and an alternate executable named `jrs`. When another package owns `jira`, install only the alternate executable from the source checkout.

```sh
cargo install --locked --path crates/cli --bin jrs
```

The npm package selects one platform package at the same version. Both npm command names use the same launcher. A global npm install needs both names to be available. Do not force npm to overwrite another CLI.

## Build a local package

1. Run `cargo build --locked --release --bins` from the workspace root.
2. Run `npm --prefix npm test` with Node.js 22 or later on macOS or Linux.
3. On Windows, pass the path to the executable with `npm --prefix npm test -- ../target/release/jira.exe`.

The test packs both tarballs, installs them offline with scripts disabled, and checks a version query and an offline request. The test removes its own temporary directory. It does not publish.

The manual Package rehearsal workflow uses six native runners and two Alpine Linux builds in Docker. It does not publish artifacts.

## Prepare the first release

1. Publish `jira` 0.6.1 after maintainer approval. Check that the registry package includes the `jql-parser` feature.
2. Remove the sibling path from the workspace dependency. Keep the exact SDK version. Update `Cargo.lock`.
3. Build from a clean checkout without a sibling SDK. Check that `jira version` reports the expected SDK and operation count.
4. Run the CLI checks and the Package rehearsal workflow. Inspect each platform package before publication.
5. For crates.io, publish `atlassian-text`, `jira-rs-cli-api` and `jira-rs-cli-core` first. Publish `jira-rs-cli-tui` after core. Publish `jira-rs-cli` last.
6. For npm, publish all eight platform packages before `@jira.js/cli`. Install the wrapper in a clean directory and check both command names.

## Release gates

- Match the workspace version, wrapper version and eight optional package versions.
- Build the native targets on their matching runners. Validate the Linux C library and architecture before staging a binary.
- Include license notices, checksums and provenance with the binaries.
- Confirm ownership of the npm scope and Cargo names.
- Verify the packages on each platform before promoting a release. Require explicit maintainer approval for publication.

## Rehearse shell completion

After the release build, run `sh packaging/install.sh target/release` to install both binaries in `~/.local/bin`. Set `JIRA_BIN_DIR` to choose another directory on your PATH. The installer refuses to overwrite either executable. It runs completion setup without prompts. Run `jira version` interactively to approve any required profile changes.

The unpublished HEAD formula in `packaging/jira-cli.rb` installs scripts for Bash, Zsh, Fish and PowerShell under Homebrew's prefix. The formula includes a marker to skip automatic user setup. Homebrew owns these files across upgrades and removal. Follow [Homebrew shell setup](https://docs.brew.sh/Shell-Completion) to enable the relevant search paths.

Run `python3 crates/cli/tests/completion.py target/release` to test both command names in temporary home directories. The test skips shells that are absent from PATH.
