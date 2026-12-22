# Jira CLI

A command-line client for Jira Cloud and Data Center built on [jira.rs](https://github.com/MrRefactoring/jira.rs).

This project is in development. No packages have been released. The current `jira-cli` crate and the Homebrew Core formula of the same name belong to other projects.

[Architecture](docs/architecture.md) · [Roadmap](docs/roadmap.md) · [License](LICENSE)

## Build and explore

Use Rust 1.91 or later. These examples do not contact Jira.

```sh
cargo build --release --locked --bins
target/release/jira capabilities
target/release/jira schema search issues
target/release/jrs api cloud issues get --help
target/release/jira api cloud issues get DEMO-1 --fields summary,status --dry-run
target/release/jira issue create --project DEMO --type Task --summary "First issue" --dry-run
target/release/jira issue list --assignee @me --status "To Do,Done" --print-jql
```

The generated catalog covers 1,533 operations across 11 surfaces in [jira 0.6.0](https://crates.io/crates/jira/0.6.0). Each command builds a typed SDK request. This count measures catalog coverage. Offline tests build every operation with sample arguments and check its HTTP method and path. They do not validate business rules or permissions on a Jira site. Only a subset of operations has been tested against live Jira.

Use `jira init --profile demo --type dc --host https://jira.example.org --project DEMO --read-only` for a read-only Data Center profile. Use `jira doctor -p demo` to check the connection. For headless environments set `JIRA_HOST` and `JIRA_TYPE` (`cloud` or `dc`). Supply credentials only to the intended process and site. Never put tokens in arguments, TOML or a project repository.

High-level lists default to 100 issues. Set a project or JQL filter, or the CLI searches issues assigned to the current user. Use `--all` for all pages or `--limit` and `--offset` for a window. Use `--page-size` to tune API requests. Use `--ndjson` to process issues as they arrive. Low-level API commands fetch a single response. Inspect a change with `--dry-run` before using `--yes`.

## Issue list comparison

These results compare the list commands in [ankitpokhrel v1.7.0](https://github.com/ankitpokhrel/jira-cli/releases/tag/v1.7.0), [rvben v0.4.25](https://github.com/rvben/jira-cli/tree/v0.4.25) and this development version. A dash means the reviewed command does not offer that feature. Planned features are marked explicitly.

| Feature | ankitpokhrel | rvben | This CLI |
| --- | --- | --- | --- |
| Default limit | 100 | 50 | 100 |
| Maximum results | 100 | All with `--all` | All with `--all` |
| Fetch all pages | — | Yes | Yes |
| Cloud cursor traversal | — | Yes | Yes |
| Data Center offset | Yes | Yes | Yes |
| Independent page size | — | — | Yes |
| Incremental output across pages | — | — | NDJSON |
| Interactive TUI | Yes | Yes | Planned |
| Default in pipes | Plain text | JSON | JSON |
| JSON | Yes | Yes | Yes |
| CSV | Yes | — | Yes |
| NDJSON | — | — | Yes |
| Built-in jq filters | — | — | Planned |

## Development

Run `cargo test --locked --workspace`. To regenerate, use [apis-code-gen](https://github.com/MrRefactoring/apis-code-gen/commit/6e098e662f46367b2b2f09a63b7f354f3b216126) in a sibling checkout. Run `pnpm install --frozen-lockfile` and `pnpm start:jira:cli` there. Review changes in `crates/api/src/generated` against the SDK manifest.

## Profiles and field metadata

Use `jira auth login -p demo` to verify a Data Center PAT or a Cloud API token against the configured Jira site. For Cloud, set `--email` when you create the profile. The command prompts for the token or reads it from standard input with `--with-token`. After verification, the CLI saves the token in the operating system credential store. Run `jira auth logout -p demo` to remove the stored credential.

The CLI sends authenticated requests directly to the configured Jira site or the relevant Atlassian API. No service operated by the CLI maintainers receives the token. The CLI does not write tokens to TOML or SQLite and has no plaintext fallback.

For Cloud automation without a saved profile, supply `JIRA_HOST`, `JIRA_TYPE=cloud`, `JIRA_EMAIL` and `JIRA_API_TOKEN` in the process environment. The CLI does not persist the environment token.

Use `jira field search points` to find fields. Use `jira field view customfield_10016` to disambiguate a name. The field catalog expires after one hour. If a cached lookup fails, `field view` refreshes the catalog once. The cache key includes the account, site and profile. Run `jira field refresh` to replace it, `jira field list --no-cache` to skip it, or `jira cache clear` to remove all local field catalogs.

For a spreadsheet, use `jira issue list --project DEMO --fields summary,status --csv`. For a pipe, select `--json`, `--ndjson`, `--tsv` or `--markdown`. Use `jira completion zsh` to print the shell definitions. See [agent instructions](llms.txt) and the [optional skill](skills/jira/SKILL.md).

See [distribution rehearsal](docs/distribution.md) for a local npm installation test. The npm packages are not published.

## Shell completion

Use dynamic completion to include generated API operations and flags. The CLI reads the local catalog without connecting to Jira. Run one of these commands in the current shell. For the alternate executable, replace `jira` with `jrs`.

| Shell | Command |
| --- | --- |
| Bash | `source <(JIRA_COMPLETE=bash jira)` |
| Zsh | `source <(JIRA_COMPLETE=zsh jira)` |
| Fish | `JIRA_COMPLETE=fish jira \| source` |
| PowerShell | `$env:JIRA_COMPLETE='powershell'` then `jira \| Out-String \| Invoke-Expression` then `Remove-Item Env:JIRA_COMPLETE` |

For example, type `jira api cloud issues get --fi` and press Tab. To generate a static script for the top-level commands, run `jira completion zsh`. Installation leaves your shell profile unchanged.
