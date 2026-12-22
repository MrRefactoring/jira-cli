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

## Release gates

- Match the workspace version, wrapper version and eight optional package versions.
- Build the native targets on their matching runners. Validate the Linux C library and architecture before staging a binary.
- Include license notices, checksums and provenance with the binaries.
- Confirm ownership of the npm scope and Cargo names. Check the Cloud authentication policy before distribution.
- Verify the packages on each platform before promoting a release. Require explicit maintainer approval for publication.
