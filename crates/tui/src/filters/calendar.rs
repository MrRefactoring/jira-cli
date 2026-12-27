use jiff::{
    SignedDuration, ToSpan, Zoned,
    civil::{Date, Time},
};
use ratatui::{
    crossterm::event::KeyCode,
    prelude::*,
    widgets::{Block, Clear, List, ListState, Paragraph},
};

const PERIODS: &[(&str, &str, &str)] = &[
    ("Today", "startOfDay()", "endOfDay()"),
    ("Yesterday", r#"startOfDay("-1d")"#, r#"endOfDay("-1d")"#),
    ("Last 7 days", r#""-7d""#, "now()"),
    ("This week", "startOfWeek()", "endOfWeek()"),
    ("This month", "startOfMonth()", "endOfMonth()"),
];

const BOUNDS: &[(&str, &str)] = &[
    ("Now", "now()"),
    ("Start of today", "startOfDay()"),
    ("End of today", "endOfDay()"),
    ("Start of yesterday", r#"startOfDay("-1d")"#),
    ("End of yesterday", r#"endOfDay("-1d")"#),
    ("7 days ago", r#""-7d""#),
    ("Start of week", "startOfWeek()"),
    ("End of week", "endOfWeek()"),
    ("Start of month", "startOfMonth()"),
    ("End of month", "endOfMonth()"),
    ("Start of year", "startOfYear()"),
    ("End of year", "endOfYear()"),
];

pub(crate) enum Choice {
    Value(String),
    Period(&'static str, &'static str),
}

#[derive(PartialEq)]
enum Focus {
    Day,
    Clock,
    Presets,
}

pub(crate) struct Calendar {
    form: Option<bool>,
    day: Date,
    clock: Option<Time>,
    focus: Focus,
    index: usize,
    periods: bool,
}

impl Calendar {
    pub fn new(raw: &str, periods: bool) -> Self {
        let raw = raw.trim().trim_matches(['"', '\'']);
        let (date, time) = raw.split_once(' ').unwrap_or((raw, ""));
        let day = date
            .replace('/', "-")
            .parse::<Date>()
            .ok()
            .filter(|d| d.year() > 0)
            .unwrap_or_else(|| Zoned::now().date());
        let index = BOUNDS.iter().position(|(_, v)| v.trim_matches('"') == raw);
        Self {
            form: None,
            day,
            clock: time.parse().ok(),
            focus: if index.is_some() {
                Focus::Presets
            } else {
                Focus::Day
            },
            index: index.map_or(0, |i| i + if periods { PERIODS.len() } else { 0 }),
            periods,
        }
    }

    pub fn form(raw: &str, datetime: bool) -> Self {
        let mut picker = Self::new(raw, false);
        picker.form = Some(datetime);
        picker.focus = Focus::Day;
        if datetime {
            if let Ok(timestamp) = raw.trim().parse::<jiff::Timestamp>() {
                let local = timestamp.to_zoned(jiff::tz::TimeZone::system());
                picker.day = local.date();
                picker.clock = Some(local.time());
            }
            picker.clock.get_or_insert(Time::MIN);
        } else {
            picker.clock = None
        }
        picker
    }

    fn form_value(&self) -> Option<String> {
        if self.form == Some(false) {
            return Some(self.day.to_string());
        }
        let local = self.day.to_datetime(self.clock?);
        let zoned = jiff::tz::TimeZone::system()
            .to_ambiguous_zoned(local)
            .unambiguous()
            .ok()?;
        Some(zoned.strftime("%Y-%m-%dT%H:%M:%S.%3f%z").to_string())
    }

    fn presets(&self) -> impl Iterator<Item = (&'static str, Choice)> {
        PERIODS
            .iter()
            .take(if self.periods { PERIODS.len() } else { 0 })
            .map(|&(name, lo, hi)| (name, Choice::Period(lo, hi)))
            .chain(
                BOUNDS
                    .iter()
                    .map(|&(name, value)| (name, Choice::Value(value.into()))),
            )
    }

    fn absolute(&self) -> String {
        match self.clock {
            Some(t) => format!("\"{} {:02}:{:02}\"", self.day, t.hour(), t.minute()),
            None => format!("\"{}\"", self.day),
        }
    }

    fn choice(&self) -> Choice {
        if self.focus == Focus::Presets {
            self.presets().nth(self.index).unwrap().1
        } else {
            Choice::Value(self.absolute())
        }
    }

    pub fn key(&mut self, code: KeyCode) -> Option<Choice> {
        use Focus::*;
        use KeyCode::*;
        if let Some(datetime) = self.form {
            match code {
                Enter => return self.form_value().map(Choice::Value),
                Char('p' | ' ') => return None,
                Tab | BackTab | Char('t') if !datetime => return None,
                Tab | BackTab => {
                    self.focus = if self.focus == Day { Clock } else { Day };
                    return None;
                }
                _ => {}
            }
        }
        match code {
            Enter => return Some(self.choice()),
            Tab | BackTab => {
                self.focus = match (&self.focus, code) {
                    (Day, Tab) | (Presets, BackTab) => Clock,
                    (Clock, Tab) | (Day, BackTab) => Presets,
                    _ => Day,
                }
            }
            Char('p') => self.focus = Presets,
            Char('t') => self.focus = Clock,
            Char('d') => self.focus = Day,
            Char(' ') if self.focus == Clock => {
                self.clock = if self.clock.is_some() {
                    None
                } else {
                    Some(Time::MIN)
                }
            }
            Home if self.focus == Presets => self.index = 0,
            End if self.focus == Presets => {
                let count = self.presets().count();
                self.index = count - 1;
            }
            Up | Down if self.focus == Presets => {
                let len = self.presets().count();
                self.index = (self.index + if code == Up { len - 1 } else { 1 }) % len;
            }
            Up | Down | Left | Right if self.focus == Clock => {
                let minutes = match code {
                    Up => 1,
                    Down => -1,
                    Left => -60,
                    _ => 60,
                };
                self.clock = Some(
                    self.clock
                        .unwrap_or(Time::MIN)
                        .wrapping_add(SignedDuration::from_mins(minutes)),
                );
            }
            _ if self.focus == Day => {
                let span = match code {
                    Left => (-1).days(),
                    Right => 1.day(),
                    Up => (-7).days(),
                    Down => 7.days(),
                    PageUp => (-1).months(),
                    PageDown => 1.month(),
                    _ => return None,
                };
                if let Ok(date) = self.day.checked_add(span)
                    && date.year() > 0
                {
                    self.day = date
                }
            }
            _ => {}
        }
        None
    }

    pub fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let w = area.width.min(62);
        let h = area.height.min(16);
        let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
        let block = Block::bordered().title(match self.form {
            Some(true) => " Date & time · Computer time zone ",
            Some(false) => " Date ",
            None => " Date & time · Jira time zone ",
        });
        let [main, preview, help] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(block.inner(rect));
        frame.render_widget(Clear, rect);
        frame.render_widget(block, rect);
        let [left, right] =
            Layout::horizontal([Constraint::Length(29), Constraint::Fill(1)]).areas(main);
        let day_active = self.focus == Focus::Day;
        let mut lines = vec![
            Line::from(format!(" {:04}-{:02}", self.day.year(), self.day.month())).bold(),
            Line::from(" Mo Tu We Th Fr Sa Su").dim(),
        ];
        let offset = self.day.first_of_month().weekday().to_monday_zero_offset();
        for week in 0..6 {
            let mut line = Line::default();
            for col in 0..7 {
                let d = week * 7 + col + 1 - offset;
                let cell = if (1..=self.day.days_in_month()).contains(&d) {
                    format!(" {d:2}")
                } else {
                    "   ".into()
                };
                line.push_span(if d == self.day.day() {
                    if day_active {
                        cell.black().on_cyan()
                    } else {
                        cell.cyan().bold()
                    }
                } else {
                    Span::raw(cell)
                });
            }
            lines.push(line);
        }
        let time = self.clock.map_or_else(
            || " Time off".to_owned(),
            |t| format!(" Time {:02}:{:02}", t.hour(), t.minute()),
        );
        if self.form != Some(false) {
            lines.push(if self.focus == Focus::Clock {
                Line::from(time).reversed()
            } else {
                Line::from(time)
            });
        }
        if let Some(datetime) = self.form {
            frame.render_widget(Paragraph::new(lines), main);
            let value = self
                .form_value()
                .unwrap_or_else(|| "Ambiguous or skipped local time. Choose another time.".into());
            frame.render_widget(Paragraph::new(value).cyan(), preview);
            let keys = if self.focus == Focus::Clock {
                "←/→ Hour · ↑/↓ Minute"
            } else {
                "Arrows Day · PgUp/PgDn Month"
            };
            let switch = if datetime { "Tab Date/time · " } else { "" };
            frame.render_widget(
                Paragraph::new(format!("{keys}\n{switch}Enter Apply · Esc Cancel")),
                help,
            );
            return;
        }
        let list = List::new(self.presets().map(|(name, _)| name))
            .highlight_style(Style::new().black().on_cyan())
            .highlight_symbol("› ");
        let narrow = main.width < 51;
        if !narrow || self.focus != Focus::Presets {
            frame.render_widget(Paragraph::new(lines), if narrow { main } else { left });
        }
        if !narrow || self.focus == Focus::Presets {
            frame.render_stateful_widget(
                list,
                if narrow { main } else { right },
                &mut ListState::default()
                    .with_selected((self.focus == Focus::Presets).then_some(self.index)),
            );
        }
        let text = match self.choice() {
            Choice::Value(v) => v,
            Choice::Period(lo, hi) => format!("{lo} … {hi}"),
        };
        frame.render_widget(Paragraph::new(text).cyan(), preview);
        let details = match self.focus {
            Focus::Day => "Arrows Day · PgUp/PgDn Month",
            Focus::Clock => "Space On/off · ←/→ Hour · ↑/↓ Minute",
            Focus::Presets => "↑/↓ Choose preset · Home/End",
        };
        frame.render_widget(
            Paragraph::new(format!(
                "{details} · Enter Apply · Esc Cancel\nd Date   t Time   p Presets   Tab Next"
            )),
            help,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use KeyCode::*;

    #[test]
    fn form_dates_have_no_jql_quotes_or_relative_presets() {
        let mut date = Calendar::form("2024-02-28", false);
        for key in [Char('p'), Char('t'), Right] {
            date.key(key);
        }
        assert_eq!(date.form_value().as_deref(), Some("2024-02-29"));
        let iso = "2026-03-05T05:30:00.000+0300";
        let time = Calendar::form(iso, true).form_value().unwrap();
        assert_eq!(
            time.parse::<jiff::Timestamp>().unwrap(),
            iso.parse::<jiff::Timestamp>().unwrap()
        );
    }

    #[test]
    fn moves_across_months_and_preserves_or_clears_time() {
        let mut calendar = Calendar::new(r#""2024/01/31 23:59""#, false);
        calendar.key(PageDown);
        assert_eq!(calendar.absolute(), r#""2024-02-29 23:59""#);
        calendar.key(Right);
        calendar.key(Char('t'));
        calendar.key(Up);
        assert_eq!(calendar.absolute(), r#""2024-03-01 00:00""#);
        calendar.key(Char(' '));
        calendar.key(Char('d'));
        calendar.key(Up);
        assert_eq!(calendar.absolute(), r#""2024-02-23""#);
    }

    #[test]
    fn reopens_relative_bound_without_resolving_it() {
        for periods in [true, false] {
            for (_, raw) in BOUNDS {
                let mut calendar = Calendar::new(raw, periods);
                let Some(Choice::Value(v)) = calendar.key(Enter) else {
                    panic!()
                };
                assert_eq!(&v, raw);
            }
        }
    }
}
