use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

#[cfg(unix)]
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::sync::Mutex;
#[cfg(unix)]
use std::sync::mpsc;
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::process::{Child, Command, Stdio};

pub const DEFAULT_TERMINAL_COLUMNS: usize = 120;
pub const DEFAULT_TERMINAL_ROWS: usize = 16;
pub const MAX_TERMINAL_SCROLLBACK: usize = 2_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TerminalColor {
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl TerminalColor {
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Self::Rgb(red, green, blue) => [red, green, blue],
            Self::Indexed(index) if index < 16 => {
                const ANSI: [[u8; 3]; 16] = [
                    [0x1E, 0x20, 0x24],
                    [0xE0, 0x6C, 0x75],
                    [0x62, 0xC5, 0x8A],
                    [0xD7, 0xA9, 0x54],
                    [0x61, 0x9B, 0xF5],
                    [0xBF, 0x87, 0xE8],
                    [0x56, 0xB6, 0xC2],
                    [0xD3, 0xD7, 0xDE],
                    [0x66, 0x6C, 0x78],
                    [0xFF, 0x7B, 0x86],
                    [0x7D, 0xDF, 0xA7],
                    [0xE9, 0xC4, 0x6A],
                    [0x82, 0xB4, 0xFF],
                    [0xD2, 0xA8, 0xFF],
                    [0x78, 0xD7, 0xE5],
                    [0xFF, 0xFF, 0xFF],
                ];
                ANSI[index as usize]
            }
            Self::Indexed(index) if index < 232 => {
                let value = index - 16;
                let red = value / 36;
                let green = (value % 36) / 6;
                let blue = value % 6;
                let channel = |part: u8| if part == 0 { 0 } else { 55 + part * 40 };
                [channel(red), channel(green), channel(blue)]
            }
            Self::Indexed(index) => {
                let level = 8 + (index - 232) * 10;
                [level, level, level]
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TerminalStyle {
    pub foreground: Option<TerminalColor>,
    pub background: Option<TerminalColor>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalStyleSpan {
    pub start: usize,
    pub end: usize,
    pub style: TerminalStyle,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalLine {
    pub text: String,
    pub spans: Vec<TerminalStyleSpan>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalCursor {
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub lines: Vec<TerminalLine>,
    pub cursor: Option<TerminalCursor>,
    pub title: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    ch: char,
    style: TerminalStyle,
}

impl Cell {
    const BLANK: Self = Self {
        ch: ' ',
        style: TerminalStyle {
            foreground: None,
            background: None,
            bold: false,
            dim: false,
            italic: false,
            underline: false,
        },
    };
}

impl Default for Cell {
    fn default() -> Self {
        Self::BLANK
    }
}

#[derive(Clone, Debug)]
struct ScreenBuffer {
    cells: Vec<Vec<Cell>>,
    x: usize,
    y: usize,
    saved: (usize, usize),
    scroll_top: usize,
    scroll_bottom: usize,
    wrap_pending: bool,
}

impl ScreenBuffer {
    fn new(columns: usize, rows: usize) -> Self {
        Self {
            cells: vec![vec![Cell::BLANK; columns.max(1)]; rows.max(1)],
            x: 0,
            y: 0,
            saved: (0, 0),
            scroll_top: 0,
            scroll_bottom: rows.saturating_sub(1),
            wrap_pending: false,
        }
    }

    fn resize(&mut self, columns: usize, rows: usize) {
        let columns = columns.max(1);
        let rows = rows.max(1);
        self.cells.resize_with(rows, || vec![Cell::BLANK; columns]);
        for row in &mut self.cells {
            row.resize(columns, Cell::BLANK);
        }
        self.x = self.x.min(columns - 1);
        self.y = self.y.min(rows - 1);
        self.saved = (self.saved.0.min(columns - 1), self.saved.1.min(rows - 1));
        self.scroll_top = 0;
        self.scroll_bottom = rows - 1;
        self.wrap_pending = false;
    }

    fn clear_row(&mut self, row: usize, start: usize, end: usize) {
        if row >= self.cells.len() {
            return;
        }
        let end = end.min(self.cells[row].len());
        for cell in &mut self.cells[row][start.min(end)..end] {
            *cell = Cell::BLANK;
        }
    }

    fn scroll_up(&mut self, count: usize) -> Vec<Vec<Cell>> {
        let top = self.scroll_top.min(self.cells.len() - 1);
        let bottom = self.scroll_bottom.min(self.cells.len() - 1).max(top);
        let height = bottom - top + 1;
        let count = count.min(height);
        let removed = self.cells.drain(top..top + count).collect::<Vec<_>>();
        let blank = vec![Cell::BLANK; self.cells[0].len()];
        for offset in 0..count {
            self.cells
                .insert(bottom - count + 1 + offset, blank.clone());
        }
        removed
    }

    fn scroll_down(&mut self, count: usize) {
        let top = self.scroll_top.min(self.cells.len() - 1);
        let bottom = self.scroll_bottom.min(self.cells.len() - 1).max(top);
        let height = bottom - top + 1;
        let count = count.min(height);
        let blank = vec![Cell::BLANK; self.cells[0].len()];
        self.cells.drain(bottom - count + 1..=bottom);
        for offset in 0..count {
            self.cells.insert(top + offset, blank.clone());
        }
    }
}

#[derive(Debug)]
enum ParseState {
    Ground,
    Escape,
    Csi(String),
    Osc { data: String, escaped: bool },
    StringSequence { escaped: bool },
    SkipOne,
}

pub struct TerminalScreen {
    columns: usize,
    rows: usize,
    buffer: ScreenBuffer,
    alternate_main: Option<ScreenBuffer>,
    scrollback: VecDeque<Vec<Cell>>,
    pending_utf8: Vec<u8>,
    parser: ParseState,
    style: TerminalStyle,
    cursor_visible: bool,
    cursor_keys_application: bool,
    bracketed_paste: bool,
    auto_wrap: bool,
    title: Option<String>,
}

impl TerminalScreen {
    pub fn new(columns: usize, rows: usize) -> Self {
        let columns = columns.max(2);
        let rows = rows.max(2);
        Self {
            columns,
            rows,
            buffer: ScreenBuffer::new(columns, rows),
            alternate_main: None,
            scrollback: VecDeque::new(),
            pending_utf8: Vec::new(),
            parser: ParseState::Ground,
            style: TerminalStyle::default(),
            cursor_visible: true,
            cursor_keys_application: false,
            bracketed_paste: false,
            auto_wrap: true,
            title: None,
        }
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn cursor_keys_application(&self) -> bool {
        self.cursor_keys_application
    }

    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    pub fn resize(&mut self, columns: usize, rows: usize) {
        let columns = columns.max(2);
        let rows = rows.max(2);
        if columns == self.columns && rows == self.rows {
            return;
        }
        self.columns = columns;
        self.rows = rows;
        self.buffer.resize(columns, rows);
        if let Some(main) = self.alternate_main.as_mut() {
            main.resize(columns, rows);
        }
    }

    pub fn clear(&mut self) {
        self.scrollback.clear();
        let top = self.buffer.scroll_top;
        let bottom = self.buffer.scroll_bottom.min(self.rows - 1);
        for row in &mut self.buffer.cells[top..=bottom] {
            row.fill(Cell::BLANK);
        }
        self.buffer.x = 0;
        self.buffer.y = top;
        self.buffer.wrap_pending = false;
        self.pending_utf8.clear();
        self.parser = ParseState::Ground;
        self.style = TerminalStyle::default();
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.pending_utf8.extend_from_slice(bytes);
        let mut consumed = 0;
        while consumed < self.pending_utf8.len() {
            match std::str::from_utf8(&self.pending_utf8[consumed..]) {
                Ok(text) => {
                    let text = text.to_owned();
                    consumed = self.pending_utf8.len();
                    for ch in text.chars() {
                        self.process_char(ch);
                    }
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        let text =
                            std::str::from_utf8(&self.pending_utf8[consumed..consumed + valid])
                                .expect("validated UTF-8 prefix")
                                .to_owned();
                        consumed += valid;
                        for ch in text.chars() {
                            self.process_char(ch);
                        }
                    }
                    if let Some(invalid) = error.error_len() {
                        consumed += invalid;
                        self.process_char('\u{FFFD}');
                    } else {
                        break;
                    }
                }
            }
        }
        if consumed > 0 {
            self.pending_utf8.drain(..consumed);
        }
    }

    pub fn snapshot(&self, max_lines: usize) -> TerminalSnapshot {
        let max_lines = max_lines.max(1);
        let alternate = self.alternate_main.is_some();
        let mut rows = if alternate {
            let last = self
                .buffer
                .cells
                .iter()
                .rposition(|row| row.iter().any(|cell| *cell != Cell::BLANK))
                .map_or(0, |row| row + 1);
            let used = last.max(self.buffer.y + 1).min(self.rows);
            self.buffer.cells[..used].to_vec()
        } else {
            let last = self
                .buffer
                .cells
                .iter()
                .rposition(|row| row.iter().any(|cell| *cell != Cell::BLANK))
                .map_or(0, |row| row + 1);
            let used = last.max(self.buffer.y + 1).min(self.rows);
            let mut rows = self.scrollback.iter().cloned().collect::<Vec<_>>();
            rows.extend(self.buffer.cells[..used].iter().cloned());
            rows
        };
        let cursor_row_absolute = if alternate {
            self.buffer.y
        } else {
            self.scrollback.len() + self.buffer.y
        };
        let dropped = rows.len().saturating_sub(max_lines);
        if dropped > 0 {
            rows.drain(..dropped);
        }
        let cursor_line = cursor_row_absolute.saturating_sub(dropped);
        let mut lines = rows
            .iter()
            .map(|row| cells_to_line(row))
            .collect::<Vec<_>>();
        let mut cursor = None;
        if self.cursor_visible && cursor_line < lines.len() {
            let column = self.buffer.x.min(self.columns - 1);
            let line = &mut lines[cursor_line];
            let character_count = line.text.chars().count();
            let (byte_start, byte_end) = if column >= character_count {
                (line.text.len(), line.text.len())
            } else {
                let start = line
                    .text
                    .char_indices()
                    .nth(column)
                    .map_or(line.text.len(), |(index, _)| index);
                let end = line.text[start..]
                    .chars()
                    .next()
                    .map_or(start, |ch| start + ch.len_utf8());
                (start, end)
            };
            cursor = Some(TerminalCursor {
                line: cursor_line,
                column,
                byte_start,
                byte_end,
            });
        }
        TerminalSnapshot {
            lines,
            cursor,
            title: self.title.clone(),
        }
    }

    fn process_char(&mut self, ch: char) {
        let state = std::mem::replace(&mut self.parser, ParseState::Ground);
        match state {
            ParseState::Ground => match ch {
                '\u{1b}' => self.parser = ParseState::Escape,
                '\r' => {
                    self.buffer.x = 0;
                    self.buffer.wrap_pending = false;
                }
                '\n' => self.line_feed(),
                '\u{08}' => {
                    self.buffer.x = self.buffer.x.saturating_sub(1);
                    self.buffer.wrap_pending = false;
                }
                '\t' => {
                    let next = ((self.buffer.x / 8) + 1) * 8;
                    self.buffer.x = next.min(self.columns - 1);
                    self.buffer.wrap_pending = false;
                }
                '\u{0c}' => {
                    self.erase_display(2);
                    self.buffer.x = 0;
                    self.buffer.y = 0;
                    self.buffer.wrap_pending = false;
                }
                ch if ch >= ' ' && ch != '\u{7f}' => self.put_char(ch),
                _ => {}
            },
            ParseState::Escape => match ch {
                '[' => self.parser = ParseState::Csi(String::new()),
                ']' => {
                    self.parser = ParseState::Osc {
                        data: String::new(),
                        escaped: false,
                    }
                }
                'P' | '_' | '^' | 'X' => {
                    self.parser = ParseState::StringSequence { escaped: false }
                }
                '(' | ')' | '*' | '+' | '#' | '%' => self.parser = ParseState::SkipOne,
                '7' => {
                    self.buffer.saved = (self.buffer.x, self.buffer.y);
                }
                '8' => {
                    self.buffer.x = self.buffer.saved.0.min(self.columns - 1);
                    self.buffer.y = self.buffer.saved.1.min(self.rows - 1);
                    self.buffer.wrap_pending = false;
                }
                'D' => self.line_feed(),
                'E' => {
                    self.buffer.x = 0;
                    self.line_feed();
                }
                'M' => self.reverse_index(),
                'c' => self.hard_reset(),
                _ => {}
            },
            ParseState::Csi(mut sequence) => {
                if ch == '\u{1b}' {
                    self.parser = ParseState::Escape;
                } else if ch == '\u{18}' || ch == '\u{1a}' {
                    self.parser = ParseState::Ground;
                } else if ('@'..='~').contains(&ch) {
                    self.apply_csi(&sequence, ch);
                } else if sequence.len() < 96 && !ch.is_control() {
                    sequence.push(ch);
                    self.parser = ParseState::Csi(sequence);
                } else {
                    self.parser = ParseState::Csi(sequence);
                }
            }
            ParseState::Osc {
                mut data,
                mut escaped,
            } => {
                if ch == '\u{07}' || (escaped && ch == '\\') {
                    self.finish_osc(&data);
                } else if ch == '\u{1b}' {
                    escaped = true;
                    self.parser = ParseState::Osc { data, escaped };
                } else if data.len() < 4_096 && !ch.is_control() {
                    escaped = false;
                    data.push(ch);
                    self.parser = ParseState::Osc { data, escaped };
                } else {
                    self.parser = ParseState::Osc { data, escaped };
                }
            }
            ParseState::StringSequence { escaped } => {
                if ch == '\u{07}' || (escaped && ch == '\\') {
                    self.parser = ParseState::Ground;
                } else {
                    self.parser = ParseState::StringSequence {
                        escaped: ch == '\u{1b}',
                    };
                }
            }
            ParseState::SkipOne => {}
        }
    }

    fn finish_osc(&mut self, data: &str) {
        if let Some((command, value)) = data.split_once(';')
            && matches!(command, "0" | "1" | "2")
        {
            let title = value.trim().chars().take(160).collect::<String>();
            self.title = (!title.is_empty()).then_some(title);
        }
    }

    fn hard_reset(&mut self) {
        self.title = None;
        self.style = TerminalStyle::default();
        self.cursor_visible = true;
        self.cursor_keys_application = false;
        self.bracketed_paste = false;
        self.auto_wrap = true;
        self.alternate_main = None;
        self.scrollback.clear();
        self.buffer = ScreenBuffer::new(self.columns, self.rows);
        self.pending_utf8.clear();
    }

    fn put_char(&mut self, ch: char) {
        if self.buffer.wrap_pending && self.auto_wrap {
            self.buffer.x = 0;
            self.line_feed();
        }
        let x = self.buffer.x.min(self.columns - 1);
        let y = self.buffer.y.min(self.rows - 1);
        self.buffer.cells[y][x] = Cell {
            ch,
            style: self.style,
        };
        if x + 1 >= self.columns {
            if self.auto_wrap {
                self.buffer.wrap_pending = true;
            }
        } else {
            self.buffer.x = x + 1;
            self.buffer.wrap_pending = false;
        }
    }

    fn line_feed(&mut self) {
        self.buffer.wrap_pending = false;
        if self.buffer.y >= self.buffer.scroll_bottom {
            self.scroll_region_up(1);
        } else if self.buffer.y + 1 < self.rows {
            self.buffer.y += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.buffer.wrap_pending = false;
        if self.buffer.y <= self.buffer.scroll_top {
            self.scroll_region_down(1);
        } else {
            self.buffer.y = self.buffer.y.saturating_sub(1);
        }
    }

    fn scroll_region_up(&mut self, count: usize) {
        let top = self.buffer.scroll_top;
        let bottom = self.buffer.scroll_bottom.min(self.rows - 1);
        let removed = self.buffer.scroll_up(count);
        if self.alternate_main.is_none() && top == 0 && bottom + 1 == self.rows {
            for row in removed {
                if self.scrollback.len() == MAX_TERMINAL_SCROLLBACK {
                    self.scrollback.pop_front();
                }
                self.scrollback.push_back(row);
            }
        }
    }

    fn scroll_region_down(&mut self, count: usize) {
        self.buffer.scroll_down(count);
    }

    fn enter_alternate(&mut self) {
        if self.alternate_main.is_some() {
            return;
        }
        let active =
            std::mem::replace(&mut self.buffer, ScreenBuffer::new(self.columns, self.rows));
        self.alternate_main = Some(active);
    }

    fn leave_alternate(&mut self) {
        if let Some(main) = self.alternate_main.take() {
            self.buffer = main;
        }
    }

    fn apply_csi(&mut self, sequence: &str, final_byte: char) {
        let is_private = sequence.starts_with('?');
        let numeric = if sequence.starts_with(['?', '>', '!']) {
            &sequence[1..]
        } else {
            sequence
        };
        let values = if numeric.is_empty() {
            Vec::new()
        } else {
            numeric
                .split(';')
                .map(|part| {
                    part.split(':')
                        .next()
                        .unwrap_or_default()
                        .parse::<usize>()
                        .unwrap_or(0)
                })
                .collect::<Vec<_>>()
        };
        let one_or = |index: usize, fallback: usize| {
            values
                .get(index)
                .copied()
                .filter(|value| *value > 0)
                .unwrap_or(fallback)
        };
        let zero_or =
            |index: usize, fallback: usize| values.get(index).copied().unwrap_or(fallback);

        if is_private {
            match final_byte {
                'h' => {
                    for mode in values {
                        self.set_private_mode(mode, true);
                    }
                }
                'l' => {
                    for mode in values {
                        self.set_private_mode(mode, false);
                    }
                }
                _ => {}
            }
            return;
        }

        match final_byte {
            'A' => {
                self.buffer.y = self.buffer.y.saturating_sub(one_or(0, 1));
                self.buffer.wrap_pending = false;
            }
            'B' | 'e' => {
                self.buffer.y = (self.buffer.y + one_or(0, 1)).min(self.rows - 1);
                self.buffer.wrap_pending = false;
            }
            'C' | 'a' => {
                self.buffer.x = (self.buffer.x + one_or(0, 1)).min(self.columns - 1);
                self.buffer.wrap_pending = false;
            }
            'D' => {
                self.buffer.x = self.buffer.x.saturating_sub(one_or(0, 1));
                self.buffer.wrap_pending = false;
            }
            'E' => {
                self.buffer.x = 0;
                self.buffer.y = (self.buffer.y + one_or(0, 1)).min(self.rows - 1);
                self.buffer.wrap_pending = false;
            }
            'F' => {
                self.buffer.x = 0;
                self.buffer.y = self.buffer.y.saturating_sub(one_or(0, 1));
                self.buffer.wrap_pending = false;
            }
            'G' | '`' => {
                self.buffer.x = one_or(0, 1).saturating_sub(1).min(self.columns - 1);
                self.buffer.wrap_pending = false;
            }
            'd' => {
                self.buffer.y = one_or(0, 1).saturating_sub(1).min(self.rows - 1);
                self.buffer.wrap_pending = false;
            }
            'H' | 'f' => {
                self.buffer.y = one_or(0, 1).saturating_sub(1).min(self.rows - 1);
                self.buffer.x = one_or(1, 1).saturating_sub(1).min(self.columns - 1);
                self.buffer.wrap_pending = false;
            }
            'J' => self.erase_display(zero_or(0, 0)),
            'K' => self.erase_line(zero_or(0, 0)),
            'L' => self.insert_lines(one_or(0, 1)),
            'M' => self.delete_lines(one_or(0, 1)),
            'P' => self.delete_chars(one_or(0, 1)),
            '@' => self.insert_chars(one_or(0, 1)),
            'X' => self.erase_chars(one_or(0, 1)),
            'S' => self.scroll_region_up(one_or(0, 1)),
            'T' => self.scroll_region_down(one_or(0, 1)),
            'm' => self.apply_sgr(&values),
            'r' => {
                let top = one_or(0, 1).saturating_sub(1).min(self.rows - 1);
                let bottom = one_or(1, self.rows).saturating_sub(1).min(self.rows - 1);
                if top < bottom {
                    self.buffer.scroll_top = top;
                    self.buffer.scroll_bottom = bottom;
                    self.buffer.x = 0;
                    self.buffer.y = 0;
                    self.buffer.wrap_pending = false;
                }
            }
            's' => {
                self.buffer.saved = (self.buffer.x, self.buffer.y);
            }
            'u' => {
                self.buffer.x = self.buffer.saved.0.min(self.columns - 1);
                self.buffer.y = self.buffer.saved.1.min(self.rows - 1);
                self.buffer.wrap_pending = false;
            }
            _ => {}
        }
    }

    fn set_private_mode(&mut self, mode: usize, enabled: bool) {
        match mode {
            1 => self.cursor_keys_application = enabled,
            7 => self.auto_wrap = enabled,
            25 => self.cursor_visible = enabled,
            47 | 1047 | 1049 => {
                if enabled {
                    self.enter_alternate();
                } else {
                    self.leave_alternate();
                }
            }
            2004 => self.bracketed_paste = enabled,
            _ => {}
        }
    }

    fn erase_display(&mut self, mode: usize) {
        match mode {
            0 => {
                let x = self.buffer.x.min(self.columns - 1);
                let y = self.buffer.y.min(self.rows - 1);
                self.buffer.clear_row(y, x, self.columns);
                for row in y + 1..self.rows {
                    self.buffer.clear_row(row, 0, self.columns);
                }
            }
            1 => {
                let x = self.buffer.x.min(self.columns - 1);
                let y = self.buffer.y.min(self.rows - 1);
                for row in 0..y {
                    self.buffer.clear_row(row, 0, self.columns);
                }
                self.buffer.clear_row(y, 0, x.saturating_add(1));
            }
            2 => {
                for row in 0..self.rows {
                    self.buffer.clear_row(row, 0, self.columns);
                }
            }
            3 => self.scrollback.clear(),
            _ => {}
        }
    }

    fn erase_line(&mut self, mode: usize) {
        let x = self.buffer.x.min(self.columns - 1);
        let y = self.buffer.y.min(self.rows - 1);
        match mode {
            0 => self.buffer.clear_row(y, x, self.columns),
            1 => self.buffer.clear_row(y, 0, x.saturating_add(1)),
            2 => self.buffer.clear_row(y, 0, self.columns),
            _ => {}
        }
    }

    fn insert_lines(&mut self, count: usize) {
        let top = self
            .buffer
            .y
            .clamp(self.buffer.scroll_top, self.buffer.scroll_bottom);
        let bottom = self.buffer.scroll_bottom;
        let count = count.min(bottom - top + 1);
        let blank = vec![Cell::BLANK; self.columns];
        self.buffer.cells.drain(bottom - count + 1..=bottom);
        for offset in 0..count {
            self.buffer.cells.insert(top + offset, blank.clone());
        }
    }

    fn delete_lines(&mut self, count: usize) {
        let top = self
            .buffer
            .y
            .clamp(self.buffer.scroll_top, self.buffer.scroll_bottom);
        let bottom = self.buffer.scroll_bottom;
        let count = count.min(bottom - top + 1);
        let blank = vec![Cell::BLANK; self.columns];
        self.buffer.cells.drain(top..top + count);
        for offset in 0..count {
            self.buffer
                .cells
                .insert(bottom - count + 1 + offset, blank.clone());
        }
    }

    fn delete_chars(&mut self, count: usize) {
        let y = self.buffer.y.min(self.rows - 1);
        let x = self.buffer.x.min(self.columns - 1);
        let count = count.min(self.columns - x);
        for _ in 0..count {
            self.buffer.cells[y].remove(x);
            self.buffer.cells[y].push(Cell::BLANK);
        }
    }

    fn insert_chars(&mut self, count: usize) {
        let y = self.buffer.y.min(self.rows - 1);
        let x = self.buffer.x.min(self.columns - 1);
        let count = count.min(self.columns - x);
        for _ in 0..count {
            self.buffer.cells[y].pop();
            self.buffer.cells[y].insert(x, Cell::BLANK);
        }
    }

    fn erase_chars(&mut self, count: usize) {
        let y = self.buffer.y.min(self.rows - 1);
        let x = self.buffer.x.min(self.columns - 1);
        self.buffer.clear_row(y, x, x.saturating_add(count));
    }

    fn apply_sgr(&mut self, values: &[usize]) {
        if values.is_empty() {
            self.style = TerminalStyle::default();
            return;
        }
        let mut index = 0;
        while index < values.len() {
            match values[index] {
                0 => self.style = TerminalStyle::default(),
                1 => self.style.bold = true,
                2 => self.style.dim = true,
                3 => self.style.italic = true,
                4 => self.style.underline = true,
                22 => {
                    self.style.bold = false;
                    self.style.dim = false;
                }
                23 => self.style.italic = false,
                24 => self.style.underline = false,
                30..=37 => {
                    self.style.foreground =
                        Some(TerminalColor::Indexed((values[index] - 30) as u8));
                }
                39 => self.style.foreground = None,
                40..=47 => {
                    self.style.background =
                        Some(TerminalColor::Indexed((values[index] - 40) as u8));
                }
                49 => self.style.background = None,
                90..=97 => {
                    self.style.foreground =
                        Some(TerminalColor::Indexed((values[index] - 90 + 8) as u8));
                }
                100..=107 => {
                    self.style.background =
                        Some(TerminalColor::Indexed((values[index] - 100 + 8) as u8));
                }
                38 | 48 => {
                    let foreground = values[index] == 38;
                    if let Some(mode) = values.get(index + 1).copied() {
                        match mode {
                            5 => {
                                if let Some(value) = values.get(index + 2).copied() {
                                    let color = TerminalColor::Indexed(value.min(255) as u8);
                                    if foreground {
                                        self.style.foreground = Some(color);
                                    } else {
                                        self.style.background = Some(color);
                                    }
                                    index += 2;
                                }
                            }
                            2 => {
                                if let (Some(red), Some(green), Some(blue)) = (
                                    values.get(index + 2).copied(),
                                    values.get(index + 3).copied(),
                                    values.get(index + 4).copied(),
                                ) {
                                    let color = TerminalColor::Rgb(
                                        red.min(255) as u8,
                                        green.min(255) as u8,
                                        blue.min(255) as u8,
                                    );
                                    if foreground {
                                        self.style.foreground = Some(color);
                                    } else {
                                        self.style.background = Some(color);
                                    }
                                    index += 4;
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            index += 1;
        }
    }
}

fn cells_to_line(cells: &[Cell]) -> TerminalLine {
    let end = cells
        .iter()
        .rposition(|cell| *cell != Cell::BLANK)
        .map_or(0, |index| index + 1);
    let mut text = String::new();
    let mut spans = Vec::new();
    let mut current_style = None;
    let mut current_start = 0;
    for cell in &cells[..end] {
        let start = text.len();
        text.push(cell.ch);
        if cell.style == TerminalStyle::default() {
            if let Some(style) = current_style.take() {
                spans.push(TerminalStyleSpan {
                    start: current_start,
                    end: start,
                    style,
                });
            }
            continue;
        }
        match current_style {
            Some(style) if style == cell.style => {}
            Some(style) => {
                spans.push(TerminalStyleSpan {
                    start: current_start,
                    end: start,
                    style,
                });
                current_style = Some(cell.style);
                current_start = start;
            }
            None => {
                current_style = Some(cell.style);
                current_start = start;
            }
        }
    }
    if let Some(style) = current_style {
        spans.push(TerminalStyleSpan {
            start: current_start,
            end: text.len(),
            style,
        });
    }
    TerminalLine { text, spans }
}

#[derive(Debug)]
pub enum TerminalError {
    Spawn { program: PathBuf, message: String },
    Io(String),
    Unsupported,
}

impl std::fmt::Display for TerminalError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn { program, message } => {
                write!(formatter, "cannot start {}: {message}", program.display())
            }
            Self::Io(message) => write!(formatter, "terminal I/O failed: {message}"),
            Self::Unsupported => write!(formatter, "the integrated terminal is unavailable here"),
        }
    }
}

impl std::error::Error for TerminalError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    Started {
        program: String,
        working_dir: String,
        columns: usize,
        rows: usize,
    },
    Data(Vec<u8>),
    Exited {
        success: bool,
        exit_code: Option<i32>,
    },
    Error(String),
}

pub struct TerminalProcess {
    #[cfg(unix)]
    master: Arc<Mutex<File>>,
    #[cfg(unix)]
    child: Arc<Mutex<Child>>,
    #[cfg(unix)]
    process_group: i32,
    events: Receiver<TerminalEvent>,
    alive: Arc<AtomicBool>,
    stopped: AtomicBool,
}

impl TerminalProcess {
    pub fn spawn_shell(
        working_dir: &Path,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, TerminalError> {
        Self::spawn_shell_sized(
            working_dir,
            DEFAULT_TERMINAL_COLUMNS,
            DEFAULT_TERMINAL_ROWS,
            notify,
        )
    }

    pub fn spawn_shell_sized(
        working_dir: &Path,
        columns: usize,
        rows: usize,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, TerminalError> {
        let shell = default_shell();
        #[cfg(windows)]
        let args: Vec<OsString> = Vec::new();
        #[cfg(not(windows))]
        let args = vec![OsString::from("-l")];
        Self::spawn_program(
            &shell,
            &args,
            working_dir,
            columns.max(2),
            rows.max(2),
            notify,
        )
    }

    pub fn spawn_program(
        program: &Path,
        args: &[OsString],
        working_dir: &Path,
        columns: usize,
        rows: usize,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Result<Self, TerminalError> {
        #[cfg(unix)]
        {
            spawn_unix(program, args, working_dir, columns, rows, notify)
        }
        #[cfg(not(unix))]
        {
            let _ = (program, args, working_dir, columns, rows, notify);
            Err(TerminalError::Unsupported)
        }
    }

    pub fn try_event(&self) -> Option<TerminalEvent> {
        self.events.try_recv().ok()
    }

    pub fn is_running(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub fn write(&self, bytes: &[u8]) -> Result<(), TerminalError> {
        #[cfg(unix)]
        {
            let mut master = self
                .master
                .lock()
                .map_err(|_| TerminalError::Io("terminal lock poisoned".to_owned()))?;
            master
                .write_all(bytes)
                .map_err(|error| TerminalError::Io(error.to_string()))
        }
        #[cfg(not(unix))]
        {
            let _ = bytes;
            Err(TerminalError::Unsupported)
        }
    }

    pub fn resize(&self, columns: usize, rows: usize) {
        #[cfg(unix)]
        if let Ok(master) = self.master.lock() {
            let size = libc::winsize {
                ws_row: rows.clamp(1, u16::MAX as usize) as u16,
                ws_col: columns.clamp(1, u16::MAX as usize) as u16,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            unsafe {
                libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (columns, rows);
        }
    }

    pub fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(unix)]
        if self.alive.load(Ordering::SeqCst) {
            unsafe {
                libc::kill(-self.process_group, libc::SIGTERM);
            }
            if let Ok(mut child) = self.child.lock() {
                let deadline = std::time::Instant::now() + Duration::from_millis(180);
                loop {
                    match child.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if std::time::Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(10));
                        }
                        Ok(None) | Err(_) => {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            self.alive.store(false, Ordering::SeqCst);
        }
    }
}

impl Drop for TerminalProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

fn default_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
        .unwrap_or_else(|| {
            #[cfg(windows)]
            {
                std::env::var_os("COMSPEC")
                    .map(PathBuf::from)
                    .filter(|path| path.is_file())
                    .unwrap_or_else(|| PathBuf::from("cmd.exe"))
            }
            #[cfg(target_os = "macos")]
            {
                PathBuf::from("/bin/zsh")
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                let bash = PathBuf::from("/bin/bash");
                if bash.is_file() {
                    bash
                } else {
                    PathBuf::from("/bin/sh")
                }
            }
        })
}

#[cfg(unix)]
fn set_close_on_exec(fd: i32) -> Result<(), TerminalError> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) } < 0 {
        return Err(TerminalError::Io(io::Error::last_os_error().to_string()));
    }
    Ok(())
}

#[cfg(unix)]
fn spawn_unix(
    program: &Path,
    args: &[OsString],
    working_dir: &Path,
    columns: usize,
    rows: usize,
    notify: Arc<dyn Fn() + Send + Sync>,
) -> Result<TerminalProcess, TerminalError> {
    let mut master_fd = -1;
    let mut slave_fd = -1;
    let mut size = libc::winsize {
        ws_row: rows.clamp(1, u16::MAX as usize) as u16,
        ws_col: columns.clamp(1, u16::MAX as usize) as u16,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let size_ptr = std::ptr::from_mut(&mut size);
    let opened = unsafe {
        libc::openpty(
            &mut master_fd,
            &mut slave_fd,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            size_ptr,
        )
    };
    if opened != 0 {
        return Err(TerminalError::Io(io::Error::last_os_error().to_string()));
    }
    set_close_on_exec(master_fd)?;
    set_close_on_exec(slave_fd)?;
    let master = unsafe { File::from_raw_fd(master_fd) };
    let slave = unsafe { File::from_raw_fd(slave_fd) };
    let stdin = slave
        .try_clone()
        .map_err(|error| TerminalError::Io(error.to_string()))?;
    let stdout = slave
        .try_clone()
        .map_err(|error| TerminalError::Io(error.to_string()))?;

    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(working_dir)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env("TERM_PROGRAM", "DevEco Code Desktop")
        .stdin(Stdio::from(stdin))
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(slave));
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY as _, 0) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn().map_err(|error| TerminalError::Spawn {
        program: program.to_path_buf(),
        message: error.to_string(),
    })?;
    let process_group = child.id() as i32;
    let mut reader = master
        .try_clone()
        .map_err(|error| TerminalError::Io(error.to_string()))?;
    set_close_on_exec(reader.as_raw_fd())?;
    let master = Arc::new(Mutex::new(master));
    let child = Arc::new(Mutex::new(child));
    let alive = Arc::new(AtomicBool::new(true));
    let (sender, events) = mpsc::channel();
    let _ = sender.send(TerminalEvent::Started {
        program: program.to_string_lossy().into_owned(),
        working_dir: working_dir.to_string_lossy().into_owned(),
        columns,
        rows,
    });
    notify();
    let reader_sender = sender.clone();
    let reader_notify = Arc::clone(&notify);
    let reader_handle = thread::Builder::new()
        .name("deveco-terminal-reader".to_owned())
        .spawn(move || {
            let mut buffer = [0u8; 16 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if reader_sender
                            .send(TerminalEvent::Data(buffer[..read].to_vec()))
                            .is_err()
                        {
                            break;
                        }
                        reader_notify();
                    }
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        })
        .map_err(|error| TerminalError::Io(error.to_string()))?;
    let monitor_child = Arc::clone(&child);
    let monitor_alive = Arc::clone(&alive);
    thread::Builder::new()
        .name("deveco-terminal-monitor".to_owned())
        .spawn(move || {
            let status = loop {
                let result = monitor_child
                    .lock()
                    .map_err(|_| "terminal process lock poisoned".to_owned())
                    .and_then(|mut child| {
                        child
                            .try_wait()
                            .map_err(|error| format!("cannot poll terminal process: {error}"))
                    });
                match result {
                    Ok(Some(status)) => break Ok(status),
                    Ok(None) => thread::sleep(Duration::from_millis(60)),
                    Err(error) => break Err(error),
                }
            };
            let _ = reader_handle.join();
            monitor_alive.store(false, Ordering::SeqCst);
            match status {
                Ok(status) => {
                    let _ = sender.send(TerminalEvent::Exited {
                        success: status.success(),
                        exit_code: status.code(),
                    });
                }
                Err(error) => {
                    let _ = sender.send(TerminalEvent::Error(error));
                }
            }
            notify();
        })
        .map_err(|error| TerminalError::Io(error.to_string()))?;

    Ok(TerminalProcess {
        master,
        child,
        process_group,
        events,
        alive,
        stopped: AtomicBool::new(false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line_texts(snapshot: &TerminalSnapshot) -> Vec<&str> {
        snapshot
            .lines
            .iter()
            .map(|line| line.text.as_str())
            .collect()
    }

    #[test]
    fn screen_scrolls_into_bounded_scrollback_and_keeps_the_cursor_visible() {
        let mut screen = TerminalScreen::new(20, 3);
        screen.feed(b"alpha\r\nbeta\r\ngamma\r\ndelta");
        let snapshot = screen.snapshot(20);
        assert_eq!(line_texts(&snapshot), ["alpha", "beta", "gamma", "delta"]);
        let cursor = snapshot.cursor.unwrap();
        assert_eq!(cursor.line, 3);
        assert_eq!(cursor.column, 5);
        assert_eq!(line_texts(&screen.snapshot(2)), ["gamma", "delta"]);
    }

    #[test]
    fn screen_handles_carriage_returns_erase_line_and_cursor_positioning() {
        let mut screen = TerminalScreen::new(24, 4);
        screen.feed(b"progress 10%\rprogress 100%\r\n");
        screen.feed(b"\x1b[1;1H\x1b[2Kclean\x1b[1;3H!\x1b[K");
        let snapshot = screen.snapshot(20);
        assert_eq!(line_texts(&snapshot), ["cl!"]);
        let cursor = snapshot.cursor.unwrap();
        assert_eq!(cursor.line, 0);
        assert_eq!(cursor.column, 3);
    }

    #[test]
    fn screen_preserves_alternate_screen_content_separately() {
        let mut screen = TerminalScreen::new(20, 5);
        screen.feed(b"shell output\r\n");
        screen.feed(b"\x1b[?1049h\x1b[2J\x1b[Heditor\r\nstatus");
        let alternate = screen.snapshot(20);
        assert_eq!(line_texts(&alternate), ["editor", "status"]);
        screen.feed(b"\x1b[?1049l");
        let restored = screen.snapshot(20);
        assert_eq!(line_texts(&restored), ["shell output", ""]);
    }

    #[test]
    fn screen_decodes_sgr_colors_bold_and_default_colors() {
        let mut screen = TerminalScreen::new(30, 3);
        screen.feed(b"\x1b[1;31merror\x1b[0m ok \x1b[38;2;10;20;30mrgb\x1b[39m");
        let snapshot = screen.snapshot(10);
        let line = &snapshot.lines[0];
        assert_eq!(line.text, "error ok rgb");
        assert_eq!(line.spans.len(), 2);
        assert_eq!(
            line.spans[0].style.foreground,
            Some(TerminalColor::Indexed(1))
        );
        assert!(line.spans[0].style.bold);
        assert_eq!(
            line.spans[1].style.foreground,
            Some(TerminalColor::Rgb(10, 20, 30))
        );
    }

    #[test]
    fn screen_decodes_split_utf8_and_tracks_osc_titles() {
        let mut screen = TerminalScreen::new(30, 3);
        let text = "构建完成".as_bytes();
        screen.feed(&text[..2]);
        screen.feed(&text[2..5]);
        screen.feed(&text[5..]);
        screen.feed(b"\x1b]0;Workspace Build\x07");
        let snapshot = screen.snapshot(10);
        assert_eq!(snapshot.lines[0].text, "构建完成");
        assert_eq!(snapshot.title.as_deref(), Some("Workspace Build"));
    }

    #[cfg(unix)]
    #[test]
    fn pty_process_streams_output_accepts_input_and_reports_exit() {
        let root = std::env::temp_dir();
        let notify = Arc::new(|| {});
        let process = TerminalProcess::spawn_program(
            Path::new("/bin/sh"),
            &[
                OsString::from("-c"),
                OsString::from("read line; printf 'got:%s\\n' \"$line\"; exit 7"),
            ],
            &root,
            40,
            8,
            notify,
        )
        .expect("spawn interactive PTY");
        process.write(b"hello\n").expect("write PTY input");

        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let mut output = Vec::new();
        let mut exit = None;
        while std::time::Instant::now() < deadline && exit.is_none() {
            match process.events.recv_timeout(Duration::from_millis(100)) {
                Ok(TerminalEvent::Data(bytes)) => output.extend(bytes),
                Ok(TerminalEvent::Exited { success, exit_code }) => {
                    exit = Some((success, exit_code))
                }
                Ok(TerminalEvent::Error(error)) => panic!("terminal error: {error}"),
                Ok(TerminalEvent::Started { .. }) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let (success, exit_code) = exit.expect("PTY process should exit");
        assert!(!success);
        assert_eq!(exit_code, Some(7));
        let mut screen = TerminalScreen::new(80, 16);
        screen.feed(&output);
        let snapshot = screen.snapshot(50);
        assert!(
            snapshot
                .lines
                .iter()
                .any(|line| line.text.contains("got:hello")),
            "missing PTY output: {:?}",
            snapshot.lines
        );
    }

    #[cfg(unix)]
    #[test]
    fn stop_termininates_the_pty_process_group() {
        let notify = Arc::new(|| {});
        let process = TerminalProcess::spawn_program(
            Path::new("/bin/sh"),
            &[OsString::from("-c"), OsString::from("sleep 30")],
            &std::env::temp_dir(),
            40,
            8,
            notify,
        )
        .expect("spawn sleeping PTY");
        process.stop();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        let mut exited = false;
        while std::time::Instant::now() < deadline {
            match process.events.recv_timeout(Duration::from_millis(50)) {
                Ok(TerminalEvent::Exited { .. }) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    exited = true;
                    break;
                }
                _ => {}
            }
        }
        assert!(exited, "stopped terminal must report process exit");
    }
}
