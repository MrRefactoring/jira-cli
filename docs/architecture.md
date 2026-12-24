# Architecture

The CLI uses one Rust implementation across native and npm distributions. The npm launcher selects a platform binary. It does not implement any Jira commands.

## Request lifecycle

1. Parse the command path and global flags. Load the selected API operation only.
2. Resolve a trusted profile and validate inputs. Project files may select context but cannot supply credentials, endpoints, or executable hooks.
3. Enforce safety policy before dispatch. Preview requests with the same SDK builders used to send them.
4. Execute through the Jira SDK. This development branch uses the sibling jira.rs checkout until the SDK publishes its parser. Use SDK pagination for high-level lists. Low-level commands preserve Jira response shapes.
5. Write results to stdout. Send diagnostics to stderr. Keep credentials and authentication headers out of request previews.

## Workspace boundaries

| Component | Responsibility |
| --- | --- |
| jira-rs-cli | Shell interface, input, human and machine output, exit codes |
| jira-rs-cli-core | Profiles, credential resolution, policy, shared operations and state |
| jira-rs-cli-api | Generated request dispatch and command metadata |
| jira-rs-cli-tui | Optional issue browser and local JQL diagnostics using the SDK parser |
| atlassian-text | Convert new Markdown content to ADF or Jira wiki markup |

Add the optional components as their implementations land. The core stays independent of terminal libraries. The CLI packages share a version. The SDK and text conversion library have independent releases.

## Boundaries for release

Use the OS credential store or credentials supplied at runtime. Never write secrets to TOML. Keep cache and resumable operation state separate. Do not retain issue content or command history by default. No telemetry, mandatory backend or implicit update checks. OAuth is deferred.

Stable high-level output is versioned independently of upstream JSON. Preserve unknown raw fields on the low-level path. Identify experimental and deprecated operations in the catalog. Review incompatible command changes and document migrations before a minor release during 0.x.

Generated Rust code and metadata are committed to this repository. A normal build requires no Node.js. The upstream generator and SDK release manifest must agree on every operation.
