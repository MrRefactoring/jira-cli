use super::{Action, BoardTab, Browser, KeyCode, SPRINT_GROUPS};
use serde_json::{Value, json};

pub(super) fn header(row: &Value) -> Option<usize> {
    let index = usize::try_from(row["sprint_group"].as_u64()?).ok()?;
    (index < SPRINT_GROUPS.len()).then_some(index)
}

pub(super) fn group_rows(rows: Vec<Value>) -> Vec<Value> {
    let mut groups = SPRINT_GROUPS.map(|_| Vec::new());
    for row in rows {
        if let Some(state) = row["status"].as_str()
            && let Some(index) = SPRINT_GROUPS
                .iter()
                .position(|name| name.eq_ignore_ascii_case(state))
        {
            groups[index].push(row);
        }
    }
    let mut result = Vec::new();
    for (i, items) in groups.into_iter().enumerate() {
        result.push(json!({"key":SPRINT_GROUPS[i],"sprint_group":i}));
        result.extend(items);
    }
    result
}

impl Browser {
    pub(super) fn replace_group(&mut self, group: usize, expanded: bool, rows: Vec<Value>) {
        let Some(board) = self.board.as_mut() else {
            return;
        };
        let Some(start) = self.rows.iter().position(|row| header(row) == Some(group)) else {
            return;
        };
        let end = self
            .rows
            .iter()
            .enumerate()
            .skip(start + 1)
            .find(|(_, row)| header(row).is_some())
            .map_or(self.rows.len(), |(i, _)| i);
        self.rows.splice(start + 1..end, rows);
        board.request.expanded[group] = expanded;
        self.filter_rows();
        self.selection
            .select(self.visible.iter().position(|&i| i == start));
    }

    pub(super) fn sprint_key(&mut self, code: KeyCode) -> Option<Action> {
        use KeyCode::*;
        let board = self.board.as_ref()?;
        let mut request = board.request;
        if request.sprint_issues.is_some()
            && code == Esc
            && !self.detail
            && !self.help
            && self.filter.is_empty()
        {
            request.tab = Some(BoardTab::Sprints);
            request.sprint_issues = None;
            return Some(Action::ReloadBoard(request));
        }
        if board.tab != BoardTab::Sprints {
            return None;
        }
        let row = self.selected()?;
        if let Some(group) = header(row) {
            let expand = match code {
                Enter => !request.expanded[group],
                Left | Char('h') => false,
                Right | Char('l') => true,
                _ => return None,
            };
            if expand == request.expanded[group] {
                return Some(Action::Stay);
            }
            if !expand {
                self.replace_group(group, false, Vec::new());
                return Some(Action::Stay);
            }
            request.expanded = [false; 3];
            request.expanded[group] = true;
            return Some(Action::ExpandGroup(group, request));
        }
        match code {
            Enter | Right | Char('l') => {
                request.tab = Some(BoardTab::List);
                request.sprint_issues = Some(row["id"].as_i64()?);
                Some(Action::ReloadBoard(request))
            }
            Left | Char('h') => {
                let pos = self.selection.selected()?;
                self.selection
                    .select((0..pos).rfind(|&i| header(&self.rows[self.visible[i]]).is_some()));
                Some(Action::Stay)
            }
            _ => None,
        }
    }
}
