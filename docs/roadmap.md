# Release plan

Milestones are acceptance gates. Version numbers follow tested functionality.

1. Establish the workspace, license, CI and project boundaries.
2. Compile the complete typed SDK dispatch. Compare the catalog with the release manifest. Measure startup, peak memory and binary size.
3. Implement profiles, authentication, diagnostics, safety, cache, state, stable errors and output formats.
4. Validate generated commands, discovery, schema, pagination and shell completion. Track upstream changes through reviewed pull requests.
5. Deliver issue search and editing, JQL, custom fields, text conversion, attachments and interactive flows.
6. Verify OS credential storage, Data Center and Cloud scenarios, package installation and documentation. Require maintainer approval before publishing.

## Implementation progress

The 0.1.0 candidate includes Git branch workflows, streaming attachments, Markdown images and resumable JQL move plans for Cloud. The optional TUI supports issue creation and editing, board and sprint views, draft recovery, visual JQL editing and saved Jira filters.

Before release, switch the SDK dependency to the published version with `jql-parser`. Check the lockfile in a clean checkout. Complete the [distribution checks](distribution.md) on all eight targets and obtain maintainer approval before publishing.

## Performance targets

Measure optimized binaries on each release platform. Initial targets on a warm filesystem are under 10 ms for version, 20 ms for help, 30 ms for local schema lookup and 50 ms for offline request preparation. Aim for under 50 MB per binary and 30 MB of resident memory for simple commands.
