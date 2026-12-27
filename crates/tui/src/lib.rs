mod board;
pub use board::{Board, BoardRequest, BoardTab, SPRINT_GROUPS};
mod card_moves;
mod conflicts;
mod create;
pub use conflicts::Conflict;
mod drafts;
mod field_kind;
mod filters;
mod saved_filters;
pub use saved_filters::{FilterInfo, FilterRequest, SavedFilter};
mod markdown;
mod picker;
pub use picker::{Source, choice_id, choice_value, multiple, selectable};
mod drag;
pub use create::{CreateField, CreatePage, CreateReply, CreateRequest};
mod rank;
pub use rank::RankChange;
mod issue_actions;
pub use card_moves::CardMove;
pub use issue_actions::{IssueAction, IssueForm, IssueReply, IssueRequest};
mod completion;
mod navigation;
mod sprint_actions;
mod sprint_transfer;
pub use sprint_transfer::{SprintRef, SprintTransfer};
mod sprints;
use completion::Hints;
pub use completion::{Catalog, Entity, Lookup, Response, Suggestion, Values};
use jira::jql::parser::{TokenKind, parse};
pub use navigation::{Entry, NavPage, NavRequest, Section, Target};
use ratatui::{
    crossterm::{
        ExecutableCommand,
        event::{
            self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
            KeyModifiers, KeyboardEnhancementFlags, MouseButton, MouseEventKind,
            PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
        },
    },
    prelude::*,
    widgets::{Block, List, ListItem, ListState, Paragraph, Wrap},
};
use serde_json::Value;
pub use sprint_actions::{SprintAction, SprintChange, SprintError, SprintTotals};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Browse,
    Find,
    Query,
}

pub enum Validation {
    Valid,
    Warning(String),
    Invalid(String),
    Failed,
}

struct Browser {
    builder: Option<filters::Builder>,
    conflicts: Option<conflicts::Dialog>,
    drafts: drafts::Drafts,
    query: String,
    filter: String,
    draft: String,
    cursor: usize,
    saved: saved_filters::Session,
    hints: Hints,
    notice: Option<Validation>,
    search_failed: bool,
    offer_reset: bool,
    sidebar: navigation::Sidebar,
    board: Option<Board>,
    empty_column: usize,
    panels: Vec<drag::Panel>,
    drag: Option<drag::Drag>,
    project: Option<String>,
    form_calendar: Option<filters::calendar::Calendar>,
    picker: Option<picker::Picker>,
    create: Option<create::Dialog>,
    created: Option<String>,
    rank: Option<rank::Dialog>,
    transfer: Option<sprint_transfer::Dialog>,
    tabs: [Rect; 4],
    list_area: Rect,
    read_only: bool,
    dc: bool,
    issue_menu: Option<issue_actions::Menu>,
    moves: Option<card_moves::Dialog>,
    dialog: Option<sprint_actions::Dialog>,
    feedback: Option<&'static str>,
    mode: Mode,
    rows: Vec<Value>,
    visible: Vec<usize>,
    selection: ListState,
    detail: bool,
    help: bool,
}

fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn label(row: &Value, key: &str) -> String {
    clean(row[key].as_str().unwrap_or(""))
}

impl Browser {
    fn new(query: String, rows: Vec<Value>) -> Self {
        let mut state = Self {
            builder: None,
            conflicts: None,
            drafts: Default::default(),
            query,
            filter: String::new(),
            draft: String::new(),
            cursor: 0,
            saved: Default::default(),
            hints: Hints::default(),
            notice: None,
            search_failed: false,
            offer_reset: false,
            sidebar: navigation::Sidebar::default(),
            board: None,
            empty_column: 0,
            panels: vec![],
            drag: None,
            project: None,
            form_calendar: None,
            picker: None,
            create: None,
            created: None,
            rank: None,
            transfer: None,
            tabs: [Rect::default(); 4],
            list_area: Rect::default(),
            read_only: true,
            dc: false,
            issue_menu: None,
            moves: None,
            dialog: None,
            feedback: None,
            mode: Mode::Browse,
            rows,
            visible: vec![],
            selection: ListState::default(),
            detail: false,
            help: false,
        };
        state.filter_rows();
        state
    }

    fn selected(&self) -> Option<&Value> {
        self.selection
            .selected()
            .and_then(|i| self.visible.get(i))
            .map(|&i| &self.rows[i])
    }

    fn filter_rows(&mut self) {
        let needle = if self.mode == Mode::Find {
            &self.draft
        } else {
            &self.filter
        }
        .to_lowercase();
        self.visible = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| {
                (self
                    .board
                    .as_ref()
                    .is_some_and(|b| b.tab == BoardTab::Sprints)
                    && sprints::header(r).is_some())
                    || needle.is_empty()
                    || ["key", "summary", "status", "assignee"]
                        .iter()
                        .any(|k| label(r, k).to_lowercase().contains(&needle))
            })
            .map(|(i, _)| i)
            .collect();
        self.selection
            .select((!self.visible.is_empty()).then_some(0));
    }

    fn refresh(&mut self, query: String, rows: Vec<Value>) {
        let key = self.selected().map(|r| label(r, "key"));
        if self.query != query {
            self.filter.clear();
        }
        self.query = query;
        self.rows = rows;
        self.filter_rows();
        if let Some(key) = key
            && let Some(i) = self
                .visible
                .iter()
                .position(|&i| self.rows[i]["key"] == key)
        {
            self.selection.select(Some(i));
        }
    }

    fn reload(&self) -> Action {
        match &self.board {
            Some(board) => Action::ReloadBoard(board.request),
            None => Action::Search(self.query.clone()),
        }
    }

    fn set_view(&mut self, mut view: View) {
        let returning = self.board.as_ref().and_then(|b| b.request.sprint_issues);
        let sprints = view
            .board
            .as_ref()
            .is_some_and(|b| b.tab == BoardTab::Sprints);
        if sprints {
            view.rows = sprints::group_rows(view.rows);
        }
        if self.board.as_ref().map(|b| b.tab) != view.board.as_ref().map(|b| b.tab) {
            self.filter.clear();
            self.detail = false;
        }
        self.project = view.project;
        self.board = view.board;
        self.empty_column = 0;
        self.search_failed = false;
        self.refresh(view.query, view.rows);
        if sprints && let Some(sid) = returning {
            let key = format!("#{sid}");
            if let Some(pos) = self
                .visible
                .iter()
                .position(|&i| self.rows[i]["key"] == key)
            {
                self.selection.select(Some(pos));
            }
        }
        if self.selected().is_none() {
            self.detail = false;
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        if self.saved.open() {
            self.saved.draw(frame, &self.draft, self.read_only, self.dc);
            return;
        }
        let area = frame.area();
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(2),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let text = if self.mode == Mode::Query {
            &self.draft
        } else {
            &self.query
        };
        let parsed = parse(text);
        let mut spans = vec![Span::styled(" JQL  ", Style::new().cyan().bold())];
        let mut last = 0;
        for token in parsed.tokens() {
            let color = match token.kind {
                TokenKind::Field => Color::Cyan,
                TokenKind::Keyword | TokenKind::Operator => Color::Yellow,
                TokenKind::Function => Color::Magenta,
                TokenKind::Invalid => Color::Red,
                _ => Color::Green,
            };
            spans.push(Span::raw(clean(&text[last..token.span.start])));
            spans.push(Span::styled(clean(&text[token.span.clone()]), color));
            last = token.span.end;
        }
        spans.push(Span::raw(clean(&text[last..])));

        let line = match &self.board {
            Some(board) if self.mode != Mode::Query => {
                Line::from(format!(" {}", clean(&board.title)).cyan().bold())
            }
            _ => Line::from(spans),
        };
        let cursor = if self.mode == Mode::Query {
            6 + Span::raw(clean(&text[..self.cursor])).width()
        } else {
            0
        };
        let scroll = cursor.saturating_sub(header.width.saturating_sub(1) as usize);
        if self.mode == Mode::Query && self.builder.is_none() && !header.is_empty() {
            frame.set_cursor_position((header.x + (cursor - scroll) as u16, header.y));
        }
        let info = match self.mode {
            Mode::Query => parsed.diagnostics().first().map_or_else(
                || {
                    if self.builder.is_some() {
                        " Visual filters · Ctrl+S to search Jira".into()
                    } else {
                        " Enter to search Jira".to_owned()
                    }
                },
                |d| format!(" {} at byte {}", d.message, d.span.start),
            ),
            Mode::Find => format!(
                " /{}▏{}",
                clean(&self.draft[..self.cursor]),
                clean(&self.draft[self.cursor..])
            ),
            Mode::Browse => {
                if self.filter.is_empty() {
                    String::new()
                } else {
                    format!(" /{}", clean(&self.filter))
                }
            }
        };
        let [first, second] = Layout::vertical([Constraint::Length(1); 2]).areas(header);
        frame.render_widget(Paragraph::new(line).scroll((0, scroll as u16)), first);
        let message = match &self.notice {
            Some(Validation::Valid) => " JQL valid".green(),
            Some(Validation::Warning(text)) => format!(" Jira warning: {}", clean(text)).yellow(),
            Some(Validation::Invalid(text)) => format!(" Invalid JQL: {}", clean(text)).red(),
            Some(Validation::Failed) => " Could not validate JQL with Jira".red(),
            None if self.created.is_some() => format!(
                " Created {}{}",
                self.created.as_deref().unwrap_or_default(),
                self.feedback.unwrap_or_default()
            )
            .green(),
            None if self.feedback.is_some() => self.feedback.unwrap_or_default().yellow(),
            None if self.search_failed => " Search failed. Previous results retained.".red(),
            None if self.offer_reset && self.mode == Mode::Browse => {
                " Filter unavailable. My issues shown. F2 Reset locally · Esc Keep".yellow()
            }
            None if self.drafts.failed => {
                " Local drafts unavailable. Changes may not be saved.".red()
            }
            None if self.mode == Mode::Browse && self.drafts.available() => {
                " F6 Restore local drafts".yellow()
            }
            None => info.yellow(),
        };
        frame.render_widget(Paragraph::new(message), second);
        if let Some(builder) = &self.builder {
            builder.draw(frame, body, footer, &self.hints);
            if let Some(picker) = &self.picker {
                picker.draw(frame)
            }
            return;
        }
        let body = if let Some(board) = &self.board
            && self.mode == Mode::Browse
        {
            let [tabs, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(body);
            self.tabs = board.draw_tabs(frame, tabs);
            rest
        } else {
            self.tabs = [Rect::default(); 4];
            body
        };
        self.panels.clear();
        let content = self.sidebar.draw(frame, body, self.detail);
        let [left, right] = if self.detail {
            [Rect::default(), content]
        } else if let Some(board) = &self.board
            && board.tab == BoardTab::Board
            && !board.columns.is_empty()
        {
            if !content.is_empty() {
                self.panels = self.draw_board(frame, content, board);
            }
            [Rect::default(), Rect::default()]
        } else if content.width >= 92 {
            Layout::horizontal([Constraint::Percentage(60), Constraint::Percentage(40)])
                .areas(content)
        } else {
            [content, Rect::default()]
        };
        self.list_area = Block::bordered().inner(left);
        if !left.is_empty() {
            let groups = self.board.as_ref().filter(|b| b.tab == BoardTab::Sprints);
            let items = self.visible.iter().map(|&i| {
                let r = &self.rows[i];
                if let Some(board) = groups
                    && let Some(g) = sprints::header(r)
                {
                    let arrow = if board.request.expanded[g] {
                        "▾"
                    } else {
                        "▸"
                    };
                    return ListItem::new(format!(" {arrow} {}", SPRINT_GROUPS[g]).cyan().bold());
                }
                ListItem::new(Line::from(vec![
                    format!(" {:<12}", label(r, "key")).cyan(),
                    format!(" {:<14} ", label(r, "status")).yellow(),
                    label(r, "summary").into(),
                ]))
            });
            let title = if groups.is_some() {
                " Sprints ".to_owned()
            } else {
                format!(" Issues  {} / {} ", self.visible.len(), self.rows.len())
            };
            let block = Block::bordered().title(title);
            if self.visible.is_empty() {
                frame.render_widget(Paragraph::new(" No matching issues").block(block), left);
            } else {
                frame.render_stateful_widget(
                    List::new(items)
                        .block(block)
                        .highlight_style(Style::new().reversed())
                        .highlight_symbol("›"),
                    left,
                    &mut self.selection,
                );
            }
        }
        if !right.is_empty()
            && let Some(row) = self.selected()
            && !(self
                .board
                .as_ref()
                .is_some_and(|b| b.tab == BoardTab::Sprints)
                && sprints::header(row).is_some())
        {
            let mut lines = vec![Line::from(label(row, "summary").bold()), Line::default()];
            if let Some(fields) = row.as_object() {
                for (key, value) in fields {
                    if !matches!(key.as_str(), "summary" | "key") && !value.is_null() {
                        let text = value
                            .as_str()
                            .map(clean)
                            .unwrap_or_else(|| clean(&value.to_string()));
                        lines.push(Line::from(vec![
                            format!("{}  ", clean(key)).cyan(),
                            text.into(),
                        ]));
                    }
                }
            }
            frame.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .block(Block::bordered().title(format!(" {} ", label(row, "key")))),
                right,
            );
        }
        self.hints.draw(frame, body, (cursor - scroll) as u16);
        if self.sidebar.focused {
            frame.render_widget(Paragraph::new(self.sidebar.hint()).reversed(), footer);
            return;
        }
        let hint = match self.mode {
            Mode::Browse if self.drag.as_ref().is_some_and(|d| d.rows.is_some()) => {
                " Green: available   Hold at edge to scroll   Drop to review   Esc Cancel"
            }
            Mode::Browse if self.drag.as_ref().is_some_and(|d| d.moved) => {
                " Drop on another issue to review rank   Esc Cancel"
            }
            Mode::Browse
                if !self.read_only
                    && self.visible.is_empty()
                    && !self
                        .board
                        .as_ref()
                        .is_some_and(|b| b.tab == BoardTab::Sprints) =>
            {
                " c Create issue   Tab Menu   / Find   r Refresh   q Quit"
            }
            Mode::Browse if self.help && self.rank_view() && !self.read_only => {
                " Shift+↑↓ Rank   a Actions   Ctrl+P Commands   Esc Back   r Refresh   q Quit"
            }
            Mode::Browse if self.help => {
                " a Actions   Ctrl+P Commands   ↑/k ↓/j Move   Enter Details   Esc Back   r Refresh   q Quit"
            }
            Mode::Browse
                if self
                    .board
                    .as_ref()
                    .is_some_and(|b| b.tab == BoardTab::Sprints) =>
            {
                " a Actions  Ctrl+P Commands  Enter Toggle/open  ← Collapse  / Find  r Refresh  q Quit"
            }
            Mode::Browse
                if self
                    .board
                    .as_ref()
                    .is_some_and(|b| b.request.sprint_issues.is_some()) =>
            {
                " Tab Menu  Esc Sprints  Enter Details  / Find  r Refresh  q Quit"
            }
            Mode::Browse if self.kanban() && !self.read_only => {
                " c Create  a Actions  Ctrl+P Commands  m Move  Shift+←→ Adjacent  Enter Details  Tab Menu  r Refresh  q Quit"
            }
            Mode::Browse if self.board.as_ref().is_some_and(|b| b.sprints.len() > 1) => {
                " Tab Menu  s/S Sprint  ←→ Columns  ↑↓ Cards  Enter Details  r Refresh  q Quit"
            }
            Mode::Browse
                if self
                    .board
                    .as_ref()
                    .is_some_and(|b| b.tab == BoardTab::Board && !b.columns.is_empty()) =>
            {
                " Tab Menu  ←→ Columns  ↑↓ Cards  Enter Details  / Find  r Refresh  q Quit"
            }
            Mode::Browse => {
                " Tab Menu  a Actions  Ctrl+P Commands  Enter Details  / Find  Ctrl+F JQL  r Refresh  ? Help  q Quit"
            }
            Mode::Query if self.hints.open() => {
                " ↑↓ Select  Enter/Tab Insert  Esc Dismiss  F5 Validate"
            }
            Mode::Query => {
                " F2 Filters  F7 Saved filters  Ctrl+Space Suggest  F5 Validate  Enter Search  Ctrl+U Clear  Esc Cancel"
            }
            Mode::Find => " Enter Apply  Ctrl+U Clear  Esc Cancel",
        };
        frame.render_widget(Paragraph::new(hint).reversed(), footer);
        if let Some(dialog) = &mut self.create {
            dialog.draw(frame);
        }
        if let Some(dialog) = &mut self.transfer {
            dialog.draw(frame);
        }
        if let Some(rank) = &self.rank {
            self.draw_rank(frame, rank);
        }
        if let Some(menu) = &mut self.issue_menu {
            menu.draw(frame, self.dc);
        }
        if let Some(dialog) = self.moves.as_mut() {
            dialog.draw(frame);
        }
        if let Some(dialog) = self.dialog.as_mut() {
            dialog.draw(frame);
        }
        if let Some(p) = &self.picker {
            p.draw(frame)
        }
        if let Some(calendar) = &self.form_calendar {
            calendar.draw(frame)
        }
        self.drafts.draw(frame);
        if let Some(dialog) = &mut self.conflicts {
            dialog.draw(frame)
        }
    }

    fn edit(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        self.hints.close();
        match key.code {
            Esc => self.mode = Mode::Browse,
            F(5) | Enter if self.mode == Mode::Query && (key.code == F(5) || ctrl) => {
                return if self.draft.trim().is_empty() {
                    Action::Stay
                } else {
                    Action::Validate
                };
            }
            Enter if self.mode == Mode::Query => {
                if !self.draft.trim().is_empty() {
                    return Action::Search(self.draft.clone());
                }
                return Action::Stay;
            }
            Enter => {
                self.filter = self.draft.clone();
                self.mode = Mode::Browse;
            }
            Char('u') if ctrl => {
                self.draft.clear();
                self.cursor = 0;
            }
            Home => self.cursor = 0,
            End => self.cursor = self.draft.len(),
            Left | Backspace if self.cursor > 0 => {
                self.cursor = self.draft[..self.cursor]
                    .char_indices()
                    .next_back()
                    .unwrap()
                    .0;
                if key.code == Backspace {
                    self.draft.remove(self.cursor);
                }
            }
            Right if self.cursor < self.draft.len() => {
                self.cursor += self.draft[self.cursor..].chars().next().unwrap().len_utf8()
            }
            Delete if self.cursor < self.draft.len() => {
                self.draft.remove(self.cursor);
            }
            Char(c) if !ctrl && !c.is_control() => {
                self.draft.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            _ => return Action::Stay,
        }
        if self.mode == Mode::Query {
            if matches!(key.code, Char(_) | Backspace | Delete) {
                self.hints.update(&self.draft, self.cursor, false);
            }
        } else {
            self.filter_rows();
        }
        Action::Stay
    }

    fn markdown(&mut self) -> Option<markdown::Draft<'_>> {
        if let Some(form) = &mut self.create {
            return form.markdown();
        }
        self.issue_menu.as_mut()?.markdown()
    }
    fn key(&mut self, key: KeyEvent) -> Action {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == Char('c') {
            return Action::Quit;
        }
        self.feedback = None;
        self.created = None;
        if self.saved.open() {
            return self.saved.key(key, &self.draft, self.read_only, self.dc);
        }
        if self.conflicts.is_some() {
            if !ctrl {
                self.conflict_key(key.code)
            }
            return Action::Stay;
        }
        if self.drafts.open() {
            return self.drafts.key(key.code);
        }
        if let Some(mut draft) = self.markdown()
            && let Some(action) = draft.key(key)
        {
            return action;
        }
        if self.typed_key(key.code) || self.pick_key(key) {
            return Action::Stay;
        }
        if let Some(dialog) = &mut self.create {
            if key.code == Esc {
                self.create = None;
                return Action::Stay;
            }
            return dialog.key(key);
        }
        if let Some(dialog) = &mut self.transfer {
            if key.code == Esc {
                self.transfer = None;
                return Action::Stay;
            }
            return dialog.key(key);
        }
        if self.rank.is_some() {
            return self.rank_key(key);
        }
        if self.issue_menu.is_some() {
            return self.issue_key(key);
        }
        if self.drag.take().is_some() && key.code == Esc {
            return Action::Stay;
        }
        if let Some(dialog) = self.moves.as_mut() {
            if key.code == Esc {
                self.moves = None;
                return Action::Stay;
            }
            return dialog.key(key, self.dc);
        }
        if self.dialog.is_some() {
            return self.dialog_key(key);
        }
        self.search_failed = false;
        self.notice = None;
        if self.mode == Mode::Query {
            if let Some(action) = self.visual_key(key) {
                return action;
            }
            if key.code == F(7) {
                self.hints.close();
                self.saved.show();
                return Action::Stay;
            }
            if key.code == Null || (ctrl && matches!(key.code, Char(' ' | '@'))) {
                self.hints.update(&self.draft, self.cursor, true);
                return Action::Stay;
            }
            if self.hints.open() && !ctrl {
                match key.code {
                    Up | Down => self.hints.step(key.code == Down),
                    Tab | Enter => self.hints.accept(&mut self.draft, &mut self.cursor),
                    Esc => self.hints.close(),
                    _ => return self.edit(key),
                }
                return Action::Stay;
            }
        }
        if self.mode != Mode::Browse {
            return self.edit(key);
        }
        if key.code == F(6) {
            self.drafts.show();
            return Action::Stay;
        }
        if self.sidebar.focused {
            return self.sidebar.key(key.code);
        }
        if key.code == Char('c')
            && !ctrl
            && !self
                .board
                .as_ref()
                .is_some_and(|b| b.tab == BoardTab::Sprints)
        {
            return self.begin_create();
        }
        if (!ctrl && key.code == Char('a')) || (ctrl && key.code == Char('p')) {
            self.actions_for_row(ctrl);
            return Action::Stay;
        }
        if !ctrl
            && let Char(c @ '1'..='4') = key.code
            && self.board.is_some()
        {
            return self.switch_tab(c as usize - '1' as usize);
        }
        if !ctrl
            && let Char(c @ ('s' | 'S')) = key.code
            && let Some(board) = &self.board
            && board.sprints.len() > 1
        {
            return Action::ReloadBoard(BoardRequest {
                sprint: board.cycle(c == 'S'),
                ..board.request
            });
        }
        if let Some(action) = self.sprint_key(key.code) {
            return action;
        }
        if self.kanban()
            && !ctrl
            && (key.code == Char('m')
                || key.modifiers.contains(KeyModifiers::SHIFT) && matches!(key.code, Left | Right))
        {
            return self.begin_move(key.code);
        }
        if self.rank_view() && key.modifiers == KeyModifiers::SHIFT && matches!(key.code, Up | Down)
        {
            if self.read_only {
                self.feedback = Some(" Read-only profile.");
            } else {
                self.rank_neighbor(key.code == Up);
            }
            return Action::Stay;
        }
        if self.board_key(key.code) {
            return Action::Stay;
        }
        let last = self.visible.len().saturating_sub(1);
        let i = self.selection.selected().unwrap_or_default();
        match key.code {
            Char('q') => return Action::Quit,
            F(2) if self.offer_reset => {
                self.offer_reset = false;
                return Action::Reset;
            }
            Esc if self.offer_reset => self.offer_reset = false,
            Tab | BackTab | Left | Char('h') => {
                self.sidebar.focused = true;
                self.sidebar.hidden = false;
                self.detail = false;
            }
            Char('[') => self.sidebar.hidden = !self.sidebar.hidden,
            Char('?') => self.help = !self.help,
            Esc if self.help => self.help = false,
            Esc if self.detail => self.detail = false,
            Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.filter_rows();
            }
            Esc => return Action::Quit,
            Char('r') => return self.reload(),
            Char('f') if ctrl => {
                self.saved = Default::default();
                self.mode = Mode::Query;
                self.draft = self.query.clone();
                self.cursor = self.draft.len();
            }
            Char('/') => {
                self.mode = Mode::Find;
                self.draft = self.filter.clone();
                self.cursor = self.draft.len();
                self.detail = false;
            }
            _ if self.visible.is_empty() => {}
            Enter if self.selected().is_some() => self.detail = !self.detail,
            Up | Char('k') => self.selection.select(Some(i.saturating_sub(1))),
            Down | Char('j') => self.selection.select(Some((i + 1).min(last))),
            Home | Char('g') => self.selection.select(Some(0)),
            End | Char('G') => self.selection.select(Some(last)),
            _ => {}
        }
        Action::Stay
    }
}

enum Action {
    Resume,
    Editor,
    Stay,
    Quit,
    Reset,
    Load(NavRequest),
    Open(Target),
    ReloadBoard(BoardRequest),
    ExpandGroup(usize, BoardRequest),
    Transitions(String, Option<usize>),
    Issue(Box<IssueRequest>),
    Create(Box<CreateRequest>),
    Rank(RankChange),
    MoveCard(Box<CardMove>),
    PreviewSprint(i64, i64),
    SaveSprint(Box<SprintChange>),
    Filter(FilterRequest),
    Search(String),
    Validate,
}

struct Screen {
    mouse: bool,
    enhanced: bool,
}
impl Drop for Screen {
    fn drop(&mut self) {
        self.leave()
    }
}
impl Screen {
    fn leave(&mut self) {
        if self.mouse {
            let _ = std::io::stdout().execute(DisableMouseCapture);
        }
        if self.enhanced {
            let _ = std::io::stdout().execute(PopKeyboardEnhancementFlags);
        }
        self.mouse = false;
        self.enhanced = false;
        ratatui::restore();
    }
}

async fn until_input<T>(
    future: &mut (impl Future<Output = Result<T>> + Unpin),
) -> Result<Option<Result<T>>> {
    while !event::poll(Duration::ZERO)? {
        if let Ok(result) = tokio::time::timeout(Duration::from_millis(16), &mut *future).await {
            return Ok(Some(result));
        }
    }
    Ok(None)
}

pub struct View {
    pub project: Option<String>,
    pub query: String,
    pub rows: Vec<Value>,
    pub board: Option<Board>,
}

pub struct Start<W, P, T, M, I, R, C, S> {
    pub filter: S,
    pub drafts: Option<Result<jira_rs_cli_core::drafts::Store>>,
    pub create: C,
    pub rank: R,
    pub issue: I,
    pub transitions: T,
    pub move_card: M,
    pub preview: P,
    pub save: W,
    pub read_only: bool,
    pub dc: bool,
    pub view: View,
    pub refresh_seconds: u32,
}

pub async fn browse<F: Future<Output = Result<Response>>>(
    start: Start<
        impl AsyncFn(SprintChange) -> std::result::Result<(), SprintError>,
        impl AsyncFn(i64, i64) -> std::result::Result<SprintTotals, SprintError>,
        impl AsyncFn(String) -> std::result::Result<Vec<Value>, &'static str>,
        impl AsyncFn(CardMove) -> std::result::Result<(), &'static str>,
        impl AsyncFn(IssueRequest) -> std::result::Result<IssueReply, &'static str>,
        impl AsyncFn(RankChange) -> std::result::Result<(), &'static str>,
        impl AsyncFn(CreateRequest) -> CreateReply,
        impl AsyncFn(FilterRequest) -> std::result::Result<SavedFilter, &'static str>,
    >,
    load: impl AsyncFn(NavRequest) -> Result<NavPage>,
    open: impl AsyncFn(Target, bool) -> Result<View>,
    mut reset: Option<impl FnOnce() -> Result<()>>,
    mut search: impl AsyncFnMut(String, bool) -> Result<Vec<Value>>,
    mut validate: impl AsyncFnMut(String) -> Result<Validation>,
    lookup: impl Fn(Lookup) -> F,
) -> Result<()> {
    let mut browser = Browser::new(start.view.query, start.view.rows);
    browser.drafts.init(start.drafts);
    browser.project = start.view.project;
    browser.board = start.view.board;
    browser.read_only = start.read_only;
    browser.dc = start.dc;
    browser.offer_reset = reset.is_some();
    let mut terminal = ratatui::try_init()?;
    let mut screen = Screen {
        mouse: false,
        enhanced: std::io::stdout()
            .execute(PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
            ))
            .is_ok(),
    };
    let interval = Duration::from_secs(u64::from(start.refresh_seconds));
    let mut last = Instant::now();
    let mut pending = None;
    let mut navigation: Option<(NavRequest, _)> = None;
    'screen: loop {
        if !screen.mouse {
            std::io::stdout().execute(EnableMouseCapture)?;
            screen.mouse = true;
        }
        terminal.draw(|frame| browser.draw(frame))?;
        if let Some((request, future)) = &mut navigation
            && let Some(result) = until_input(future).await?
        {
            browser.sidebar.loaded(request.clone(), result.ok());
            navigation = None;
            continue 'screen;
        }
        let request = if browser.saved.open() {
            browser.saved.request()
        } else if let Some(p) = &browser.picker {
            p.request()
        } else {
            match &browser.issue_menu {
                Some(menu) => menu.lookup(),
                None => browser.hints.request().or_else(|| {
                    let builder = browser.builder.as_ref()?;
                    if !browser.hints.fields_loaded {
                        return Some((Lookup::Fields, Duration::ZERO));
                    }
                    builder
                        .missing_label(&browser.hints)
                        .map(|id| (Lookup::Label(id), Duration::ZERO))
                }),
            }
        };
        if let Some((key, delay)) = request {
            if pending.as_ref().is_none_or(|(k, _)| *k != key) {
                let future = lookup(key.clone());
                pending = Some((
                    key,
                    Box::pin(async move {
                        tokio::time::sleep(delay).await;
                        future.await
                    }),
                ));
            }
            let (key, future) = pending.as_mut().unwrap();
            if let Some(result) = until_input(future).await? {
                if browser.saved.open() {
                    browser.saved.receive(result.ok());
                } else if let Some(p) = &mut browser.picker {
                    p.receive(result.ok())
                } else if let Some(menu) = &mut browser.issue_menu {
                    menu.receive(key, result.ok());
                } else {
                    browser.hints.receive(key.clone(), result.ok());
                }
                pending = None;
                continue 'screen;
            }
        } else {
            pending = None;
        }
        if let Some(wait) = browser.scroll_wait()
            && !event::poll(wait)?
        {
            browser.scroll_drag();
            continue;
        }
        if let Some(wait) = browser.drafts.wait()
            && (wait.is_zero() || !event::poll(wait)?)
        {
            browser.drafts.save(false);
            if browser.drafts.failed {
                continue;
            }
        }
        let action = if !browser.drafts.open()
            && !interval.is_zero()
            && browser.create.is_none()
            && browser.transfer.is_none()
            && browser.rank.is_none()
            && browser.issue_menu.is_none()
            && browser.drag.is_none()
            && browser.moves.is_none()
            && browser.dialog.is_none()
            && browser.mode == Mode::Browse
            && !event::poll(interval.saturating_sub(last.elapsed()))?
        {
            browser.reload()
        } else {
            match event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => browser.key(key),
                Event::Resize(..) | Event::FocusLost => {
                    browser.drag = None;
                    Action::Stay
                }
                Event::Mouse(_) if browser.form_calendar.is_some() => continue,
                Event::Mouse(_) if browser.saved.open() || browser.builder.is_some() => continue,
                Event::Mouse(_) if browser.conflicts.is_some() || browser.drafts.open() => continue,
                Event::Mouse(_) if browser.picker.is_some() => continue,
                Event::Mouse(_) if browser.create.is_some() => continue,
                Event::Mouse(mouse) if browser.transfer.is_some() => {
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                        browser
                            .transfer
                            .as_mut()
                            .unwrap()
                            .click(Position::new(mouse.column, mouse.row));
                    }
                    Action::Stay
                }
                Event::Mouse(_) if browser.rank.is_some() => continue,
                Event::Mouse(mouse) if browser.issue_menu.is_some() => {
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                        browser.issue_click(Position::new(mouse.column, mouse.row))
                    } else {
                        continue;
                    }
                }
                Event::Mouse(_) if browser.moves.is_some() => continue,
                Event::Mouse(mouse) if browser.dialog.is_some() => {
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
                        browser.menu_click(Position::new(mouse.column, mouse.row))
                    } else {
                        continue;
                    }
                }
                Event::Mouse(mouse)
                    if browser.drag.is_some() && !matches!(mouse.kind, MouseEventKind::Down(_)) =>
                {
                    browser.drag_mouse(mouse)
                }
                Event::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Right)
                        && browser.mode == Mode::Browse
                        && !browser.sidebar.focused =>
                {
                    let pos = Position::new(mouse.column, mouse.row);
                    let row = if browser.list_area.contains(pos) {
                        Some(
                            browser.selection.offset()
                                + usize::from(mouse.row - browser.list_area.y),
                        )
                    } else {
                        browser.card_at(pos)
                    };
                    if let Some(row) = row.filter(|&i| i < browser.visible.len()) {
                        browser.selection.select(Some(row));
                        browser.actions_for_row(false);
                    }
                    Action::Stay
                }
                Event::Mouse(mouse)
                    if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                        && !browser.sidebar.focused =>
                {
                    let pos = Position::new(mouse.column, mouse.row);
                    browser.drag = None;
                    if let Some(i) = browser.tabs.iter().position(|tab| tab.contains(pos)) {
                        browser.switch_tab(i)
                    } else {
                        browser.press_card(pos);
                        Action::Stay
                    }
                }
                Event::Mouse(_) => continue,
                _ => Action::Stay,
            }
        };
        if !browser.sidebar.loading {
            navigation = None;
        }
        let submitting = match &action {
            Action::Issue(req) => {
                req.form.is_some() && matches!(req.action, IssueAction::Edit | IssueAction::Comment)
            }
            Action::Create(req) => {
                matches!(req.as_ref(), CreateRequest::Continue(p) if p.edit.is_some() || p.kind.is_some())
            }
            _ => false,
        };
        if submitting {
            browser.drafts.save(true);
            if browser.drafts.failed && browser.drafts.active() {
                let error = "Cannot update draft. Check local changes before saving.";
                if let Some(dialog) = &mut browser.create {
                    dialog.fail(error.into(), false)
                }
                if let Some(menu) = &mut browser.issue_menu {
                    menu.fail(error, false)
                }
                continue;
            }
        }
        let mut saved = false;
        match action {
            Action::Stay => {}
            Action::Resume => {
                if browser.resume(&start.create).await.is_err() {
                    browser.drafts.failed = true;
                }
            }
            Action::Editor => {
                browser.drafts.save(false);
                if let Some(mut draft) = browser.markdown() {
                    draft.external(&mut terminal, &mut screen)?;
                }
            }
            Action::Transitions(key, target) => match (start.transitions)(key).await {
                Ok(rows) => {
                    if let Some(drag) = &mut browser.drag {
                        drag.rows = Some(rows);
                        drag.reset_timer();
                    } else {
                        browser.show_moves(rows, target);
                    }
                }
                Err(message) => {
                    browser.drag = None;
                    browser.feedback = Some(message);
                }
            },
            Action::Issue(request) => match (start.issue)(*request).await {
                Ok(IssueReply::Destinations(source, targets)) => {
                    let menu = browser.issue_menu.take().unwrap();
                    browser.transfer =
                        Some(sprint_transfer::Dialog::new(menu.request, source, targets));
                }
                Ok(IssueReply::Form(form)) => browser.issue_menu.as_mut().unwrap().start(form),
                Ok(IssueReply::Message(message)) => {
                    browser.issue_menu = None;
                    browser.feedback = Some(message);
                }
                Ok(IssueReply::Transitions(source, rows)) => {
                    browser.issue_menu = None;
                    browser.show_statuses(source, rows);
                }
                Ok(IssueReply::Conflicts(fields)) => {
                    browser.conflicts = Some(conflicts::Dialog::new(fields))
                }
                Ok(IssueReply::Fields(page)) => {
                    browser.issue_menu = None;
                    browser.create = Some(create::Dialog::new(page));
                }
                Ok(IssueReply::Saved) => {
                    browser.transfer = None;
                    browser.issue_menu = None;
                    saved = true;
                    browser.feedback = Some(" Issue saved.");
                }
                Ok(IssueReply::Blocked(message)) | Err(message) if browser.transfer.is_some() => {
                    browser.transfer.as_mut().unwrap().error = Some(message);
                }
                Ok(IssueReply::Blocked(message)) => {
                    browser.issue_menu.as_mut().unwrap().fail(message, true)
                }
                Err(message) => browser.issue_menu.as_mut().unwrap().fail(message, false),
            },
            Action::Create(request) => match (start.create)(*request).await {
                CreateReply::Page(page) => browser.create = Some(create::Dialog::new(page)),
                CreateReply::Conflicts(fields) => {
                    browser.conflicts = Some(conflicts::Dialog::new(fields))
                }
                CreateReply::Updated => {
                    browser.create = None;
                    saved = true;
                    browser.feedback = Some(" Issue saved.");
                }
                CreateReply::Created(key) => {
                    browser.create = None;
                    browser.created = Some(key);
                    saved = true;
                }
                CreateReply::Error(message, blocked) => {
                    if let Some(form) = &mut browser.create {
                        form.fail(message, blocked);
                    } else {
                        browser.feedback = Some(" Cannot open create form.");
                    }
                }
            },
            Action::Rank(change) => {
                let request = browser.board.as_ref().unwrap().request;
                let result = match open(Target::Board(request), false).await {
                    Ok(view) if browser.rank_unchanged(&view) => (start.rank)(change).await,
                    Ok(_) => Err("Order changed. Refresh and review again."),
                    Err(_) => Err("Cannot verify board order. Refresh before retrying."),
                };
                match result {
                    Ok(()) => {
                        browser.rank = None;
                        browser.feedback = Some(" Rank submitted.");
                        saved = true;
                    }
                    Err(message) => browser.rank.as_mut().unwrap().error = Some(message),
                }
            }
            Action::MoveCard(change) => match (start.move_card)(*change).await {
                Ok(()) => {
                    browser.moves = None;
                    saved = true;
                    browser.feedback = Some(" Transition submitted.");
                }
                Err(message) => {
                    if let Some(dialog) = &mut browser.moves {
                        dialog.block(message);
                    }
                }
            },
            Action::PreviewSprint(board, id) => match (start.preview)(board, id).await {
                Ok(totals) => {
                    if let Some(dialog) = browser.dialog.as_mut() {
                        dialog.totals = Some(totals);
                    }
                }
                Err(error) => browser.save_error(error),
            },
            Action::SaveSprint(change) => {
                let Some(board) = browser.board.as_ref() else {
                    continue;
                };
                let mut request = board.request;
                match change.action {
                    SprintAction::Create => request.expanded[1] = true,
                    SprintAction::Start => request.expanded[0] = true,
                    _ => {}
                }
                match (start.save)(*change).await {
                    Ok(()) => {
                        browser.dialog = None;
                        browser.feedback = Some(" Sprint saved.");
                        match open(Target::Board(request), false).await {
                            Ok(view) => browser.set_view(view),
                            Err(_) => {
                                browser.feedback = Some(
                                    " Sprint saved. Refresh failed. Press r to retry the read.",
                                )
                            }
                        }
                        last = Instant::now();
                    }
                    Err(error) => browser.save_error(error),
                }
            }
            Action::Quit => {
                browser.drafts.save(false);
                if browser.drafts.failed && browser.drafts.active() {
                    return Err("Could not save local changes.".into());
                }
                return Ok(());
            }
            Action::Load(request) => {
                browser.sidebar.loading = true;
                navigation = Some((request.clone(), Box::pin(load(request))));
            }
            Action::ExpandGroup(group, request) => {
                match open(Target::Board(request), false).await {
                    Ok(view) => browser.replace_group(group, true, view.rows),
                    Err(_) => browser.search_failed = true,
                }
            }
            Action::ReloadBoard(request) => {
                match open(Target::Board(request), false).await {
                    Ok(view) => browser.set_view(view),
                    Err(_) => browser.search_failed = true,
                }
                last = Instant::now();
            }
            Action::Open(target) => match open(target, true).await {
                Ok(view) => {
                    browser.sidebar.focused = false;
                    browser.offer_reset = false;
                    browser.filter.clear();
                    browser.set_view(view);
                    last = Instant::now();
                }
                Err(_) => browser.sidebar.failed(),
            },
            Action::Reset => {
                if let Some(forget) = reset.take() {
                    forget()?;
                }
            }
            Action::Filter(request) => {
                let loading = matches!(request, FilterRequest::Open(_));
                let result = (start.filter)(request).await;
                browser.filter_result(loading, result);
            }
            Action::Validate => {
                browser.notice = Some(
                    validate(browser.draft.clone())
                        .await
                        .unwrap_or(Validation::Failed),
                );
            }
            Action::Search(query) => {
                match search(
                    query.clone(),
                    browser.builder.as_ref().is_some_and(|b| b.changed),
                )
                .await
                {
                    Ok(rows) => {
                        browser.builder = None;
                        browser.mode = Mode::Browse;
                        browser.search_failed = false;
                        if query != browser.query {
                            browser.offer_reset = false;
                            browser.project = None;
                        }
                        browser.board = None;
                        browser.refresh(query, rows);
                    }
                    Err(_) => browser.search_failed = true,
                }
                last = Instant::now();
            }
        }
        browser.track(saved);
        if saved {
            let refreshed = if let Some(board) = &browser.board {
                open(Target::Board(board.request), false)
                    .await
                    .map(|view| browser.set_view(view))
            } else {
                let query = browser.query.clone();
                search(query.clone(), false)
                    .await
                    .map(|rows| browser.refresh(query, rows))
            };
            if refreshed.is_err() {
                browser.feedback = Some(" Saved. Refresh failed. Press r.");
            }
            last = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn refresh_tracks_key_and_does_not_discard_the_local_filter() {
        let a = json!({"key":"OPS-1","summary":"One"});
        let b = json!({"key":"OPS-2","summary":"Two"});
        let mut state = Browser::new("x".into(), vec![a.clone(), b.clone()]);
        state.key(key(KeyCode::Down));
        state.refresh("x".into(), vec![b.clone(), a.clone()]);
        assert_eq!(state.selection.selected(), Some(0));
        state.key(key(KeyCode::Char('/')));
        state.key(key(KeyCode::Char('t')));
        state.key(key(KeyCode::Enter));
        state.refresh("x".into(), vec![a, b]);
        assert_eq!(state.visible, vec![1]);
        assert_eq!(state.selected().unwrap()["key"], "OPS-2");
    }

    #[test]
    fn edit_unicode_without_running_a_search_before_enter() {
        let mut state = Browser::new("x = '🌳'".into(), vec![]);
        state.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        for code in [KeyCode::Left, KeyCode::Backspace, KeyCode::Char('Я')] {
            assert!(matches!(state.key(key(code)), Action::Stay));
        }
        assert!(matches!(state.key(key(KeyCode::Enter)),Action::Search(q) if q=="x = 'Я'"));
        assert_eq!(state.query, "x = '🌳'");
    }
}

#[cfg(test)]
mod completion_tests {
    use super::*;

    fn editor(text: &str, cursor: usize) -> Browser {
        let mut b = Browser::new(text.into(), vec![]);
        b.key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL));
        b.cursor = cursor;
        b.hints.receive(
            Lookup::Catalog,
            Some(Response::Catalog(Catalog {
                fields: vec![
                    ("status".into(), vec!["=".into(), "in".into()]),
                    ("state".into(), vec![]),
                ],
                functions: vec!["currentUser()".into()],
            })),
        );
        b
    }

    #[test]
    fn tab_and_enter_insert_only_the_active_token() {
        for key in [KeyCode::Tab, KeyCode::Enter] {
            let s = "summary ~ '🌳'  aNd  sta = Open";
            let mut b = editor(s, s.find("sta").unwrap() + 3);
            b.key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::CONTROL));
            assert!(b.hints.open());
            b.key(KeyCode::Up.into());
            assert!(matches!(b.key(key.into()), Action::Stay));
            assert_eq!(b.draft, s.replace("sta", "state"));
            assert_eq!(b.cursor, b.draft.find(" = Open").unwrap());
            assert!(!b.hints.open());
            assert!(matches!(b.key(KeyCode::Enter.into()), Action::Search(_)));
        }
    }

    #[test]
    fn escape_dismisses_before_cancel_and_validation_stays_separate() {
        let mut b = editor("status", 6);
        b.key(KeyCode::Char(' ').into());
        assert!(b.hints.open());
        b.key(KeyCode::Esc.into());
        assert!(!b.hints.open() && b.mode == Mode::Query);
        b.key(KeyCode::Null.into());
        assert!(b.hints.open());
        assert!(matches!(
            b.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
            Action::Validate
        ));
        assert_eq!(b.draft, "status ");
        assert!(!b.hints.open());
        b.key(KeyCode::Esc.into());
        assert!(b.mode == Mode::Browse);
    }

    #[test]
    fn predicate_lookups_use_only_the_field_and_fragment() {
        let s = "project = SECRET AND status CHANGED BY ";
        let mut b = editor(s, s.len());
        b.key(KeyCode::Char('a').into());
        let (lookup, delay) = b.hints.request().unwrap();
        assert!(delay <= Duration::from_millis(300) && !delay.is_zero());
        assert_eq!(
            lookup,
            Lookup::Values(Values {
                field: "status".into(),
                predicate: Some("BY".into()),
                prefix: "a".into()
            })
        );
        b.hints
            .receive(lookup, Some(Response::Values(vec!["Alice Smith".into()])));
        assert!(b.hints.request().is_none());
        b.key(KeyCode::Tab.into());
        assert_eq!(b.draft, format!("{s}\"Alice Smith\""));
    }
}
