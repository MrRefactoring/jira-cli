# @jira.js/cli

This development package runs the native [Jira CLI](https://github.com/MrRefactoring/jira-cli). Its exact-version optional dependencies carry the platform binaries. It uses no post-install download. Node.js 22 or later is required.

Use `jira capabilities` to check the binary and `jrs schema cloud issues get` to inspect a command. Do not pass credentials in command arguments.

A global install runs a local completion setup script for `jira` and `jrs` outside CI. Project installs skip this step. If npm skips lifecycle scripts, run `jira completion install` manually or start `jira version` in an interactive terminal. The CLI asks before editing your shell profile. Keep `JIRA_NO_COMPLETION=1` set to skip automatic setup. Run `jira completion uninstall` before removing the package to remove user completion files.
