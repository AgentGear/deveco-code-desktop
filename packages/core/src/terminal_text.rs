use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::terminal::TerminalSnapshot;

pub const MAX_TERMINAL_HISTORY: usize = 300;
pub const MAX_TERMINAL_HISTORY_COMMAND_CHARS: usize = 4_096;
const MAX_TERMINAL_HISTORY_CHARS: usize = 128 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalPoint {
    pub line: usize,
    pub column: usize,
}

impl TerminalPoint {
    pub const fn new(line: usize, column: usize) -> Self {
        Self { line, column }
    }

    pub fn clamped(self, snapshot: &TerminalSnapshot) -> Self {
        if snapshot.lines.is_empty() {
            return Self::default();
        }
        let line = self.line.min(snapshot.lines.len() - 1);
        let column = self.column.min(snapshot.lines[line].text.chars().count());
        Self { line, column }
    }
}

impl Ord for TerminalPoint {
    fn cmp(&self, other: &Self) -> Ordering {
        self.line
            .cmp(&other.line)
            .then_with(|| self.column.cmp(&other.column))
    }
}

impl PartialOrd for TerminalPoint {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSelection {
    pub anchor: TerminalPoint,
    pub focus: TerminalPoint,
}

impl TerminalSelection {
    pub const fn new(anchor: TerminalPoint, focus: TerminalPoint) -> Self {
        Self { anchor, focus }
    }

    pub fn is_empty(&self, snapshot: &TerminalSnapshot) -> bool {
        self.normalized(snapshot).is_none()
    }

    pub fn normalized(
        &self,
        snapshot: &TerminalSnapshot,
    ) -> Option<(TerminalPoint, TerminalPoint)> {
        if snapshot.lines.is_empty() {
            return None;
        }
        let anchor = self.anchor.clamped(snapshot);
        let focus = self.focus.clamped(snapshot);
        let (start, end) = if anchor <= focus {
            (anchor, focus)
        } else {
            (focus, anchor)
        };
        (start != end).then_some((start, end))
    }

    pub fn selected_text(&self, snapshot: &TerminalSnapshot) -> String {
        let Some((start, end)) = self.normalized(snapshot) else {
            return String::new();
        };
        let mut selected = String::new();
        for (line_index, line) in snapshot
            .lines
            .iter()
            .enumerate()
            .take(end.line + 1)
            .skip(start.line)
        {
            let characters = line.text.chars().collect::<Vec<_>>();
            let from = if line_index == start.line {
                start.column
            } else {
                0
            };
            let to = if line_index == end.line {
                end.column
            } else {
                characters.len()
            };
            selected.extend(characters[from.min(to)..to].iter().copied());
            if line_index < end.line {
                selected.push('\n');
            }
        }
        selected
    }

    pub fn line_columns(&self, snapshot: &TerminalSnapshot, line: usize) -> Option<(usize, usize)> {
        let (start, end) = self.normalized(snapshot)?;
        if line < start.line || line > end.line {
            return None;
        }
        let length = snapshot.lines.get(line)?.text.chars().count();
        let from = if line == start.line { start.column } else { 0 };
        let to = if line == end.line { end.column } else { length };
        (from < to).then_some((from, to))
    }

    pub fn select_all(snapshot: &TerminalSnapshot) -> Option<Self> {
        let last = snapshot
            .lines
            .iter()
            .rposition(|line| !line.text.trim().is_empty())?;
        let end_column = snapshot.lines[last].text.chars().count();
        let selection = Self::new(
            TerminalPoint::new(0, 0),
            TerminalPoint::new(last, end_column),
        );
        selection.normalized(snapshot).map(|_| selection)
    }

    pub fn line_at(snapshot: &TerminalSnapshot, line: usize) -> Option<Self> {
        let end = snapshot.lines.get(line)?.text.chars().count();
        (end > 0).then(|| Self::new(TerminalPoint::new(line, 0), TerminalPoint::new(line, end)))
    }

    pub fn word_at(snapshot: &TerminalSnapshot, point: TerminalPoint) -> Option<Self> {
        let point = point.clamped(snapshot);
        let characters = snapshot
            .lines
            .get(point.line)?
            .text
            .chars()
            .collect::<Vec<_>>();
        if characters.is_empty() {
            return None;
        }
        let index = point.column.min(characters.len() - 1);
        if !is_terminal_word_char(characters[index]) {
            return Some(Self::new(
                TerminalPoint::new(point.line, index),
                TerminalPoint::new(point.line, index + 1),
            ));
        }
        let mut start = index;
        while start > 0 && is_terminal_word_char(characters[start - 1]) {
            start -= 1;
        }
        let mut end = index + 1;
        while end < characters.len() && is_terminal_word_char(characters[end]) {
            end += 1;
        }
        Some(Self::new(
            TerminalPoint::new(point.line, start),
            TerminalPoint::new(point.line, end),
        ))
    }
}

fn is_terminal_word_char(character: char) -> bool {
    character.is_alphanumeric()
        || matches!(
            character,
            '_' | '-' | '.' | '/' | '\\' | ':' | '@' | '~' | '$'
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalTextMatch {
    pub line: usize,
    pub start_column: usize,
    pub end_column: usize,
}

impl TerminalTextMatch {
    pub fn byte_range(&self, text: &str) -> Option<(usize, usize)> {
        let start = byte_offset_for_column(text, self.start_column);
        let end = byte_offset_for_column(text, self.end_column);
        (start < end).then_some((start, end))
    }
}

pub fn find_terminal_matches(
    snapshot: &TerminalSnapshot,
    query: &str,
    case_sensitive: bool,
) -> Vec<TerminalTextMatch> {
    let query = query.chars().collect::<Vec<_>>();
    if query.is_empty() {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for (line_index, line) in snapshot.lines.iter().enumerate() {
        let haystack = line.text.chars().collect::<Vec<_>>();
        if query.len() > haystack.len() {
            continue;
        }
        let mut column = 0;
        while column + query.len() <= haystack.len() {
            let matched = haystack[column..column + query.len()]
                .iter()
                .zip(&query)
                .all(|(left, right)| {
                    if case_sensitive {
                        left == right
                    } else {
                        left.to_lowercase().eq(right.to_lowercase())
                    }
                });
            if matched {
                matches.push(TerminalTextMatch {
                    line: line_index,
                    start_column: column,
                    end_column: column + query.len(),
                });
                column += query.len();
            } else {
                column += 1;
            }
        }
    }
    matches
}

pub fn byte_offset_for_column(text: &str, column: usize) -> usize {
    text.char_indices()
        .nth(column)
        .map_or(text.len(), |(offset, _)| offset)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalHistory {
    pub commands: Vec<String>,
}

impl TerminalHistory {
    pub fn normalized(mut self) -> Self {
        let mut normalized = Vec::new();
        for command in self.commands.drain(..) {
            let Some(command) = normalize_terminal_command(&command) else {
                continue;
            };
            if let Some(index) = normalized.iter().position(|entry| entry == &command) {
                normalized.remove(index);
            }
            normalized.push(command);
        }
        trim_terminal_history(&mut normalized);
        self.commands = normalized;
        self
    }

    pub fn record(&mut self, command: &str) -> bool {
        let Some(command) = normalize_terminal_command(command) else {
            return false;
        };
        self.commands.retain(|entry| entry != &command);
        self.commands.push(command);
        trim_terminal_history(&mut self.commands);
        true
    }

    pub fn filtered(&self, query: &str, limit: usize) -> Vec<String> {
        let query = query.trim().to_lowercase();
        self.commands
            .iter()
            .rev()
            .filter(|command| query.is_empty() || command.to_lowercase().contains(&query))
            .take(limit)
            .cloned()
            .collect()
    }
}

fn trim_terminal_history(commands: &mut Vec<String>) {
    let mut total = commands
        .iter()
        .map(|command| command.chars().count())
        .sum::<usize>();
    let mut remove = 0;
    while commands.len().saturating_sub(remove) > MAX_TERMINAL_HISTORY
        || (total > MAX_TERMINAL_HISTORY_CHARS && remove + 1 < commands.len())
    {
        total = total.saturating_sub(commands[remove].chars().count());
        remove += 1;
    }
    if remove > 0 {
        commands.drain(..remove);
    }
}

fn normalize_terminal_command(command: &str) -> Option<String> {
    if command
        .chars()
        .any(|character| character == '\n' || character == '\r' || character == '\0')
    {
        return None;
    }
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    Some(
        command
            .chars()
            .take(MAX_TERMINAL_HISTORY_COMMAND_CHARS)
            .collect(),
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalCommandDraft {
    characters: Vec<char>,
    cursor: usize,
    tracking: bool,
}

impl Default for TerminalCommandDraft {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalCommandDraft {
    pub const fn new() -> Self {
        Self {
            characters: Vec::new(),
            cursor: 0,
            tracking: true,
        }
    }

    pub fn is_tracking(&self) -> bool {
        self.tracking
    }

    pub fn has_input(&self) -> bool {
        self.tracking && !self.characters.is_empty()
    }

    pub fn insert_text(&mut self, text: &str) {
        if !self.tracking {
            return;
        }
        for character in text.chars() {
            if character.is_control() || character == '\t' {
                self.invalidate();
                return;
            }
            self.characters.insert(self.cursor, character);
            self.cursor += 1;
        }
    }

    pub fn backspace(&mut self) {
        if self.tracking && self.cursor > 0 {
            self.cursor -= 1;
            self.characters.remove(self.cursor);
        }
    }

    pub fn delete(&mut self) {
        if self.tracking && self.cursor < self.characters.len() {
            self.characters.remove(self.cursor);
        }
    }

    pub fn move_left(&mut self) {
        if self.tracking {
            self.cursor = self.cursor.saturating_sub(1);
        }
    }

    pub fn move_right(&mut self) {
        if self.tracking {
            self.cursor = (self.cursor + 1).min(self.characters.len());
        }
    }

    pub fn move_home(&mut self) {
        if self.tracking {
            self.cursor = 0;
        }
    }

    pub fn move_end(&mut self) {
        if self.tracking {
            self.cursor = self.characters.len();
        }
    }

    pub fn submit(&mut self) -> Option<String> {
        let command = self
            .tracking
            .then(|| self.characters.iter().collect::<String>());
        self.reset();
        command.and_then(|command| normalize_terminal_command(&command))
    }

    pub fn reset(&mut self) {
        self.characters.clear();
        self.cursor = 0;
        self.tracking = true;
    }

    pub fn invalidate(&mut self) {
        self.characters.clear();
        self.cursor = 0;
        self.tracking = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::TerminalLine;

    fn snapshot(lines: &[&str]) -> TerminalSnapshot {
        TerminalSnapshot {
            lines: lines
                .iter()
                .map(|line| TerminalLine {
                    text: (*line).to_owned(),
                    spans: Vec::new(),
                })
                .collect(),
            ..TerminalSnapshot::default()
        }
    }

    #[test]
    fn selection_orders_endpoints_and_preserves_unicode_columns() {
        let snapshot = snapshot(&["a你好", "second", "tail"]);
        let selection = TerminalSelection::new(TerminalPoint::new(2, 2), TerminalPoint::new(0, 1));
        assert_eq!(selection.selected_text(&snapshot), "你好\nsecond\nta");
        assert_eq!(selection.line_columns(&snapshot, 0), Some((1, 3)));
        assert_eq!(selection.line_columns(&snapshot, 1), Some((0, 6)));
        assert_eq!(selection.line_columns(&snapshot, 2), Some((0, 2)));
        assert_eq!(
            TerminalSelection::new(TerminalPoint::new(99, 99), TerminalPoint::new(99, 99))
                .selected_text(&snapshot),
            ""
        );
    }

    #[test]
    fn selection_supports_select_all_word_and_line() {
        let snapshot = snapshot(&["$ cargo test", "", "  done"]);
        let all = TerminalSelection::select_all(&snapshot).expect("selection");
        assert_eq!(all.selected_text(&snapshot), "$ cargo test\n\n  done");

        let word = TerminalSelection::word_at(&snapshot, TerminalPoint::new(0, 4)).unwrap();
        assert_eq!(word.selected_text(&snapshot), "cargo");

        let line = TerminalSelection::line_at(&snapshot, 0).unwrap();
        assert_eq!(line.selected_text(&snapshot), "$ cargo test");
        assert!(TerminalSelection::line_at(&snapshot, 1).is_none());
    }

    #[test]
    fn terminal_find_is_literal_non_overlapping_and_supports_ascii_case() {
        let output = snapshot(&["Build build BUILD", "BUILD again", "build"]);
        let matches = find_terminal_matches(&output, "build", false);
        assert_eq!(matches.len(), 5);
        assert_eq!(
            matches[0],
            TerminalTextMatch {
                line: 0,
                start_column: 0,
                end_column: 5
            }
        );
        assert_eq!(matches[1].start_column, 6);
        assert_eq!(find_terminal_matches(&output, "Build", true).len(), 1);
        assert!(find_terminal_matches(&output, "", false).is_empty());

        let unicode = snapshot(&["你好 hello 你好"]);
        let matches = find_terminal_matches(&unicode, "你好", true);
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[0].byte_range(&unicode.lines[0].text), Some((0, 6)));
    }

    #[test]
    fn history_deduplicates_keeps_newest_entries_and_filters() {
        let mut history = TerminalHistory::default();
        assert!(history.record("cargo test"));
        assert!(history.record("pwd"));
        assert!(history.record("cargo test"));
        assert!(!history.record("   "));
        assert_eq!(history.commands, vec!["pwd", "cargo test"]);
        assert_eq!(history.filtered("CARGO", 10), vec!["cargo test".to_owned()]);
        for index in 0..(MAX_TERMINAL_HISTORY + 20) {
            history.record(&format!("command-{index}"));
        }
        assert_eq!(history.commands.len(), MAX_TERMINAL_HISTORY);
        assert_eq!(history.commands.last().unwrap(), "command-319");
        assert_eq!(history.commands.first().unwrap(), "command-20");
    }

    #[test]
    fn command_draft_mirrors_basic_line_editing_and_commits_once() {
        let mut draft = TerminalCommandDraft::new();
        assert!(!draft.has_input());
        draft.insert_text("cargo tet");
        assert!(draft.has_input());
        draft.move_left();
        draft.insert_text("s");
        assert_eq!(draft.submit().as_deref(), Some("cargo test"));
        assert!(!draft.has_input());
        assert_eq!(draft.submit(), None);

        draft.insert_text("pwd");
        draft.move_home();
        draft.insert_text("cd / && ");
        assert_eq!(draft.submit().as_deref(), Some("cd / && pwd"));
    }

    #[test]
    fn command_tracking_stops_after_shell_editing_until_next_prompt() {
        let mut draft = TerminalCommandDraft::new();
        draft.insert_text("git ");
        draft.invalidate();
        draft.insert_text("status");
        assert!(!draft.is_tracking());
        assert_eq!(draft.submit(), None);
        draft.insert_text("echo ok");
        assert_eq!(draft.submit().as_deref(), Some("echo ok"));
    }
}
