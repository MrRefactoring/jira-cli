# Jira CLI

A command-line client for Jira Cloud and Data Center built on [jira.rs](https://github.com/MrRefactoring/jira.rs).

## Install

Choose one installer. With Node.js 22 or later, run `npm install --global @jira.js/cli`. With Rust 1.91 or later, run `cargo install --locked jira-rs-cli`. You can also download the archive for your platform from [GitHub Releases](https://github.com/MrRefactoring/jira-cli/releases).

Run `jira version` to check the installation. If another tool already provides `jira`, run `cargo install --locked jira-rs-cli --bin jrs` to install only the alternate command. The `jira-cli` crate and the Homebrew Core formula of the same name belong to other projects.

[Architecture](docs/architecture.md) · [Roadmap](docs/roadmap.md) · [License](LICENSE)

## Interactive issue browser

On first launch, `jira tui` shows your assigned issues. Later launches restore the last saved search for the current site and profile. Explicit search filters take precedence. Run `jira issue list --tui` to use your list defaults.

The browser saves structured filters, Jira filter IDs and local query names in `state.db` after a successful search. It resolves local names again on startup. Free text and raw JQL leave the previous saved search intact. Use `--no-config` to skip reading and writing this state.

If Jira confirms that a restored filter is unavailable, the browser shows your assigned issues with a warning. Press F2 to forget the saved search locally or Esc to keep it for the next launch. Neither action modifies Jira. An explicit `--filter` still reports the error.

Both commands accept the same search filters. For example, `jira tui --project OPS --unresolved` opens unresolved issues in OPS. Append `--print-jql` to inspect the query without opening the browser.

Press Tab to focus the sidebar, including on narrow terminals. Press `[` to hide or show it. Use ↑/↓ or `j`/`k` to move, Enter to toggle a section or open a selection, and ← or `h` to return to the section heading and collapse it. Tab or Esc returns to the issues. Each section loads on first expansion. Press `r` in the sidebar to reload the current section.

With the sidebar focused, press `/`, type a search term and press Enter. Submit an empty term to clear the search. Esc cancels an edit or a pending request. A new search replaces the previous request. Search terms stay in memory.

The browser requests up to 50 entries at a time for Cloud projects, Cloud filters and boards on both deployments. Move down to the last loaded entry to fetch more. Jira searches those sections by name and can also match project keys. Data Center lists projects in one response. Its project picker searches up to 100 matches. For more matches the browser filters the full project list locally. Use a numeric ID for Data Center filters. Favorites and saved queries use local matching.

| Section | Opens |
| --- | --- |
| My issues | All issues assigned to you or only unresolved ones |
| Favorites | Your favorite Jira filters |
| Saved queries | Named searches from `[issue.queries]` |
| Jira filters | Visible filters on Cloud or a numeric filter ID on Data Center |
| Projects | Issues in the selected project |
| Boards | Kanban columns, active Scrum sprints or the Scrum backlog |

Click a tab or press its number while the board has focus. Press Tab first if the sidebar has focus.

| Key | Tab | Contents |
| --- | --- | --- |
| `1` | Board | Cards grouped by column |
| `2` | List | The same issues in a table, with the current selection |
| `3` | Backlog | Issues in the board's backlog |
| `4` | Sprints | Active, future and closed sprints on Scrum boards. Press Enter on a sprint to open its issues. |

Board and List share the loaded issues. Switching between them makes no Jira request. Refresh keeps the selected tab. Reopening the board uses the default view for its type.

On the Sprints tab, **Active** and **Future** start expanded. **Closed** loads only when you expand it. Press Enter on a heading to toggle the group or use ← and → to collapse and expand it. Refresh updates only expanded groups. The issue window options apply separately to each group.

Press Enter on a sprint to open its issues in List. Press Esc to return to the selected sprint. You can also switch to Board to see the same issues in columns.

### Create an issue

Press `c` in an issue list, on a board or in the backlog, including an empty view. Read-only profiles cannot create issues.

1. Check the project and issue type. The form uses the project filter or profile default in a list. A board must return one project to prefill the key. If the project is blank, enter its key or ID. Enter a type name or ID, or leave it blank to use a template, configured default or the project's only type.
2. Optionally enter a template name such as `bug`, `task`, `story` or a configured template. Use Tab to reach Variables and enter one `NAME=value` per line.
3. Press Ctrl+S to load the Jira creation fields. This first step does not create an issue. Review the fields marked with `*` and any prefilled values. Press F2 to expand or collapse additional fields. Collapsing keeps your entries.
4. Use Tab or Shift+Tab to change fields and Ctrl+U to clear a value. Enter inserts a new line in a Markdown field. Use the field hint for choice IDs, names or JSON input.
5. Press Ctrl+S on the fields screen to create the issue. Esc discards the form. If the result is unknown, check Jira before retrying.

In a single active or future sprint, the form can prefill its ID when the project matches and the issue type exposes a writable Sprint field. Check the ID before saving. Combined sprint views and Backlog leave it blank. Creation sends one request with the selected fields. The CLI displays the new key even if the current filter excludes the issue.

### Preview and edit Markdown

When creating an issue, editing its description or adding a comment, the TUI shows a live preview next to the Markdown source in terminals at least 104 columns wide. In smaller terminals the source fills the pane. Press F4 at either width for a read-only preview. Use ↑/↓ or Page Up/Page Down to scroll. F4 or Esc returns to editing. The preview renders Markdown locally. Jira can display the submitted content differently.

Press Ctrl+E to edit the current field in a temporary Markdown file. The CLI uses `VISUAL`, then `EDITOR`. Use a command that waits for the file to close, such as `code --wait`. A successful exit updates the draft. If the editor fails, the original text stays in the form. Review the draft and press Ctrl+S to submit.

### Resolve edit conflicts

When you press Ctrl+S in **Edit issue** or **Edit fields**, the CLI reads the latest issue. It keeps changes to unrelated fields and automatically combines non-overlapping Markdown line edits in the description. It converts the merged description using the latest Jira document. This check cannot prevent another update between the final read and write.

If edits overlap, the CLI pauses the entire update. For each conflicting field, compare the original, local and Jira values. Use the arrow or page keys to scroll. Press `l` to keep your local field or `j` to accept the Jira field. Esc cancels the choices and returns to the unchanged draft. After the last choice, review the draft and press Ctrl+S again. The CLI checks Jira again before sending changes. If you accepted all server values and no local changes remain, close the form with Esc.

### Recover local drafts

The TUI saves issue creation, Edit issue, Edit fields and comment forms after 350 ms of inactivity. Ctrl+C saves pending changes on exit. Esc cancels the form and discards its draft. Assignment, transitions and sprint actions do not create drafts.

When you start the TUI with saved drafts, a reminder appears. Press F6 in the browser, choose a draft with ↑/↓ and press Enter to restore it. Review the values before pressing Ctrl+S. To delete a draft from the list, press Delete twice. If a submission has an unknown outcome, the draft stays locked. Check Jira before discarding it or starting another submission.

Drafts can contain private text and original field values. They are stored unencrypted in `state.db` in the user configuration directory. The CLI checks the Jira account with `/myself` and separates drafts by site, deployment, profile and account. A successful submission removes the draft. Drafts expire seven days after the last save. The CLI removes expired rows when it next opens the draft store.

Set `autosave = false` under `[tui]` to disable draft storage and recovery. This leaves existing drafts on disk. Read-only sessions and `--no-config` skip draft storage and recovery.

### Find field values

Press Ctrl+Space in a choice field during creation, **Edit fields** or a transition. Type to filter, use ↑/↓ to highlight a result and press Enter to choose it. For multiple values, press Tab to toggle each result, then Enter to apply the selection to the draft. Esc closes the picker and keeps the previous value. Ctrl+S submits the form.

For creation, **Edit fields** and transitions, the form uses the schema and allowed values for that operation. Page Up and Page Down add or subtract one from a number. F4 opens a calendar for a date or date-time field. The form uses the computer's time zone for date-times and shows the UTC offset before you apply the value. If a local time is skipped or occurs twice, choose another time or type a timestamp with an explicit offset. Relative JQL presets apply only to searches.

Choose a project before searching for its issue types. The picker uses Jira's allowed values for priorities, components, versions and custom choices. It can also search users and load project or board data when Jira omits the list. Outside a board, sprint suggestions depend on Jira's JQL autocomplete. If a result is missing, enter its ID directly. Separate multiple IDs with commas. Use account IDs on Cloud and usernames on Data Center.

### Issue actions

Select an issue on a board, in a list or in the backlog. Press `a` or right-click the issue to open its menu. Press Ctrl+P and type part of a command name to filter the same actions. Use ↑/↓ and Enter or click a command.

| Command | Behavior |
| --- | --- |
| View issue | Show the loaded fields in the details view. |
| Edit fields | Change choices, numbers, dates and date-times. The CLI checks for conflicts and sends only changed fields. |
| Edit issue | Edit the summary and Markdown description. Use Tab to switch fields. |
| Move / transition | Choose a destination column or, without board columns, a workflow transition. |
| Assign issue | Search eligible users, enter an identifier, press F2 to assign to yourself or F3 to unassign. |
| Add comment | Write a Markdown comment. Enter inserts a line break. |
| Copy key / Copy link | Copy the issue key or its Jira URL to the system clipboard. |
| Open in browser | Open the issue on the configured Jira site. |

Use Ctrl+U to clear the current field, Ctrl+S to submit and Esc to cancel. The CLI checks for conflicting changes before editing or assigning an issue. If the result is unknown, check Jira before resubmitting. With `--read-only`, only viewing, copying and opening are available.

In **Assign issue**, type at least two characters. After a 300 ms pause the CLI requests up to 20 users who can be assigned to this issue. Use ↑/↓ and Enter or Tab, or click a result. Check the identifier when names match. You can also enter a Cloud account ID, a Data Center username or `@me` directly, even if lookup fails. Ctrl+S submits the value in the input field. Only F3 selects unassignment. Clearing the input does not remove the assignee.

Clipboard commands use `pbcopy` on macOS, `clip.exe` on Windows, `wl-copy` on Wayland or `xclip` on X11.

### Move an issue between sprints and the backlog

On a Scrum board, select an issue in Board, List or Backlog. Press `a` or Ctrl+P and choose **Move to sprint**. Search active and future sprints on the current board by name or ID. Press Enter or click a destination to review it. The preview shows the issue’s current sprint even when it belongs to another board.

Choose **Move to backlog** directly or select Backlog in the picker. This removes the issue from all active and future sprints. Closed sprint history stays intact. Press Ctrl+S to submit or Esc to cancel. If the current sprint or destination changes, reopen the dialog to review the new state.

### Reorder issues

On Board or Backlog, press Shift+↑ or Shift+↓ to move the selected issue before or after its visible neighbor. You can also drag it onto another issue. Drag up to place it before the target, or down to place it after. On Board, choose a target in the same column. Jira ranks issues relative to that target, including in views with a different filter. Moving down and back up can therefore change the order relative to issues hidden from the column. Dragging between Kanban columns opens a status transition instead.

For a specific target, choose **Move before** or **Move after** from the issue menu or Ctrl+P. Search the loaded, visible issues by key or summary. Press Enter to review both keys, Ctrl+S to submit or Esc to cancel. A rank change can affect other boards that share the same Rank field. The CLI checks the loaded order again before submitting. If Jira reports a partial result, check the board before retrying.

### Kanban moves

Drag a Kanban card with the left mouse button. Green arrows mark available columns and × marks unavailable ones. Hold the pointer at either edge of the board to scroll horizontally. Drop on an available column to review the transition. Esc cancels the drag. Dropping a card never submits a change by itself.

On a Kanban board, select a card and press `m` to see destinations or Shift+←/→ to target the adjacent column. Unavailable columns are dimmed. If several transitions lead to a column, select one by name and ID. Press Enter to review it. A single adjacent transition opens directly for review. Fill in required text, numeric, date or choice fields and use Tab to cycle through them. Press Ctrl+S to submit or Esc to cancel. Use Jira for unsupported fields. The CLI checks the issue status and transition again before submitting and refreshes the board on success.

### Sprint actions

On the Sprints tab, press `a` or right-click a row to open its actions. Press Ctrl+P to search the same commands. Select an action with the arrow keys and Enter, or click it. With `--read-only`, only navigation and refresh are available. Jira checks your permissions when you submit changes.

- **Create or edit** — use Tab to move between fields, Ctrl+U to clear a field, Ctrl+S to save and Esc to cancel. Use timestamps with a time zone, such as `2026-12-24T09:00:00Z`. [Cloud](https://developer.atlassian.com/cloud/jira/software/rest/api-group-sprint/) allows name and goal edits on closed sprints. [Data Center](https://developer.atlassian.com/server/jira/platform/rest/v11001/api-group-sprint/) does not allow closed sprint edits.
- **Start or complete** — starting a future sprint requires start and end dates. Before closing an active sprint, review its name and the completed and incomplete issue counts. The CLI reads all visible sprint issues across pages and counts statuses in the selected board’s rightmost column as complete. If the counts change at confirmation, reopen the dialog to review them. The CLI sends only the state change. Jira handles unfinished issues. Confirm with `y` or cancel with `n` or Esc. The global `--yes` flag does not skip this prompt.
- **Conflicts** — the CLI reads the sprint again before an update and sends only changed fields. If the same field changed in Jira, press `j` to keep Jira's version or `l` to keep your local value, then review and save again. If the result is unknown, refresh before retrying.

### Board navigation

The board view uses Jira's column order and status mappings. Cards with an unknown status appear under **Unmapped**. Use ←/→ or `h`/`l` to change columns, ↑/↓ or `k`/`j` to select a card, and Enter to view details. These keys only change the selection. Counts reflect the loaded issues after local filtering. The default window is 100 issues.

If multiple sprints are active, the Scrum board opens with their combined issues. Press `s` to cycle through individual sprints and back to the combined view. Press `Shift+S` to cycle in reverse. Refresh keeps the selected sprint while it is active. If it ends, the board shows the remaining active sprints. With no active sprint, the browser opens the backlog and displays **No active sprint**.

The browser remembers the board ID. On restart or refresh it reads the board configuration and checks for the current sprint again. For a saved board, `--print-jql` shows the saved base filter. The interactive view uses the board, sprint or backlog endpoint.

Use the arrow keys or `j` and `k` to move, Enter to toggle details, and `q` to exit. Press `/` to filter loaded rows locally. Press Ctrl+F to edit JQL and Ctrl+U to clear it. Syntax diagnostics run locally.

### Build visual filters

Press **F7** in the JQL editor or between edits in the visual builder to work with saved Jira filters.

| Key | Action |
| --- | --- |
| `/` | Search visible filters by name on Cloud or search favorites on Data Center. |
| `f` | Browse favorites and filter the list locally by name. |
| `F8` | On Cloud, add the selected or open filter to your favorites or remove it. Press `y` to confirm or Esc to cancel. |
| `o` | Open by ID. Enter replaces the draft with the filter's JQL. A simple `filter = 42` query prefills the ID. |
| `n` | Create a filter from the current JQL. Enter a name and review the query. |
| `u` | Update the JQL of the filter opened or saved in this editor session. |
| `c` | Save the current JQL under a new name. The copy becomes the current filter. |

Type part of a name and use Up and Down to select a result. Press Down at the end of a Cloud search page to load more. A star marks a favorite. Check the ID and owner to distinguish filters with the same name. Enter replaces the draft with the selected JQL. Esc returns to the menu.

F8 changes your personal favorites and leaves the JQL and sharing settings intact. You can mark a view-only filter as a favorite. The shortcut is available when Cloud reports the favorite status and the CLI profile allows writes. Data Center supports browsing favorites only.

The selected filter shows the edit permission reported by Jira. For **View only**, save a copy to keep your changes. **Edit access unknown** means Jira omitted this permission. A read-only profile blocks all writes regardless of the Jira permission.

Use Up and Down to scroll through long queries before confirming. Press `y` to confirm a write or Esc to cancel. New filters and copies use Jira's default sharing settings. Copies include the new name and JQL only. Before an update, the CLI reads the filter again. If its name or JQL changed, reopen it or save a copy. The check and the write are separate requests. A read-only profile can open filters. Saving leaves the results unchanged until you run the search.

Press Ctrl+F and then F2 to switch between JQL and visual filters. The rows show nested groups, conditions and sort keys. The header shows the resulting JQL. Switching modes alone preserves the original text. Queries with syntax errors, repeated history predicates, or unsupported nesting stay in the JQL editor.

| Key | Action |
| --- | --- |
| ↑/↓ or `k`/`j` | Select a condition, group or sort key. |
| `a` / `o` | Combine the selection with a new condition using AND or OR. Select a child to build a nested group. |
| `n` | Toggle NOT on the selected condition or group. |
| Enter | Edit a condition or sort key, or switch the selected group between AND and OR. |
| `s` | Add an ORDER BY field. Space toggles its direction. Shift+↑/↓ changes sort priority. |
| `d` or Delete | Remove the selected condition, group or sort key. |
| F5 / Ctrl+S | Validate the draft on Jira or run the search. |
| Esc | Cancel the current edit or leave the builder without running the search. |

In a condition, use Tab or Shift+Tab to switch inputs, Ctrl+U to clear an input and Ctrl+Space for suggestions. Enter accepts a suggestion or applies the condition when the menu is closed. Use JQL syntax for lists and functions, such as `(Bug, Task)` with `IN` or `currentUser()` with `=`.

Press F3 in the value input for `=`, `!=`, `IN` or `NOT IN`. Type to search Jira, move with ↑/↓ and press Tab to toggle a value. Selections persist across searches. Press Enter to apply at least one selection or Esc to keep the draft. Press Enter again to apply it to the filter.

Selecting two statuses changes `status = Open` to `status IN (Open, Closed)`. Removing one changes it back to `=`. Negative conditions switch between `!=` and `NOT IN` the same way. Edit functions such as `membersOf("developers")` and special values such as `EMPTY` directly in JQL.

#### Search issue history

In the Operator input, press Ctrl+U and enter `WAS`, `WAS NOT`, `WAS IN`, `WAS NOT IN` or `CHANGED`. Tab moves through the available inputs. Leave unused inputs blank. Ctrl+U clears a parameter. F3 in Value switches between the single and list forms of `WAS` and `WAS NOT` as you select values.

- For `status WAS "In Progress" AFTER startOfWeek()`, enter `In Progress` in Value and `startOfWeek()` in AFTER.
- For `status CHANGED FROM Open TO Done BY currentUser()`, enter Open in FROM, Done in TO and `currentUser()` in BY. CHANGED has no main value.
- Use ON for a date, BEFORE or AFTER for a boundary, or fill both DURING inputs for a date range. For example, enter `startOfMonth()` and `endOfMonth()` separately.

If you switch operators, clear any incompatible inputs before applying. Press Enter to apply the condition and F5 to validate it with Jira. See the [Cloud](https://support.atlassian.com/jira-software-cloud/docs/jql-operators/) and [Data Center](https://confluence.atlassian.com/jirasoftwareserver/advanced-searching-operators-reference-939938745.html) operator references for supported fields.

#### Choose a custom field editor

The visual builder loads the field catalog from Jira and keeps it in memory for the session. Use a unique field name or a JQL identifier such as `cf[10234]`. When Jira cannot supply a schema or the field type is unknown, enter the value manually.

The builder shows known names first and dims the IDs in parentheses. For example, a row can show **Team lead** (`cf[10234]`) = **Alice Smith** (`"acct:123"`). The JQL stays `cf[10234] = "acct:123"`. The focused input shows the exact text you can edit.

The visual builder uses names from suggestions first. For an existing query, it looks up missing user, version and sprint names in the background. Each lookup sends an identifier to Jira. You can keep editing while the builder waits. If a lookup fails, the ID stays visible for this session.

The CLI caches names from background lookups for one hour per site, deployment, profile and account. The local SQLite file `cache.db` stores these names, including user display names, in plain text. With `--no-config` or an unconfirmed account, names stay in memory for the session. Use `jira cache status` to check the counts and `jira cache clear` to remove saved names and field catalogs across all profiles.

When custom fields share a name, type the name in Field and press Tab or Ctrl+Space. The chooser lists the field IDs and types. Use ↑/↓ and Enter to insert the selected ID. Esc keeps the original input. You can also type `cf[10234]` directly.

For example, with `project = DEV AND issuetype = Task`, the chooser marks fields on the DEV Task creation screen with `*`. It uses a single project key or ID and issue type name or ID from equality conditions in the applicable branch. It requests Jira creation metadata only when the chooser has that context and caches the result for this session. A field can be searchable even if it is absent from the creation screen. All matches remain selectable, including when you lack permission to read that screen.

| Field type | Value input |
| --- | --- |
| Date or date-time | F4 opens the calendar. |
| Number or integer | Page Up and Page Down change the value by one. You can also type a decimal. |
| User, option, version, component or project | F4 opens a search for that field. Tab toggles results. Enter applies the selection. |
| Sprint | F3 searches sprint values. F4 inserts `openSprints()`. |

Search results depend on Jira's autocomplete for that field. Press Esc to return to manual input. F5 validates the query with Jira.

#### Pick a date, time or relative period

Press F4 in Value for a date comparison such as `created >=`, or in AFTER, BEFORE, ON or either DURING input. For custom dates, use a field ID such as `cf[10234]` or a unique name.

| Key | Action |
| --- | --- |
| d | Use ←/→ for days, ↑/↓ for weeks and Page Up/Page Down for months. |
| t | Use Space to toggle time, ←/→ for hours and ↑/↓ for minutes. |
| p | Select a preset with ↑/↓ or Home/End. |
| Enter / Esc | Apply the selection or return to the unchanged draft. |

The calendar opens on the existing date or the computer's local date. Jira interprets an absolute value such as `"2026-03-20 09:30"` in your Jira time zone. Relative values such as `startOfWeek()` and `endOfMonth()` stay in JQL and are evaluated when you search.

With `=`, select Today, Yesterday, Last 7 days, This week or This month to replace the condition in the visual builder with a range. For example, Last 7 days on `updated` creates `(updated >= "-7d" AND updated <= now())`. In DURING, a period fills both dates. For a single date or boundary, press Enter again to apply the edited rule. Ctrl+S runs the search.

In the `sprint` value input, F4 inserts `sprint IN openSprints()` or preserves a negative comparison with `NOT IN`. This can match multiple active sprints. Add a project filter to narrow the results.

#### Combine conditions

For example, start with `project = OPS`. Press `a` and add `status = Open`. With the status row selected, press `o` and add `priority = High`. The resulting query is `(project = OPS AND (status = Open OR priority = High))`.

A successful search from a modified visual form remembers simple AND filters for project, status, issue type, priority, label, assignee and unresolved issues when they fit the CLI filter options. Other searches, including free text, OR groups and custom ordering, leave the last saved screen intact.

### Edit JQL

Suggestions appear as you type. Press Ctrl+Space to request them manually. Use ↑ and ↓ to select an item. Enter or Tab replaces the current token and closes the menu. With the menu closed, Enter runs the search. Esc dismisses the menu first, then cancels the edit.

When the display name differs from the JQL value, the menu shows both. For example, selecting `Team lead  cf[10234]` inserts `cf[10234]`. The editor also shows account identifiers next to names so you can distinguish users with the same name. Only the JQL value goes into the draft.

The editor loads field and function names from the current Jira site. After a 300 ms pause it can send a field name, a value fragment and an optional history predicate to Jira for suggestions. It keeps suggestions in memory for the session. The full draft goes to Jira only for validation or search.

Press F5 to send the draft to Jira for validation without replacing the current results. Ctrl+Enter also works when the terminal distinguishes it from Enter. Use F5 if you are unsure. Cloud uses strict JQL parsing. Data Center uses a search with `validateQuery=true` and `maxResults=0`. After validation the editor stays open. Press Enter to run the search.

Use `r` to refresh. The browser holds the requested window in memory, so prefer a bounded `--limit` for large projects.

The browser refreshes every 30 seconds outside edit mode. Set `refresh_seconds` under `[tui]` in the user config to change the interval or use `0` to disable automatic refresh. Build with `cargo build -p jira-rs-cli --release --locked --bins --no-default-features` to omit the browser and parser.

## Build and explore

Use Rust 1.91 or later. Cargo downloads `jira` 0.6.1 from crates.io. The TUI enables the `jql-parser` feature. Read the [manual page](docs/man/jira.1) with `man ./docs/man/jira.1`. These examples do not contact Jira.

```sh
cargo build --release --locked --bins
target/release/jira capabilities
target/release/jira schema search issues
target/release/jrs api cloud issues get --help
target/release/jira api cloud issues get DEMO-1 --fields summary,status --dry-run
target/release/jira issue create --project DEMO --type Task --summary "First issue" --dry-run
target/release/jira issue list --assignee @me --status "To Do,Done" --print-jql
```

The generated catalog covers 1,533 operations across 11 surfaces in `jira` 0.6.1. Each command builds a typed SDK request. This count measures catalog coverage. Offline tests build every operation with sample arguments and check its HTTP method and path. They do not validate business rules or permissions on a Jira site. Only a subset of operations has been tested against live Jira.

Use `jira init --profile demo --type dc --host https://jira.example.org --project DEMO --read-only` for a read-only Data Center profile. Use `jira doctor -p demo` to check the connection. For headless environments set `JIRA_HOST` and `JIRA_TYPE` (`cloud` or `dc`). Supply credentials only to the intended process and site. Never put tokens in arguments, TOML or a project repository.

High-level lists default to 100 issues. Set a project or JQL filter, or the CLI searches issues assigned to the current user. Use `--all` for all pages or `--limit` and `--offset` for a window. Use `--page-size` to tune API requests. Use `--ndjson` to process issues as they arrive. Low-level API commands fetch a single response. Inspect a change with `--dry-run` before using `--yes`.

## Set up a project or CI job

Use `jira init --local` in the directory that needs project settings. Preview the file first.

```sh
jira init --local --project OPS --dry-run
jira init --local --project OPS
```

The command creates `.jira.toml` in the current directory and refuses to replace an existing file. With no settings, it creates an empty `[issue]` section. Add `--profile demo` only if each user of this file has a profile named `demo`. The file contains no host, email or credentials. The command leaves the active user profile unchanged.

For CI, inject the environment variables for one authentication method into the process. Set `JIRA_HOST` and unset `JIRA_PROFILE`. The default deployment is Cloud. Optionally set `JIRA_PROJECT` to a project key or ID.

| Deployment | Authentication | Required variables |
| --- | --- | --- |
| `JIRA_TYPE=cloud` | API token | `JIRA_EMAIL` and `JIRA_API_TOKEN` |
| `JIRA_TYPE=dc` | Personal access token | `JIRA_PAT` |
| `JIRA_TYPE=dc` | Basic | `JIRA_USERNAME` and `JIRA_PASSWORD` |

```sh
jira init --ci
jira doctor --no-config --check authentication --report
```

The first command validates the environment without reading profiles, writing files or contacting Jira. It rejects missing, empty or conflicting credentials. The second command contacts Jira to verify the identity. Use `--no-config` on subsequent CI requests to keep them independent of saved settings.

## Import a profile from another Jira CLI

Run `jira migrate` in an interactive terminal to find both clients. If both files exist, choose a source by number. If only one exists, the CLI selects it. In CI, JSON output, a pipe or a non-interactive session, specify `--from`.

| Source | Standard file | Imported settings |
| --- | --- | --- |
| [ankitpokhrel v1.7.0](https://github.com/ankitpokhrel/jira-cli/blob/v1.7.0/internal/config/generator.go) | `~/.config/.jira/.config.yml` | Server URL, installation type, Cloud login and project key |
| [rvben v0.4.25](https://github.com/rvben/jira-cli/blob/v0.4.25/src/config.rs) | `~/.config/jira/config.toml` | Host, Cloud email, API version (2 for Data Center, 3 for Cloud) and read-only setting |

The search uses `XDG_CONFIG_HOME` when set. On Windows, the rvben path starts at `%APPDATA%`. For ankitpokhrel, `JIRA_CONFIG_FILE` takes precedence over the standard path. Use `--from` with `--file PATH` for a custom file.

### Linux users of rvben

Both clients default to `$XDG_CONFIG_HOME/jira/config.toml` on Linux, usually `~/.config/jira/config.toml`. If the source and destination resolve to the same file, migration stops with exit code 12. Choose a separate directory for this CLI before importing. Keep `XDG_CONFIG_HOME` unchanged so the CLI can find the source.

```sh
export JIRA_CONFIG_DIR="${XDG_CONFIG_HOME:-$HOME/.config}/jira-rs-cli"
jira config path
jira migrate --from rvben
jira migrate --from rvben --yes
jira auth list
```

Keep `JIRA_CONFIG_DIR` set in later shells and CI jobs. It selects the directory for both `config.toml` and `state.db`. Existing plans stay in their original directory. Migration does not move them.

### Select the source and target profiles

```sh
jira migrate --from ankitpokhrel
jira migrate --from rvben --from-profile work --profile team
jira migrate --from rvben --from-profile work --profile team --yes
jira auth login --profile team
```

By default, the command previews the import. Check the host and deployment before adding `--yes`. The CLI reads the active rvben profile or its default if none is active. The destination name defaults to the source CLI name. The import leaves your active profile unchanged and refuses to replace an existing profile or source file.

Tokens, passwords, client certificates, aliases and credential store entries stay with the original client. Authenticate separately. Use `--read-only` to restrict the new profile.

## Diagnose a profile

```sh
jira doctor -p demo
jira doctor -p demo --offline
jira doctor --check server
jira doctor --check authentication
jira doctor --strict --report > doctor.json
```

The CLI checks the configuration files and selected profile first. A valid profile lets it check the server and the signed-in user independently. A failed server check does not prevent the identity check. Use `--offline` to skip both the credential store and network requests. Use `--check` to select one network check.

Read the JSON report on stdout even if the command fails. Each entry in `checks` has a status of `ok`, `warning`, `error` or `skipped`. The first error determines the exit code and the diagnostic on stderr. Invalid settings in another saved profile produce a warning. With `--strict`, warnings alone return exit code 12. Use `--report` to omit the display name and Jira version before sharing the output.

### Repair the field cache

A regular `jira doctor` run checks the field cache without deleting expired entries. Use `--fix` to work only on the local field cache. This mode does not need a profile or contact Jira.

```sh
jira doctor --fix
jira doctor --fix --yes
```

The first command shows the plan if the cache is corrupt. The second checks the cache again, saves the original as `cache.db.*.bak` in the same directory and replaces it with an empty database. The next field lookup can fetch fresh data. The backup can contain private field metadata and cached JQL names. The CLI prints the backup path unless you use `--report`.

A missing or healthy cache needs no action. The CLI stops if it encounters an active cache lock, a SQLite journal or an access error. Close other cache users before retrying. `--dry-run` prevents changes even with `--yes`. Repair leaves profiles, credentials and `state.db` untouched.

## Inspect issue fields

Use the static schema to find command arguments without loading a profile or connecting to Jira.

```sh
jira schema issue create
jira schema issue edit
```

Add `--live` to read Jira metadata for the selected account. These examples use read-only requests on Cloud and Data Center.

```sh
jira schema issue create --project OPS --type Bug --live
jira schema issue edit OPS-42 --live
jira schema issue create --project OPS --type 10001 --live | jq '.jiraFields | map_values(select(.required == true))'
```

The `fields` array describes CLI arguments. The live response also contains `jiraFields`, keyed by Jira field ID. For example, read `.jiraFields.summary.required`, `.jiraFields.labels.operations` or `.jiraFields.customfield_10016.allowedValues`. Jira can omit properties. A missing list of allowed values does not imply that any value is valid.

For creation, the CLI uses the configured default project and issue type when you omit the flags. A numeric type ID skips the name lookup. Use an ID if multiple types have the same name. For edits, supply an issue key or ID. The response describes fields for that issue and can contain private values. The CLI does not cache these responses.

## Issue list comparison

These results compare the list commands in [ankitpokhrel v1.7.0](https://github.com/ankitpokhrel/jira-cli/releases/tag/v1.7.0), [rvben v0.4.25](https://github.com/rvben/jira-cli/tree/v0.4.25) and Jira CLI 0.1.0. A dash means the reviewed command does not offer that feature.

| Feature | ankitpokhrel | rvben | This CLI |
| --- | --- | --- | --- |
| Default limit | 100 | 50 | 100 |
| Maximum results | 100 | All with `--all` | All with `--all` |
| Fetch all pages | — | Yes | Yes |
| Cloud cursor traversal | — | Yes | Yes |
| Data Center offset | Yes | Yes | Yes |
| Independent page size | — | — | Yes |
| Incremental output across pages | — | — | NDJSON |
| Interactive TUI | Yes | Yes | Search, issue editing, boards and sprints |
| Default in pipes | Plain text | JSON | JSON |
| JSON | Yes | Yes | Yes |
| CSV | Yes | — | Yes |
| NDJSON | — | — | Yes |
| Built-in jq filters | — | — | Yes |

## Project settings and aliases

The CLI reads `.jira.toml` from the nearest Git root through the working directory. Closer settings override inherited values. Outside Git, it reads only the working directory. Pass `--config PATH` before a command to use one project file. Use `--no-config` with environment credentials to run issue commands without saved settings.

```toml
project = "DEMO"

[issue]
default_type = "Task"
fields = ["@default"]

[issue.queries]
mine = "assignee = currentUser()"

[fields.aliases]
points = "customfield_10016"

[fields.presets]
sprint = ["key", "summary", "points", "status"]

[aliases]
bugs = "issue list --type Bug --limit 50"
show = "issue view $1"
mine = "bugs --assignee @me $@"
```

Project files can select an existing profile. They cannot set a host, credentials or a read-only policy. An alias expands into CLI arguments. It cannot run a shell, replace a built-in command or supply `--yes`. Pass confirmation yourself. Project aliases cannot switch branches, manage credentials, change global settings, clear local data or set output file paths. Use `jira alias set mine 'issue list --assignee @me'` to save a global alias. Inspect aliases with `jira alias list` or `jira alias view mine`. Use `jira alias remove mine` to delete a global alias.

```sh
jira bugs --limit 10 --fields @sprint
jira show DEMO-1 --fields @detailed --exclude-fields description
jira issue list --fields @minimal --add-fields priority
```

## Reuse a search

Define local queries in `[issue.queries]` in `config.toml` or `.jira.toml`. A project query overrides a user query with the same name. Choose one source per search. Each replaces the default JQL and default project. Add `--project` to restrict the search explicitly.

```sh
jira issue list --query mine --unresolved --print-jql
jira issue list --filter 12345 --project OPS
jira issue list --filter "My issues" --open
jira issue list -q 'project = OPS ORDER BY updated DESC'
```

A numeric filter ID produces `filter = 12345` without a lookup. A name requires a Jira request even with `--print-jql` or `--dry-run`. Cloud checks all search pages for an exact, case-sensitive match. Data Center checks favourites only. If several IDs match, choose one in the terminal or pass `--filter ID` in scripts. For an offline preview, use `--offline --print-jql` with a local query, an ID or raw JQL.

### Manage local queries

`list` and `view` show the effective queries after project overrides. `set` and `remove` change only the user configuration. Use `--dry-run` to preview a change. A project override stays active until you change the project file.

```sh
jira query set assigned 'assignee = currentUser()'
jira query list
jira query view assigned
jira issue list --query assigned --unresolved
jira query remove assigned
```

### Manage Jira filters

`filter list` returns up to 100 visible filters in Cloud or 100 favourites in Data Center by default. Use `--all` for the full list. Use a numeric ID for `view`, `edit` and `delete`, including filters outside your Data Center favourites.

```sh
jira filter list --limit 20
jira filter view 12345
jira filter create --name "Open OPS" --jql 'project = OPS AND resolution IS EMPTY' --dry-run
jira filter edit 12345 --description "Open operations issues" --dry-run
jira filter delete 12345 --dry-run
```

Review each preview before you replace `--dry-run` with `--yes`. [Cloud uses the default sharing scope](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-filters/) when you create a filter. Check that setting first. Changes to a shared filter can affect other users.

Use `--name`, `--jql` or `--description` to edit a filter. Cloud requires a name. If you omit it, the CLI reads the current name from Jira even during a preview. Supply the current name explicitly for an offline preview. The CLI does not send ownership or permission fields.

## Filter and format issues

`--jq` runs once on the selected collection. `--jq-each` runs on each issue as pages arrive. Both receive Jira issue objects before field normalization. Filters cannot read the process environment or load files. Select only the fields your filter needs.

```sh
jira issue list --project DEMO --all --jq 'group_by(.fields.status.name) | map(length)'
jira issue list --project DEMO --all --jq-each '.key' -r
jira issue list --jq-each '{key, summary: .fields.summary}' --columns key,summary --csv
jira issue list --yaml --with-meta
```

For CSV and TSV, specify `--columns` when objects have different keys. Otherwise the first filtered object sets the columns. Use `--meta-file PATH` to write metadata to a new file. JSON and YAML support a `data` and `meta` envelope. NDJSON appends a final metadata record with `--with-meta`.

## Open Jira in a browser

```sh
jira issue view OPS-42 --open
jira issue list --project OPS --unresolved --open
jira issue create --project OPS --type Task --summary "Check login" --open --dry-run
```

With `--open`, view opens the issue and list opens the search with the same JQL. The CLI returns the browser URL for these two commands. A dry run shows the intended action without starting the browser.

On creation, replace `--dry-run` with `--yes` after review. The CLI creates the issue through the API and waits for attachments and description updates before it asks the system browser to open the saved issue. If the browser launcher fails, the CLI exits with code 10 and reports the issue URL. Open the link manually. Do not repeat creation.

## Answer required fields in a terminal

```sh
jira issue create --project OPS --dry-run
```

With a configured Jira site, the CLI reads the available issue types and required fields for your project. Select a type by number or pass `--type`. The CLI skips supplied fields and Jira defaults. Select allowed values by number, enter a comma-separated selection for multiple values, or supply JSON when requested. A blank answer cancels creation. Prompts go to stderr.

A preview can read metadata but cannot create an issue. Use `--yes` for a write. Each run collects its own answers. Offline previews and previews without a configured site ask only for a missing project, issue type or summary. Jira can require more fields when you submit.

The CLI skips these questions in CI, with `--json`, `--compact` or `--no-input`, or when any standard stream is redirected. For scripts, pass required values with flags or `--input`.

## Create issues from templates

Choose `bug`, `task` or `story` for a built-in issue type and Markdown outline. Supply the summary yourself or use the editor.

```sh
jira issue create --project OPS --template bug --summary "Checkout timeout" --editor --dry-run
```

Define a named template in your user `config.toml` or in a repository's `.jira.toml`. A closer definition replaces the entire template of the same name. Use `--no-config` for built-ins only.

```toml
[issue.templates.regression]
type = "Bug"
summary = "Regression in {{component}}"
description = """
## Steps to reproduce

{{steps}}
"""
priority = "High"
labels = ["regression", "{{component}}"]
```

```sh
jira issue create --project OPS --template regression \
  --var component=checkout --var 'steps=Submit an expired card' --dry-run
```

Only the five fields above are valid in a template. Choose the project separately. Templates cannot set the assignee, run commands or read files. Variables come from `--var` and expand once. Names accept ASCII letters, digits, hyphens and underscores. Values in the description can contain Markdown. Missing required variables and duplicate assignments stop the command.

A template fills missing fields and takes precedence over the default issue type. Values in `--input` override the template. Explicit field flags override the input. The editor runs last. Check the final project, issue type and fields before using `--yes`.

## Write descriptions and comments

New descriptions and comments accept Markdown by default. The CLI converts the text to [Atlassian Document Format](https://developer.atlassian.com/cloud/jira/platform/apis/document/structure/) for Cloud and Jira wiki markup for Data Center. Check your [Data Center renderer settings](https://confluence.atlassian.com/servicemanagementserver103/editing-and-collaborating-on-issues-1488596917.html) before you rely on rich text.

```sh
jira issue create --project OPS --type Task --summary "Test checkout" --description "**Steps** and expected results" --dry-run
jira issue comment OPS-42 --body "Ready for **review**" --dry-run
jira issue comment OPS-42 --format plain --body "Keep the * symbols" --dry-run
```

Use `--description-format` with `issue create` or `--format` with `issue comment`. Choose `markdown`, `plain`, `adf` (Cloud) or `wiki` (Data Center). Supply ADF as a JSON document with version 1. Data Center receives plain text directly. Its configured renderer can still interpret markup.

The converter supports headings, paragraphs, emphasis, links, lists, quotes, rules and code. Unsupported structures such as HTML and tables stop the command before submission. No external images are fetched. Use `--input` for native issue JSON. These conversion flags apply to new content only.

### Edit Cloud and Data Center issues in a text editor

```sh
export VISUAL="code --wait"
jira issue create --project OPS --type Task --editor --dry-run
jira issue edit OPS-42 --editor --dry-run
```

Set `VISUAL` or `EDITOR` to a command that waits for the file to close. Edit `summary` in the YAML header and the description in Markdown. Other fields come from the request. The editor runs last. Use `--yes` for a write. Each run opens a new draft, including after a preview.

Keep code spans such as `jira-adf:1:mention` intact. They represent original ADF content, including mentions, smart links, media and blocks that cannot round-trip through Markdown. Keep block markers in separate paragraphs. Removing a marker requires `--allow-lossy`. Duplicate or unknown markers stop the edit. Use `--upload-assets` separately.

On Data Center, the default Markdown editor converts common wiki headings, emphasis, links and simple lists. A marker such as `jira-wiki:1` protects a macro or any block that cannot be converted back exactly. A marker can cover the entire description if the boundaries are ambiguous. Keep it in its own paragraph. The CLI checks the round trip before opening the editor.

Choose the mode for the field's [configured renderer](https://confluence.atlassian.com/adminjiraserver0907/configuring-renderers-1224781429.html). The CLI does not detect it automatically. Both native modes expose the original string directly, without marker protection or Markdown conversion.

```sh
jira issue edit OPS-42 --editor --description-format wiki --dry-run
jira issue edit OPS-42 --editor --description-format plain --dry-run
```

Editing an existing issue reads Jira even for a preview. An unchanged draft with no other changes sends no update. Before writing, the CLI reads the issue again. If it detects a conflict, it exits with code 6. This check cannot prevent changes between the last read and the write. On failure, review the local draft at the reported path. Reopen the issue and copy your edits into the fresh draft without copying old markers. Delete the saved draft when finished.

### Upload Markdown images

Use `--description-file` for a new issue or `--body-file` for a comment. A document can contain Markdown such as `![Response time](images/chart.png)`. Add `--upload-assets` explicitly to include the image.

```sh
jira issue create --project OPS --type Task --summary "Latency" --description-file report.md --upload-assets --dry-run
jira issue comment OPS-42 --body-file report.md --upload-assets --dry-run
```

Review the filenames and sizes before replacing `--dry-run` with `--yes`. The CLI resolves relative paths inside the document directory. Inline Markdown uses the current directory. External URLs, absolute paths, parent traversal and symbolic links in image paths stop the command. Repeated references share one upload. Give different files distinct filenames.

Cloud uses the alternative text as a link to the attachment. An empty label uses the filename. The preview uses `attachment:filename` until Jira assigns an ID. For new issues, the CLI saves the text, uploads the files, then checks the description before adding links. The preview shows the final description under `afterUpload`. A detected concurrent edit stops the update. The read and update are separate requests. For comments, the CLI uploads files before it submits the text.

Data Center uses the inline wiki form `!chart.png!`. Check that the field uses the wiki renderer. After a partial failure, inspect the issue and attachments before retrying.

## Attach files

Use one `--attach` per file. Use `--attach -` for standard input. The CLI sends all files in one multipart request.

```sh
jira issue attach OPS-42 --attach report.pdf --attach chart.png --dry-run
jira issue create --project OPS --type Task --summary "Review report" --attach report.pdf --dry-run
printf 'test log' | jira issue attach OPS-42 --attach - --stdin-name test.log --yes
```

The preview shows filenames and local sizes. It leaves standard input unread. Before a live change, the CLI checks Jira's attachment settings and the per-file limit. It streams regular files and uses a temporary file to measure standard input. Use a separate source for `--input` when standard input supplies an attachment.

For `issue create` or `issue edit`, Jira saves the issue before it accepts the upload. If the upload fails, exit code 10 and the issue key identify the partial change. Inspect the issue first. Use `issue attach` for missing files only.

## Git context

On `feature/OPS-42-login`, `jira issue view` reads OPS-42. An explicit key always takes precedence. Use uppercase project keys in the branch name. When the branch contains multiple keys, select one in the terminal. In CI, JSON output or `--no-input` mode, pass the desired key explicitly.

Changes require a key or `--from-branch`. The `--yes` flag confirms a change after target selection.

```sh
jira issue view
jira issue edit --from-branch --add labels=triage --dry-run
jira issue move --from-branch --project OPS --type 10002 --dry-run
```

Use `jira status` to list the branch and its issue keys locally. Use `jira issue start OPS-42` to create a branch from HEAD. The default name is `feature/OPS-42-login-form` for a summary of “Login Form”. The CLI reads the Jira summary even in preview mode and uses up to 48 characters of its lowercase slug. Use `--branch feature/OPS-42` or set `branch_format = "feature/{key}"` under `[git]` to keep summaries out of branch names and work offline.

```sh
jira issue start OPS-42 --dry-run
jira issue start OPS-42 --transition 11 --yes
jira issue checkout OPS-42
jira issue checkout OPS-42 --branch feature/OPS-42-login-form
```

`checkout` only switches to existing local branches. Both commands skip Git hooks and never push. To change the workflow status after a successful switch, supply both `--transition ID` and `--yes`. If the transition fails, the new branch remains checked out. Check the issue status before retrying.

## Workflow, assignment and deletion

```sh
jira issue transitions OPS-42
jira issue transition OPS-42 --id 31 --dry-run
jira issue assign OPS-42 --user @me --dry-run
jira issue delete OPS-42 --dry-run
```

Choose the transition ID from the workflow for this issue. For assignment, pass a Cloud account ID or a Data Center username. The value `@me` requires an online identity lookup even during preview. Deleting subtasks requires `--delete-subtasks`. Review the request and replace `--dry-run` with `--yes` to submit a change.

## Edit and move issues

Use `--field` for a named value and `--field-json` for an exact JSON value. Pass a field ID when the name is ambiguous. Use `--add` and `--remove` for native Jira operations. Only use `--read-modify-write` if the field requires replacing a collection. Concurrent changes to the collection can be lost.

```sh
jira issue edit QA-1 --add labels=triage --remove labels=stale --dry-run
jira issue edit QA-1 --field-json 'customfield_10042=5' --clear priority --dry-run
jira issue move QA-1 --project OPS --type 10002 --dry-run
jira issue move QA-1 --project OPS --type 10002 --yes
```

Cloud uses [Bulk Move](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issue-bulk-operations/). Supply the destination issue type ID. For a subtask destination, add `--parent OPS-3`. The preview shows `inferSubtaskTypeDefault: false` by default. Jira may require manual subtask mapping. Add `--include-subtasks` only if Jira can move the subtasks and choose their destination type.

The CLI submits once and polls for up to two minutes. Use `--no-wait` to return the task ID immediately. Check the task after an interruption with `jira api cloud issue-bulk-operations get-bulk-operation-progress --task-id 321`. A timeout leaves the task running on Jira. A completed task with failed or inaccessible issues returns a nonzero exit code. Data Center returns `UNSUPPORTED` and a link to the issue for manual transfer.

### Delete only the selected issues

```sh
jira issue delete --jql 'key in (QA-1, QA-2)' --all --dry-run
jira issue delete --jql 'key in (QA-1, QA-2)' --all
jira issue delete --apply-plan PLAN_ID --dry-run
```

The first command previews the selection. The second saves the exact IDs and subtask relationships for 24 hours. Review the saved plan before using `jira issue delete --apply-plan PLAN_ID --yes`. Deletion is irreversible.

Select every subtask explicitly. A missing child, including one excluded by `--limit`, stops the entire plan. The CLI lists the missing children reported by Jira. Before applying the plan it checks the remaining relationships again. An incomplete response or a changed relationship stops the run before the first pending deletion.

Cloud and Data Center delete issues individually, children before parents. Each request sets `deleteSubtasks=false` to prevent cascading deletes. The single-issue flag `--delete-subtasks` is unavailable for plans. The CLI records each confirmed deletion. If the result is uncertain, it stops without retrying. Inspect `--apply-plan PLAN_ID --dry-run` and check Jira before preparing a new plan. A missing issue can also indicate lost access. Completed deletions cannot be rolled back.

### Transition issues by destination or ID

```sh
jira issue transition QA-1 --to Done --dry-run
jira issue transition --jql 'project = QA ORDER BY key' --to Done --limit 25
jira issue transition --apply-plan PLAN_ID --dry-run
jira issue transition --apply-plan PLAN_ID --yes
```

Use `--to` for the destination status name or `--id` for a transition ID. For example, a transition named **Resolve** can lead to **Done**. Name matching ignores case and requires a connection. Use `--all` instead of `--limit` to select all matches.

The CLI saves the issue IDs, transition IDs and destination status IDs for 24 hours. Cloud groups issues by workflow and uses Bulk Transition. Data Center reads the transitions of each issue and applies them sequentially. Different workflows can use different transition IDs to reach the same status. Missing or ambiguous transitions, conflicting destination IDs and required fields without defaults stop planning. Check the reported issue keys before trying again.

Before submission the CLI checks the remaining transitions against the saved IDs. A workflow can still change after this check. Resume an interrupted run with the same plan ID. The CLI polls a known Cloud task or checks the current status before continuing. A matching status confirms the destination only. It cannot prove which action produced it. Review any replacement plan before approving it.

### Edit issues by JQL

```sh
jira issue edit --jql 'project = QA ORDER BY key' --limit 25 --priority High --add labels=triage
jira issue edit --apply-plan PLAN_ID --dry-run
jira issue edit --apply-plan PLAN_ID --yes
```

The first command saves the exact IDs and changes for 24 hours. Replace `PLAN_ID` with the returned ID. Use `--all` instead of `--limit` to include all matches. A preview with `--jql --dry-run` does not save a plan. Check `changes.strategy`, `changes.reason` and `changes.payload` before approval.

Cloud checks [Bulk Edit](https://developer.atlassian.com/cloud/jira/platform/rest/v3/api-group-issue-bulk-operations/) metadata for supported mappings. These include summary, priority, issue type, assignee, reporter, labels and components. The CLI uses `bulk` only if all changes can use the same mapping for all selected IDs. Other fields, unavailable options and mixed collection operations select `sequential` for the whole plan. Data Center always uses `sequential`. A failed metadata request stops planning. The CLI never switches strategy after submission.

Use field flags or a JSON document with `fields` and `update` operations (`set`, `add`, `remove`). The editor and read-modify-write require a single issue. Plans exclude attachments, comments, worklogs and issue links. Do not pass changes again with `--apply-plan`. The CLI stops on error. To resume, use the same plan ID. The CLI checks a known Cloud task or reads the affected fields before continuing an interrupted write. If Jira omits a required field, recovery stops. If the result is uncertain, review the remaining IDs and confirm the replacement plan separately.

### Assign issues by JQL

```sh
jira issue assign --jql 'project = QA AND assignee is EMPTY ORDER BY key' --user @me --limit 25
jira issue assign --apply-plan PLAN_ID --dry-run
jira issue assign --apply-plan PLAN_ID --yes
```

Choose a Cloud account ID, a Data Center username or `@me`. Use `--all` instead of `--limit` to include all matches. The first command saves the exact issue IDs and assignee for 24 hours. Add `--dry-run` to preview without saving. Review the saved plan before applying it with the same site, profile and account. Applying the plan does not run the query again.

Cloud sends Bulk Edit requests for up to 1,000 IDs at a time and verifies the IDs in the task result. Data Center assigns one issue at a time and saves progress after each success. Both stop on failure. To resume, run the same apply command. The CLI polls a known Cloud task or reads the current assignee for an uncertain write. A matching assignee counts as complete. If an uncertain result does not match, inspect the replacement plan and confirm that the original operation stopped before approving its new ID.

### Plan a Cloud move by JQL

```sh
jira issue move --jql 'project = QA ORDER BY key' --limit 50 --project OPS --type 10002
jira plan
jira issue move --apply-plan PLAN_ID --dry-run
jira issue move --apply-plan PLAN_ID --yes
jira plan --clear PLAN_ID --yes
```

Replace `PLAN_ID` with the returned `planId`. Use `--all` instead of `--limit` to select every matching issue. The first command saves the exact issue IDs and destination for 24 hours. Adding `--dry-run` to that command previews the selection without saving a plan. Automatic subtask moves are disabled for plans.

Apply with the same site, profile and Cloud account. The CLI uses the saved IDs and sends up to 1,000 per batch. It checks the IDs returned by Jira before starting another batch. A failed check stops the operation. Run the same apply command to resume polling a known task. If a submission loses its task ID, run the same apply command to reconcile the interrupted batch. Add `--dry-run` to preview recovery without changing the saved plan.

The CLI reads the frozen IDs and checks the destination project, issue type and explicit parent. Missing issues stop recovery. If every issue matches, the plan completes. Otherwise the CLI returns `confirmation_required` and a new `planId` for the remaining IDs, including unsubmitted batches. Review this list and apply the **new** ID with `--yes`. The original plan cannot submit again. The CLI rechecks the replacement batch before sending it. Jira can still finish an earlier task after a check, so confirm that the original operation has stopped before approving the new plan.

`state.db` lives beside `config.toml`. It stores the plan locally in SQLite. Protect this directory as user data. The CLI clears change values after successful completion or when it next opens the database after expiration. It keeps IDs and progress until you clear the plan. Clearing a local plan does not cancel work on Jira.

## API pagination

Use `jira schema cloud audit-records list` to see the CLI flag for each field. The `name` and `wire` values describe the SDK field and HTTP parameter. Use `flag` when you construct a command.

For generated JSON operations, `--with-meta` includes the number of API requests. During pagination the CLI includes `total` when Jira provides it. It reports `hasMore` when the response or a local cutoff establishes whether more items exist. A repeated pagination position stops the command with an error.

For one JSON response, `--jq` receives the original response object. For example, `jira api cloud issues get QA-1 --jq '.fields.summary' -r` prints the summary. When pagination selects items, `--jq` receives the collection and `--jq-each` processes each item.

By default, generated commands return one Jira response. For the 215 operations with pagination metadata, use `--all`, `--limit`, `--offset` or `--paginate OFFSET:LIMIT` to collect items. Use `--pages` to preserve whole response envelopes. With `--pages`, limits stop at page boundaries. The native `limit` and `offset` parameters on these operations use `--api-limit` and `--api-offset`. Use `--page-size` if the endpoint supports it.

```sh
jira api cloud audit-records list --api-limit 20 --api-offset 10
jira api cloud audit-records list --limit 100 --page-size 20 --ndjson
jira api cloud audit-records list --all --pages
```

Jira Service Management Data Center participant changes send one confirmed write. Subsequent pages use GET.

## Manual requests

Use a relative path on the configured site. GET is the default. Choose a method explicitly for a JSON body. Pass strings with `-f`, typed JSON values with `-F` and query parameters with `-q`. An input document supplies the initial body. Field arguments override individual keys. Escape a literal dot with a backslash. Use `[]` to append array items.

```sh
jira api /rest/api/3/myself --jq '.displayName' -r
jira api /rest/api/3/issue -X POST -f fields.project.key=DEMO -f fields.issuetype.name=Task -f fields.summary=Demo -f 'fields.labels[]=api' --dry-run
jira api /rest/api/3/attachment/content/10001 --output-file report.pdf
```

The client does not follow redirects or accept authorization overrides. Binary output requires a file or a pipe. Downloads use a temporary file in the destination directory. Pass `--overwrite` to replace an existing file.

## Development

Run `cargo test --locked --workspace`. To regenerate, use [apis-code-gen](https://github.com/MrRefactoring/apis-code-gen/commit/2c330cd5c7bf5f5c2a49a9f01e848002ea919618) in a sibling checkout. Run `pnpm install --frozen-lockfile` and `pnpm start:jira:cli` there. Review changes in `crates/api/src/generated` against the SDK manifest.

## Profiles and field metadata

Use `jira auth login -p demo` to verify a Data Center PAT or a Cloud API token against the configured Jira site. For Cloud, set `--email` when you create the profile. The command prompts for the token or reads it from standard input with `--with-token`. After verification, the CLI saves the token in the operating system credential store. Run `jira auth logout -p demo` to remove the stored credential.

The CLI sends authenticated requests directly to the configured Jira site or the relevant Atlassian API. No service operated by the CLI maintainers receives the token. The CLI does not write tokens to TOML or SQLite and has no plaintext fallback.

For Cloud automation without a saved profile, supply `JIRA_HOST`, `JIRA_TYPE=cloud`, `JIRA_EMAIL` and `JIRA_API_TOKEN` in the process environment. The CLI does not persist the environment token.

Use `jira field search points` to find fields. Use `jira field view customfield_10016` to disambiguate a name. The field catalog expires after one hour. If a cached lookup fails, `field view` refreshes the catalog once. The cache key includes the account, site and profile. Run `jira field refresh` to replace it, `jira field list --no-cache` to skip it, or `jira cache clear` to remove all local field catalogs and cached JQL names.

Use `--profile` (`-p`) to select all accounts with that exact profile name. Without this flag, cache commands cover all profiles, including entries without a profile. Use `--kind fields` for field catalogs or `--kind labels` for JQL names. Omit `--kind` to select both. These commands work offline.

```sh
jira cache status -p work
jira cache clear -p work --kind labels --dry-run
jira cache clear -p work --kind labels
```

For a spreadsheet, use `jira issue list --project DEMO --fields summary,status --csv`. For a pipe, select `--json`, `--ndjson`, `--tsv` or `--markdown`. Use `jira completion zsh` to print the shell definitions. See [agent instructions](llms.txt) and the [optional skill](skills/jira/SKILL.md).

See [distribution rehearsal](docs/distribution.md) for a local npm installation test.

## Shell completion

Type `jira api cloud issues get --fi` and press Tab to see `--fields` and `--fields-by-keys`. Both `jira` and `jrs` read the local API catalog without connecting to Jira.

Global npm installs with lifecycle scripts enabled and the local shell installer set up dynamic completion for the detected shell. For Cargo, standalone binaries or skipped npm scripts, run `jira version` in an interactive terminal to trigger setup. The CLI asks before changing a shell profile. Start a new shell after setup.

```sh
jira completion status
jira completion install --shell zsh --dry-run
jira completion install --shell zsh
jira completion uninstall --shell zsh
```

Select `bash`, `zsh`, `fish` or `powershell` explicitly if your current shell differs from `$SHELL`. Bash uses bash-completion by default. Without it, run `jira completion install --shell bash --activate` to enable completion through `.bashrc`.

Keep `JIRA_NO_COMPLETION=1` set during installation and subsequent runs to skip automatic setup. Uninstall disables automatic setup for that shell until you run `completion install` again. The CLI updates managed scripts on version changes and preserves files you edited. Status reports user files and profile setup. Homebrew manages its own files separately.

To print a dynamic script, run `jira completion zsh --dynamic`. Omit `--dynamic` for static top-level commands. Use `jrs` to print a script for the alternate command.
