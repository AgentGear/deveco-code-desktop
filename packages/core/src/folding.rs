//! Language-aware code folding regions and collapse-state recovery.
//!
//! Folding is independent from any UI toolkit: this module scans source text into 0-based
//! inclusive line regions and remembers which region headers the user collapsed so edits that
//! shift or rename a header keep its fold state.

use std::collections::HashMap;

use crate::workspace::Language;

/// Sources larger than this are not scanned for folds. Refreshing on every keystroke must stay
/// cheap for ordinary project files, and pathological generated files gain little from folding.
pub const MAX_FOLD_SOURCE_BYTES: usize = 1_000_000;
/// Upper bound on logical lines considered for folding.
pub const MAX_FOLD_LINES: usize = 100_000;
/// Upper bound on fold regions returned for one document.
pub const MAX_FOLD_REGIONS: usize = 4_096;
/// Header text kept for collapse-state recovery, in Unicode scalar values.
const MAX_FOLD_HEADER_CHARS: usize = 160;
/// Nesting limit for bracket and template-expression scanning.
const MAX_FOLD_DEPTH: usize = 256;

/// A collapsible block of 0-based logical lines.
///
/// `start_line` is the header line that stays visible, and `end_line` (inclusive) is the last
/// line hidden when the region is collapsed. Only regions that span at least two lines exist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FoldRegion {
    pub start_line: usize,
    pub end_line: usize,
}

impl FoldRegion {
    pub const fn new(start_line: usize, end_line: usize) -> Self {
        Self {
            start_line,
            end_line,
        }
    }
}

/// A fold region together with its current collapsed state.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
    pub collapsed: bool,
}

impl FoldRange {
    pub const fn new(start_line: usize, end_line: usize, collapsed: bool) -> Self {
        Self {
            start_line,
            end_line,
            collapsed,
        }
    }

    pub const fn hidden_line_count(self) -> usize {
        if self.collapsed {
            self.end_line.saturating_sub(self.start_line)
        } else {
            0
        }
    }
}

/// Folding regions and collapse state for one document.
///
/// The state survives `refresh` when the document text changes: a collapsed region is recovered
/// by matching its trimmed header text to the closest previous line, then by matching the same
/// start line when the header itself was edited. Unmatched regions start expanded.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoldState {
    ranges: Vec<FoldRange>,
    headers: Vec<String>,
}

impl FoldState {
    /// Scans `text` and returns the fold state with every region expanded.
    pub fn compute(language: Language, text: &str) -> Self {
        let mut state = Self::default();
        state.refresh(language, text);
        state
    }

    /// Recomputes regions for `text` while preserving collapsed headers where possible.
    pub fn refresh(&mut self, language: Language, text: &str) {
        let regions = compute_fold_regions(language, text);
        if regions.is_empty() {
            self.ranges.clear();
            self.headers.clear();
            return;
        }
        let lines: Vec<&str> = text.split('\n').collect();
        let headers: Vec<String> = regions
            .iter()
            .map(|region| header_signature(lines.get(region.start_line).copied()))
            .collect();

        let old_ranges = std::mem::take(&mut self.ranges);
        let old_headers = std::mem::take(&mut self.headers);
        let collapsed = transfer_collapsed_state(&old_ranges, &old_headers, &regions, &headers);

        self.ranges = regions
            .iter()
            .zip(collapsed)
            .map(|(region, collapsed)| {
                FoldRange::new(region.start_line, region.end_line, collapsed)
            })
            .collect();
        self.headers = headers;
    }

    pub fn ranges(&self) -> &[FoldRange] {
        &self.ranges
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    pub fn collapsed_count(&self) -> usize {
        self.ranges.iter().filter(|range| range.collapsed).count()
    }

    pub fn has_collapsed(&self) -> bool {
        self.ranges.iter().any(|range| range.collapsed)
    }

    /// Toggles every region starting at `start_line`. Returns whether a region matched.
    pub fn toggle(&mut self, start_line: usize) -> bool {
        let mut toggled = false;
        for range in &mut self.ranges {
            if range.start_line == start_line {
                range.collapsed = !range.collapsed;
                toggled = true;
            }
        }
        toggled
    }

    /// Sets the collapse state of the region starting at `start_line`. Returns whether it changed.
    pub fn set_collapsed(&mut self, start_line: usize, collapsed: bool) -> bool {
        let mut changed = false;
        for range in &mut self.ranges {
            if range.start_line == start_line && range.collapsed != collapsed {
                range.collapsed = collapsed;
                changed = true;
            }
        }
        changed
    }

    /// Toggles the fold at the cursor: expands the innermost collapsed region containing `line`,
    /// or collapses the innermost region containing `line` when nothing is collapsed there.
    pub fn toggle_at_line(&mut self, line: usize) -> bool {
        let index = self
            .innermost_containing(line, true)
            .or_else(|| self.innermost_containing(line, false));
        if let Some(index) = index {
            self.ranges[index].collapsed = !self.ranges[index].collapsed;
            true
        } else {
            false
        }
    }

    /// Collapses the innermost expanded region containing `line`. Returns whether it changed.
    pub fn fold_at_line(&mut self, line: usize) -> bool {
        let Some(index) = self.innermost_containing(line, false) else {
            return false;
        };
        if self.ranges[index].collapsed {
            return false;
        }
        self.ranges[index].collapsed = true;
        true
    }

    /// Expands the innermost collapsed region containing `line`. Returns whether it changed.
    pub fn unfold_at_line(&mut self, line: usize) -> bool {
        let Some(index) = self.innermost_containing(line, true) else {
            return false;
        };
        self.ranges[index].collapsed = false;
        true
    }

    fn innermost_containing(&self, line: usize, only_collapsed: bool) -> Option<usize> {
        let mut best: Option<usize> = None;
        for (index, range) in self.ranges.iter().enumerate() {
            if only_collapsed && !range.collapsed {
                continue;
            }
            if range.start_line > line || line > range.end_line {
                continue;
            }
            let replace = best.is_none_or(|current| {
                let current = self.ranges[current];
                let span = range.end_line - range.start_line;
                let current_span = current.end_line - current.start_line;
                (span, current.start_line) <= (current_span, range.start_line)
            });
            if replace {
                best = Some(index);
            }
        }
        best
    }

    /// Collapses outermost regions and expands nested regions so expanding an outer block reveals
    /// its full body. Returns how many regions were newly collapsed.
    pub fn collapse_all(&mut self) -> usize {
        let mut nested = vec![false; self.ranges.len()];
        for (index, range) in self.ranges.iter().enumerate() {
            for (other_index, other) in self.ranges.iter().enumerate() {
                if index == other_index {
                    continue;
                }
                if other.start_line <= range.start_line
                    && range.end_line <= other.end_line
                    && (other.start_line < range.start_line || range.end_line < other.end_line)
                {
                    nested[index] = true;
                    break;
                }
            }
        }
        let mut changed = 0;
        for (index, range) in self.ranges.iter_mut().enumerate() {
            let target = !nested[index];
            if target && !range.collapsed {
                changed += 1;
            }
            range.collapsed = target;
        }
        changed
    }

    /// Expands every region. Returns how many regions changed from collapsed to expanded.
    pub fn expand_all(&mut self) -> usize {
        let mut changed = 0;
        for range in &mut self.ranges {
            if range.collapsed {
                range.collapsed = false;
                changed += 1;
            }
        }
        changed
    }
}

fn header_signature(line: Option<&str>) -> String {
    let Some(line) = line else {
        return String::new();
    };
    line.trim().chars().take(MAX_FOLD_HEADER_CHARS).collect()
}

fn transfer_collapsed_state(
    old_ranges: &[FoldRange],
    old_headers: &[String],
    new_regions: &[FoldRegion],
    new_headers: &[String],
) -> Vec<bool> {
    let old_len = old_ranges.len().min(old_headers.len());
    let new_len = new_regions.len().min(new_headers.len());
    let mut collapsed = vec![false; new_len];
    if old_len == 0 || new_len == 0 || !old_ranges[..old_len].iter().any(|range| range.collapsed) {
        return collapsed;
    }
    let mut old_matched = vec![false; old_len];
    let mut new_matched = vec![false; new_len];

    let anchors = unique_header_anchors(&old_headers[..old_len], &new_headers[..new_len]);
    let mut previous_old = 0usize;
    let mut previous_new = 0usize;
    for &(anchor_old, anchor_new) in &anchors {
        match_segment(
            previous_old..anchor_old,
            previous_new..anchor_new,
            &old_ranges[..old_len],
            &old_headers[..old_len],
            &new_headers[..new_len],
            &mut collapsed,
            &mut old_matched,
            &mut new_matched,
        );
        if old_ranges[anchor_old].collapsed {
            collapsed[anchor_new] = true;
        }
        old_matched[anchor_old] = true;
        new_matched[anchor_new] = true;
        previous_old = anchor_old + 1;
        previous_new = anchor_new + 1;
    }
    match_segment(
        previous_old..old_len,
        previous_new..new_len,
        &old_ranges[..old_len],
        &old_headers[..old_len],
        &new_headers[..new_len],
        &mut collapsed,
        &mut old_matched,
        &mut new_matched,
    );

    for old_index in 0..old_len {
        if old_matched[old_index] || !old_ranges[old_index].collapsed {
            continue;
        }
        let header = &old_headers[old_index];
        let new_index = (0..new_len)
            .filter(|index| !new_matched[*index] && new_headers[*index] == *header)
            .min_by_key(|index| {
                new_regions[*index]
                    .start_line
                    .abs_diff(old_ranges[old_index].start_line)
            });
        if let Some(new_index) = new_index {
            collapsed[new_index] = true;
            new_matched[new_index] = true;
            old_matched[old_index] = true;
        }
    }
    for old_index in 0..old_len {
        if old_matched[old_index] || !old_ranges[old_index].collapsed {
            continue;
        }
        let line = old_ranges[old_index].start_line;
        if let Some(new_index) = (0..new_len)
            .find(|index| !new_matched[*index] && new_regions[*index].start_line == line)
        {
            collapsed[new_index] = true;
            new_matched[new_index] = true;
        }
    }
    collapsed
}

fn unique_header_anchors(old_headers: &[String], new_headers: &[String]) -> Vec<(usize, usize)> {
    let mut old_positions: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, header) in old_headers.iter().enumerate() {
        old_positions
            .entry(header.as_str())
            .or_default()
            .push(index);
    }
    let mut new_positions: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, header) in new_headers.iter().enumerate() {
        new_positions
            .entry(header.as_str())
            .or_default()
            .push(index);
    }
    let mut pairs: Vec<(usize, usize)> = old_positions
        .iter()
        .filter_map(|(header, old)| {
            let new = new_positions.get(header)?;
            (old.len() == 1 && new.len() == 1).then_some((old[0], new[0]))
        })
        .collect();
    pairs.sort_unstable();
    longest_increasing_pairs(pairs)
}

fn longest_increasing_pairs(pairs: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    let mut tails: Vec<usize> = Vec::new();
    let mut predecessors: Vec<Option<usize>> = vec![None; pairs.len()];
    for (index, &(_, new_index)) in pairs.iter().enumerate() {
        let position = tails.partition_point(|&tail| pairs[tail].1 < new_index);
        if position > 0 {
            predecessors[index] = Some(tails[position - 1]);
        }
        if position == tails.len() {
            tails.push(index);
        } else {
            tails[position] = index;
        }
    }
    let mut result = Vec::new();
    let mut current = tails.last().copied();
    while let Some(index) = current {
        result.push(pairs[index]);
        current = predecessors[index];
    }
    result.reverse();
    result
}

#[allow(clippy::too_many_arguments)]
fn match_segment(
    old_slice: std::ops::Range<usize>,
    new_slice: std::ops::Range<usize>,
    old_ranges: &[FoldRange],
    old_headers: &[String],
    new_headers: &[String],
    collapsed: &mut [bool],
    old_matched: &mut [bool],
    new_matched: &mut [bool],
) {
    if old_slice.is_empty() || new_slice.is_empty() {
        return;
    }
    let mut old_ordinals: HashMap<(&str, usize), usize> = HashMap::new();
    let mut old_counts: HashMap<&str, usize> = HashMap::new();
    for old_index in old_slice {
        let header = old_headers[old_index].as_str();
        let count = old_counts.entry(header).or_insert(0);
        old_ordinals.insert((header, *count), old_index);
        *count += 1;
    }
    let mut new_counts: HashMap<&str, usize> = HashMap::new();
    for new_index in new_slice {
        let header = new_headers[new_index].as_str();
        let count = new_counts.entry(header).or_insert(0);
        if let Some(&old_index) = old_ordinals.get(&(header, *count)) {
            if old_ranges[old_index].collapsed {
                collapsed[new_index] = true;
            }
            old_matched[old_index] = true;
            new_matched[new_index] = true;
        }
        *count += 1;
    }
}

/// Computes fold regions for `text` according to its language.
///
/// Regions are sorted by `start_line` with at most one region per start line (the widest span
/// wins) and are capped at [`MAX_FOLD_REGIONS`].
pub fn compute_fold_regions(language: Language, text: &str) -> Vec<FoldRegion> {
    if text.is_empty() || text.len() > MAX_FOLD_SOURCE_BYTES {
        return Vec::new();
    }
    let line_count = text
        .as_bytes()
        .iter()
        .filter(|byte| **byte == b'\n')
        .take(MAX_FOLD_LINES + 1)
        .count()
        + 1;
    if line_count > MAX_FOLD_LINES {
        return Vec::new();
    }
    let mut regions = match language {
        Language::TypeScript | Language::JavaScript => js_folds(text),
        Language::Json5 => json_folds(text, true),
        Language::Json => json_folds(text, false),
        Language::C | Language::Cpp => c_folds(text),
        Language::Rust => rust_folds(text),
        Language::CMake => cmake_folds(text),
        Language::Toml => toml_folds(text),
        Language::Markdown => markdown_folds(text),
        Language::Text => Vec::new(),
    };
    finalize_regions(&mut regions);
    regions
}

fn finalize_regions(regions: &mut Vec<FoldRegion>) {
    regions.retain(|region| region.end_line > region.start_line);
    regions.sort_unstable_by(|left, right| {
        left.start_line
            .cmp(&right.start_line)
            .then_with(|| right.end_line.cmp(&left.end_line))
    });
    regions.dedup_by_key(|region| region.start_line);
    regions.truncate(MAX_FOLD_REGIONS);
}

fn blank_range(mask: &mut [u8], start: usize, end: usize) {
    let start = start.min(mask.len());
    let end = end.min(mask.len()).max(start);
    for byte in &mut mask[start..end] {
        if *byte != b'\n' && *byte != b'\r' {
            *byte = b' ';
        }
    }
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$'
}

fn utf8_char_len(first: u8) -> usize {
    match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF7 => 4,
        _ => 1,
    }
}

/// Masks a quoted string starting at `*index`. With `stop_at_newline`, an unescaped newline ends
/// the scan without being masked so an unterminated quote cannot swallow the rest of the file.
fn mask_quoted(bytes: &[u8], mask: &mut [u8], index: &mut usize, quote: u8, stop_at_newline: bool) {
    let start = *index;
    mask[start] = b' ';
    let mut cursor = start + 1;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'\\' {
            mask[cursor] = b' ';
            if cursor + 1 < bytes.len() {
                if bytes[cursor + 1] != b'\n' && bytes[cursor + 1] != b'\r' {
                    mask[cursor + 1] = b' ';
                }
                cursor += 2;
            } else {
                cursor += 1;
            }
            continue;
        }
        if byte == quote {
            mask[cursor] = b' ';
            cursor += 1;
            break;
        }
        if stop_at_newline && (byte == b'\n' || byte == b'\r') {
            break;
        }
        if byte != b'\n' && byte != b'\r' {
            mask[cursor] = b' ';
        }
        cursor += 1;
    }
    *index = cursor;
}

/// Masks a `//` or `/* */` comment starting at `*index`.
fn mask_slash_comment(bytes: &[u8], mask: &mut [u8], index: &mut usize, nested_blocks: bool) {
    let start = *index;
    if bytes.get(start + 1) == Some(&b'/') {
        let mut end = start + 2;
        while end < bytes.len() && bytes[end] != b'\n' {
            end += 1;
        }
        blank_range(mask, start, end);
        *index = end;
        return;
    }
    let mut depth = 1usize;
    let mut end = start + 2;
    while end < bytes.len() && depth > 0 {
        if nested_blocks && bytes[end] == b'/' && bytes.get(end + 1) == Some(&b'*') {
            depth += 1;
            end += 2;
        } else if bytes[end] == b'*' && bytes.get(end + 1) == Some(&b'/') {
            depth -= 1;
            end += 2;
        } else {
            end += 1;
        }
    }
    let end = end.min(bytes.len());
    blank_range(mask, start, end);
    *index = end;
}

fn collect_bracket_folds(masked: &[u8], fold_brackets: &[u8]) -> Vec<FoldRegion> {
    #[derive(Clone, Copy)]
    struct Open {
        byte: u8,
        line: usize,
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut regions = Vec::new();
    let mut line = 0usize;
    let mut index = 0usize;
    while index < masked.len() {
        let byte = masked[index];
        match byte {
            b'\n' => line += 1,
            b'{' | b'[' if fold_brackets.contains(&byte) => {
                if stack.len() < MAX_FOLD_DEPTH {
                    stack.push(Open { byte, line });
                }
            }
            b'}' | b']' => {
                let opener = if byte == b'}' { b'{' } else { b'[' };
                if let Some(position) = stack.iter().rposition(|open| open.byte == opener) {
                    let open = stack[position];
                    stack.truncate(position);
                    if line > open.line && regions.len() < MAX_FOLD_REGIONS {
                        regions.push(FoldRegion::new(open.line, line));
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    regions
}

// ---------------------------------------------------------------------------
// JavaScript / TypeScript
// ---------------------------------------------------------------------------

fn js_folds(text: &str) -> Vec<FoldRegion> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    mask_js_code(bytes, &mut mask, &mut index, false, 0);
    collect_bracket_folds(&mask, b"{}[]")
}

fn js_regex_allowed(bytes: &[u8], slash: usize) -> bool {
    let mut end = slash;
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if end == 0 {
        return true;
    }
    let previous = bytes[end - 1];
    if matches!(
        previous,
        b'(' | b','
            | b'='
            | b':'
            | b'['
            | b'!'
            | b'&'
            | b'|'
            | b'?'
            | b'{'
            | b'}'
            | b';'
            | b'~'
            | b'<'
            | b'>'
    ) {
        return true;
    }
    if !is_ident_byte(previous) {
        return false;
    }
    let mut start = end;
    while start > 0 && is_ident_byte(bytes[start - 1]) {
        start -= 1;
    }
    matches!(
        &bytes[start..end],
        b"return"
            | b"case"
            | b"throw"
            | b"typeof"
            | b"instanceof"
            | b"in"
            | b"of"
            | b"new"
            | b"delete"
            | b"void"
            | b"yield"
            | b"await"
            | b"do"
            | b"else"
            | b"extends"
    )
}

fn mask_js_regex(bytes: &[u8], mask: &mut [u8], index: &mut usize) -> bool {
    let start = *index;
    let mut cursor = start + 1;
    let mut in_class = false;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        match byte {
            b'\\' => {
                if cursor + 1 >= bytes.len()
                    || bytes[cursor + 1] == b'\n'
                    || bytes[cursor + 1] == b'\r'
                {
                    return false;
                }
                cursor += 2;
            }
            b'\n' | b'\r' => return false,
            b'[' => {
                in_class = true;
                cursor += 1;
            }
            b']' => {
                in_class = false;
                cursor += 1;
            }
            b'/' if !in_class => {
                let end = cursor + 1;
                blank_range(mask, start, end);
                *index = end;
                return true;
            }
            _ => cursor += 1,
        }
    }
    false
}

fn mask_js_template(bytes: &[u8], mask: &mut [u8], index: &mut usize, depth: usize) {
    if depth > MAX_FOLD_DEPTH {
        blank_range(mask, *index, bytes.len());
        *index = bytes.len();
        return;
    }
    let start = *index;
    mask[start] = b' ';
    let mut cursor = start + 1;
    while cursor < bytes.len() {
        match bytes[cursor] {
            b'\\' => {
                mask[cursor] = b' ';
                if cursor + 1 < bytes.len() {
                    if bytes[cursor + 1] != b'\n' && bytes[cursor + 1] != b'\r' {
                        mask[cursor + 1] = b' ';
                    }
                    cursor += 2;
                } else {
                    cursor += 1;
                }
            }
            b'`' => {
                mask[cursor] = b' ';
                *index = cursor + 1;
                return;
            }
            b'$' if bytes.get(cursor + 1) == Some(&b'{') => {
                mask[cursor] = b' ';
                mask[cursor + 1] = b' ';
                cursor += 2;
                *index = cursor;
                mask_js_code(bytes, mask, index, true, depth + 1);
                cursor = *index;
            }
            byte => {
                if byte != b'\n' && byte != b'\r' {
                    mask[cursor] = b' ';
                }
                cursor += 1;
            }
        }
    }
    *index = cursor;
}

fn mask_js_code(
    bytes: &[u8],
    mask: &mut [u8],
    index: &mut usize,
    template_expression: bool,
    depth: usize,
) {
    if depth > MAX_FOLD_DEPTH {
        blank_range(mask, *index, bytes.len());
        *index = bytes.len();
        return;
    }
    let mut brace_depth = 0usize;
    while *index < bytes.len() {
        let cursor = *index;
        let byte = bytes[cursor];
        if template_expression && byte == b'}' && brace_depth == 0 {
            mask[cursor] = b' ';
            *index = cursor + 1;
            return;
        }
        match byte {
            b'/' if bytes.get(cursor + 1) == Some(&b'/') => {
                mask_slash_comment(bytes, mask, index, false);
            }
            b'/' if bytes.get(cursor + 1) == Some(&b'*') => {
                mask_slash_comment(bytes, mask, index, false);
            }
            b'/' if js_regex_allowed(bytes, cursor) => {
                if !mask_js_regex(bytes, mask, index) {
                    *index = cursor + 1;
                }
            }
            b'\'' | b'"' => {
                mask_quoted(bytes, mask, index, byte, true);
            }
            b'`' => {
                mask_js_template(bytes, mask, index, depth + 1);
            }
            b'{' => {
                brace_depth += 1;
                *index = cursor + 1;
            }
            b'}' => {
                brace_depth = brace_depth.saturating_sub(1);
                *index = cursor + 1;
            }
            _ => {
                *index = cursor + 1;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// JSON / JSON5
// ---------------------------------------------------------------------------

fn json_folds(text: &str, json5: bool) -> Vec<FoldRegion> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'"' => mask_quoted(bytes, &mut mask, &mut index, b'"', true),
            b'\'' if json5 => mask_quoted(bytes, &mut mask, &mut index, b'\'', true),
            b'/' if json5 && bytes.get(index + 1) == Some(&b'/') => {
                mask_slash_comment(bytes, &mut mask, &mut index, false);
            }
            b'/' if json5 && bytes.get(index + 1) == Some(&b'*') => {
                mask_slash_comment(bytes, &mut mask, &mut index, false);
            }
            _ => index += 1,
        }
    }
    collect_bracket_folds(&mask, b"{}[]")
}

// ---------------------------------------------------------------------------
// Rust
// ---------------------------------------------------------------------------

fn rust_folds(text: &str) -> Vec<FoldRegion> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'/' if matches!(bytes.get(index + 1), Some(b'/') | Some(b'*')) => {
                mask_slash_comment(bytes, &mut mask, &mut index, true);
            }
            b'"' => mask_quoted(bytes, &mut mask, &mut index, b'"', false),
            b'\'' => {
                if let Some(length) = rust_char_literal_len(bytes, index) {
                    blank_range(&mut mask, index, index + length);
                    index += length;
                } else {
                    index += 1;
                }
            }
            b'r' | b'b' | b'c' => {
                if let Some((hashes, content_start)) = rust_raw_string_start(bytes, index) {
                    let end = rust_raw_string_end(bytes, content_start, hashes);
                    blank_range(&mut mask, index, end);
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    collect_bracket_folds(&mask, b"{}")
}

fn rust_raw_string_start(bytes: &[u8], position: usize) -> Option<(usize, usize)> {
    if position > 0 && is_ident_byte(bytes[position - 1]) {
        return None;
    }
    let after_prefix = match bytes[position] {
        b'r' => position + 1,
        b'b' | b'c' if bytes.get(position + 1) == Some(&b'r') => position + 2,
        _ => return None,
    };
    let mut hashes = 0usize;
    let mut cursor = after_prefix;
    while bytes.get(cursor) == Some(&b'#') {
        hashes += 1;
        cursor += 1;
    }
    (bytes.get(cursor) == Some(&b'"')).then_some((hashes, cursor + 1))
}

fn rust_raw_string_end(bytes: &[u8], content_start: usize, hashes: usize) -> usize {
    let mut cursor = content_start;
    while cursor < bytes.len() {
        if bytes[cursor] == b'"'
            && bytes
                .get(cursor + 1..cursor + 1 + hashes)
                .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'#'))
        {
            return cursor + 1 + hashes;
        }
        cursor += 1;
    }
    bytes.len()
}

fn rust_char_literal_len(bytes: &[u8], position: usize) -> Option<usize> {
    let mut cursor = position + 1;
    if cursor >= bytes.len() {
        return None;
    }
    if bytes[cursor] == b'\\' {
        cursor += 1;
        if cursor < bytes.len() {
            cursor += 1;
        }
        while cursor < bytes.len() && cursor < position + 16 {
            match bytes[cursor] {
                b'\'' => return Some(cursor + 1 - position),
                b'\n' | b'\r' => return None,
                _ => cursor += 1,
            }
        }
        return None;
    }
    match bytes[cursor] {
        b'\n' | b'\r' | b'\'' => return None,
        first => cursor += utf8_char_len(first),
    }
    (bytes.get(cursor) == Some(&b'\'')).then_some(cursor + 1 - position)
}

// ---------------------------------------------------------------------------
// C / C++
// ---------------------------------------------------------------------------

fn c_folds(text: &str) -> Vec<FoldRegion> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    while index < bytes.len() {
        let byte = bytes[index];
        match byte {
            b'/' if matches!(bytes.get(index + 1), Some(b'/') | Some(b'*')) => {
                mask_slash_comment(bytes, &mut mask, &mut index, false);
            }
            b'"' => mask_quoted(bytes, &mut mask, &mut index, b'"', true),
            b'\'' => {
                let previous_is_digit = index > 0 && bytes[index - 1].is_ascii_digit();
                let next_is_digit = bytes
                    .get(index + 1)
                    .is_some_and(|byte| byte.is_ascii_digit());
                if previous_is_digit && next_is_digit {
                    index += 1;
                } else {
                    mask_quoted(bytes, &mut mask, &mut index, b'\'', true);
                }
            }
            b'R' if bytes.get(index + 1) == Some(&b'"') => {
                if let Some(end) = c_raw_string_end(bytes, index) {
                    blank_range(&mut mask, index, end);
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    let mut regions = collect_bracket_folds(&mask, b"{}");
    let masked = String::from_utf8(mask).unwrap_or_default();
    regions.extend(c_preprocessor_folds(&masked));
    regions
}

fn c_raw_string_end(bytes: &[u8], position: usize) -> Option<usize> {
    let mut cursor = position + 2;
    let delimiter_start = cursor;
    while cursor < bytes.len() && cursor - delimiter_start <= 16 {
        match bytes[cursor] {
            b'(' => {
                let delimiter = &bytes[delimiter_start..cursor];
                let mut scan = cursor + 1;
                while scan < bytes.len() {
                    let suffix = scan + 1 + delimiter.len();
                    if bytes[scan] == b')'
                        && bytes.get(scan + 1..suffix) == Some(delimiter)
                        && bytes.get(suffix) == Some(&b'"')
                    {
                        return Some(suffix + 1);
                    }
                    scan += 1;
                }
                return Some(bytes.len());
            }
            b'"' | b'\n' | b'\r' | b'\\' | b')' | b' ' | b'\t' => return None,
            _ => cursor += 1,
        }
    }
    None
}

fn c_preprocessor_folds(masked: &str) -> Vec<FoldRegion> {
    let mut stack: Vec<usize> = Vec::new();
    let mut regions = Vec::new();
    for (line_number, raw_line) in masked.split('\n').enumerate() {
        let line = raw_line.trim_start_matches([' ', '\t']);
        let Some(rest) = line.strip_prefix('#') else {
            continue;
        };
        let rest = rest.trim_start_matches([' ', '\t']);
        let word: String = rest
            .chars()
            .take_while(|character| character.is_ascii_alphabetic())
            .collect();
        match word.as_str() {
            "if" | "ifdef" | "ifndef" => stack.push(line_number),
            "endif" => {
                if let Some(open_line) = stack.pop()
                    && line_number > open_line
                    && regions.len() < MAX_FOLD_REGIONS
                {
                    regions.push(FoldRegion::new(open_line, line_number));
                }
            }
            _ => {}
        }
    }
    regions
}

// ---------------------------------------------------------------------------
// CMake
// ---------------------------------------------------------------------------

fn cmake_bracket_open(bytes: &[u8], position: usize) -> Option<(usize, usize)> {
    if bytes.get(position) != Some(&b'[') {
        return None;
    }
    let mut cursor = position + 1;
    let mut equals = 0usize;
    while bytes.get(cursor) == Some(&b'=') {
        equals += 1;
        cursor += 1;
    }
    (bytes.get(cursor) == Some(&b'[')).then_some((equals, cursor + 1))
}

fn cmake_bracket_close(bytes: &[u8], from: usize, equals: usize) -> usize {
    let mut cursor = from;
    while cursor < bytes.len() {
        if bytes[cursor] == b']'
            && bytes
                .get(cursor + 1..cursor + 1 + equals)
                .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'='))
            && bytes.get(cursor + 1 + equals) == Some(&b']')
        {
            return cursor + equals + 2;
        }
        cursor += 1;
    }
    bytes.len()
}

fn mask_cmake(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'#' => {
                if let Some((equals, content_start)) = cmake_bracket_open(bytes, index + 1) {
                    let end = cmake_bracket_close(bytes, content_start, equals);
                    blank_range(&mut mask, index, end);
                    index = end;
                } else {
                    let mut end = index + 1;
                    while end < bytes.len() && bytes[end] != b'\n' {
                        end += 1;
                    }
                    blank_range(&mut mask, index, end);
                    index = end;
                }
            }
            b'[' => {
                if let Some((equals, content_start)) = cmake_bracket_open(bytes, index) {
                    let end = cmake_bracket_close(bytes, content_start, equals);
                    blank_range(&mut mask, index, end);
                    index = end;
                } else {
                    index += 1;
                }
            }
            b'"' => mask_quoted(bytes, &mut mask, &mut index, b'"', false),
            _ => index += 1,
        }
    }
    mask
}

fn cmake_folds(text: &str) -> Vec<FoldRegion> {
    let masked = String::from_utf8(mask_cmake(text)).unwrap_or_default();
    let mut stack: Vec<(&'static str, usize)> = Vec::new();
    let mut regions = Vec::new();
    for (line_number, raw_line) in masked.split('\n').enumerate() {
        let line = raw_line.trim_start_matches([' ', '\t', '\r']);
        let name: String = line
            .chars()
            .take_while(|character| character.is_ascii_alphanumeric() || *character == '_')
            .collect();
        if name.is_empty() {
            continue;
        }
        let name = name.to_ascii_lowercase();
        let opener: Option<&'static str> = match name.as_str() {
            "if" => Some("endif"),
            "foreach" => Some("endforeach"),
            "while" => Some("endwhile"),
            "function" => Some("endfunction"),
            "macro" => Some("endmacro"),
            "block" => Some("endblock"),
            _ => None,
        };
        if let Some(expected) = opener {
            if stack.len() < MAX_FOLD_DEPTH {
                stack.push((expected, line_number));
            }
            continue;
        }
        if let Some(position) = stack
            .iter()
            .rposition(|(expected, _)| *expected == name.as_str())
        {
            let (_, open_line) = stack[position];
            stack.truncate(position);
            if line_number > open_line && regions.len() < MAX_FOLD_REGIONS {
                regions.push(FoldRegion::new(open_line, line_number));
            }
        }
    }
    regions
}

// ---------------------------------------------------------------------------
// TOML
// ---------------------------------------------------------------------------

fn mask_toml_multiline(bytes: &[u8], mask: &mut [u8], index: &mut usize, quote: u8, escapes: bool) {
    let start = *index;
    let mut cursor = start + 3;
    let delimiter = [quote, quote, quote];
    let mut end = bytes.len();
    while cursor < bytes.len() {
        if escapes && bytes[cursor] == b'\\' {
            cursor += 2;
            continue;
        }
        if bytes.get(cursor..cursor + 3) == Some(delimiter.as_slice()) {
            end = cursor + 3;
            break;
        }
        cursor += 1;
    }
    blank_range(mask, start, end);
    *index = end;
}

fn mask_toml(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut mask = bytes.to_vec();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'#' => {
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'\n' {
                    end += 1;
                }
                blank_range(&mut mask, index, end);
                index = end;
            }
            b'"' if bytes.get(index..index + 3) == Some(b"\"\"\"") => {
                mask_toml_multiline(bytes, &mut mask, &mut index, b'"', true);
            }
            b'\'' if bytes.get(index..index + 3) == Some(b"'''") => {
                mask_toml_multiline(bytes, &mut mask, &mut index, b'\'', false);
            }
            b'"' => mask_quoted(bytes, &mut mask, &mut index, b'"', true),
            b'\'' => mask_quoted(bytes, &mut mask, &mut index, b'\'', true),
            _ => index += 1,
        }
    }
    mask
}

fn toml_table_header(trimmed: &str) -> bool {
    let bytes = trimmed.as_bytes();
    if bytes.first() != Some(&b'[') {
        return false;
    }
    if trimmed.starts_with("[[") {
        if bytes.len() < 4 || !trimmed.ends_with("]]") {
            return false;
        }
        !trimmed[2..trimmed.len() - 2].contains(']')
    } else {
        if bytes.len() < 2 || !trimmed.ends_with(']') {
            return false;
        }
        !trimmed[1..trimmed.len() - 1].contains(']')
    }
}

fn toml_folds(text: &str) -> Vec<FoldRegion> {
    let masked = String::from_utf8(mask_toml(text)).unwrap_or_default();
    let lines: Vec<&str> = masked
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let Some(last_content) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return Vec::new();
    };
    let mut headers = Vec::new();
    let mut array_depth = 0isize;
    for (line_number, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if array_depth == 0 && toml_table_header(trimmed) {
            headers.push(line_number);
            continue;
        }
        for byte in trimmed.bytes() {
            match byte {
                b'[' => array_depth += 1,
                b']' => array_depth = (array_depth - 1).max(0),
                _ => {}
            }
        }
    }
    let mut regions = Vec::new();
    for (position, &header_line) in headers.iter().enumerate() {
        let end = headers
            .get(position + 1)
            .map_or(last_content, |next| next.saturating_sub(1));
        if end > header_line {
            regions.push(FoldRegion::new(header_line, end));
        }
    }
    regions.extend(collect_bracket_folds(masked.as_bytes(), b"[]{}"));
    regions
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

fn markdown_heading(line: &str) -> Option<usize> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let hashes = trimmed.bytes().take_while(|byte| *byte == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    (rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')).then_some(hashes)
}

fn markdown_fence(line: &str) -> Option<(char, usize)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len() - trimmed.len() > 3 {
        return None;
    }
    let marker = trimmed.chars().next()?;
    if marker != '`' && marker != '~' {
        return None;
    }
    let run = trimmed
        .chars()
        .take_while(|character| *character == marker)
        .count();
    (run >= 3).then_some((marker, run))
}

fn markdown_folds(text: &str) -> Vec<FoldRegion> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let Some(last_content) = lines.iter().rposition(|line| !line.trim().is_empty()) else {
        return Vec::new();
    };
    let mut regions = Vec::new();
    let mut fenced = vec![false; lines.len()];
    let mut open_fence: Option<(char, usize, usize)> = None;
    for (line_number, line) in lines.iter().enumerate() {
        if let Some((marker, run, open_line)) = open_fence {
            fenced[line_number] = true;
            if let Some((close_marker, close_run)) = markdown_fence(line)
                && close_marker == marker
                && close_run >= run
                && line
                    .trim_start_matches(' ')
                    .trim_start_matches(marker)
                    .trim()
                    .is_empty()
            {
                if line_number > open_line {
                    regions.push(FoldRegion::new(open_line, line_number));
                }
                open_fence = None;
            }
        } else if let Some((marker, run)) = markdown_fence(line) {
            open_fence = Some((marker, run, line_number));
            fenced[line_number] = true;
        }
    }
    if let Some((_, _, open_line)) = open_fence
        && last_content > open_line
    {
        regions.push(FoldRegion::new(open_line, last_content));
    }

    let headings: Vec<(usize, usize)> = lines
        .iter()
        .enumerate()
        .filter(|(line_number, _)| !fenced[*line_number])
        .filter_map(|(line_number, line)| markdown_heading(line).map(|level| (line_number, level)))
        .collect();
    for (position, &(line_number, level)) in headings.iter().enumerate() {
        let next = headings[position + 1..]
            .iter()
            .find(|(_, next_level)| *next_level <= level)
            .map(|(next_line, _)| *next_line);
        let end = next.map_or(last_content, |next_line| next_line.saturating_sub(1));
        if end > line_number {
            regions.push(FoldRegion::new(line_number, end));
        }
    }
    regions
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regions(language: Language, text: &str) -> Vec<(usize, usize)> {
        compute_fold_regions(language, text)
            .into_iter()
            .map(|region| (region.start_line, region.end_line))
            .collect()
    }

    #[test]
    fn typescript_folds_nested_brace_blocks() {
        let source = "function outer() {\n  if (true) {\n    return 1;\n  }\n  return 2;\n}\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(0, 5), (1, 3)]);
    }

    #[test]
    fn js_folds_arrays_objects_arrows_and_classes() {
        let source = "class Store {\n  items = [\n    1,\n    2,\n  ];\n  load = () => {\n    return this.items;\n  };\n}\n";
        assert_eq!(
            regions(Language::TypeScript, source),
            vec![(0, 8), (1, 4), (5, 7)]
        );
    }

    #[test]
    fn comments_and_strings_never_open_or_close_blocks() {
        let source = "const text = \"{ not a block }\";\nconst url = 'http://example.test/{';\n// {\nconst block = /* { */ {\n  value: 1,\n}; // }\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(3, 5)]);
    }

    #[test]
    fn escaped_quotes_and_multiline_block_comments_are_masked() {
        let source = "const quote = \"\\\"{\";\n/* {\n   } */\nconst after = {\n  ok: true,\n};\n";
        assert_eq!(regions(Language::JavaScript, source), vec![(3, 5)]);
    }

    #[test]
    fn template_literals_and_nested_expressions_are_balanced() {
        let source = "const s = `outside ${`inner ${ { a: 1 } }`} end`;\nconst multi = `\n  {\n    \"brace\": \"}\",\n  }\n`;\nconst after = () => {\n  return 1;\n};\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(6, 8)]);
    }

    #[test]
    fn unterminated_strings_do_not_swallow_the_rest_of_the_file() {
        let source = "const broken = \"unterminated\nconst after = () => {\n  return 1;\n};\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(1, 3)]);
    }

    #[test]
    fn regex_literals_with_braces_do_not_create_folds() {
        let source = "const open = /[{]/;\nconst close = /[}]/g;\nconst quantifier = /a{1,2}/;\nfunction run() {\n  return open.test(\"{\") && close.test(\"}\") && quantifier.test(\"aa\");\n}\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(3, 5)]);
    }

    #[test]
    fn division_is_not_mistaken_for_a_regex() {
        let source = "const ratio = total / count;\nconst next = (a + b) / c;\nfunction total() {\n  return ratio + next;\n}\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(2, 4)]);
    }

    #[test]
    fn crlf_and_utf8_keep_logical_line_numbers() {
        let source = "const 名称 = \"{\";\r\nconst block = {\r\n  值: \"中文}\",\r\n};\r\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(1, 3)]);
    }

    #[test]
    fn json5_and_json_fold_objects_and_arrays() {
        let source = "{\n  \"modelVersion\": \"5.0.0\",\n  // comment with {\n  \"dependencies\": {},\n  \"items\": [\n    1,\n    2,\n  ],\n}\n";
        assert_eq!(regions(Language::Json5, source), vec![(0, 8), (4, 7)]);
        assert_eq!(
            regions(Language::Json, "{\n  \"a\": [\n    1\n  ]\n}"),
            vec![(0, 4), (1, 3)]
        );
    }

    #[test]
    fn rust_handles_nested_comments_raw_strings_and_lifetimes() {
        let source = "fn borrow<'a>(value: &'a str) -> &'a str {\n    value\n}\nconst RAW: &str = r#\" { \"quoted\" } \"#;\nfn inner() {\n    let c = '}';\n    /* outer /* nested { */ still comment } */\n}\n";
        assert_eq!(regions(Language::Rust, source), vec![(0, 2), (4, 7)]);
    }

    #[test]
    fn c_and_cpp_fold_blocks_raw_strings_and_preprocessor_conditionals() {
        let source = "#include <string>\n#if defined(FEATURE)\nconst char *raw = R\"tag( { raw } )tag\";\nint value = 1'000'000;\nvoid run() {\n    value += 1;\n}\n#endif\n";
        assert_eq!(regions(Language::Cpp, source), vec![(1, 7), (4, 6)]);
        assert_eq!(
            regions(Language::C, "#ifdef A\n/* #endif */\n#endif\n"),
            vec![(0, 2)]
        );
    }

    #[test]
    fn cmake_folds_control_flow_function_and_macro_blocks() {
        let source = "cmake_minimum_required(VERSION 3.28)\nfunction(add_native name)\n  if(ENABLE_NATIVE)\n    message(\"if(fake)\")\n  else()\n    add_library(${name} STATIC ${name}.c)\n  endif()\nendfunction()\n# if(COMMENTED)\n";
        assert_eq!(regions(Language::CMake, source), vec![(1, 7), (2, 6)]);
    }

    #[test]
    fn toml_folds_tables_and_multiline_arrays() {
        let source = "[package]\nname = \"demo\"\nversion = \"1.0.0\"\n\n[dependencies]\nserde = \"1\"\nfeatures = [\n  \"derive\",\n]\n";
        assert_eq!(
            regions(Language::Toml, source),
            vec![(0, 3), (4, 8), (6, 8)]
        );
    }

    #[test]
    fn markdown_folds_heading_sections_and_fenced_code() {
        let source = "# Title\n\nIntro\n\n## Section\n\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n## Second\n\nText\n";
        assert_eq!(
            regions(Language::Markdown, source),
            vec![(0, 14), (4, 11), (6, 10), (12, 14)]
        );
    }

    #[test]
    fn markdown_ignores_headings_inside_fences() {
        let source = "# Real\n```md\n# Fake\n```\nText\n";
        assert_eq!(regions(Language::Markdown, source), vec![(0, 4), (1, 3)]);
    }

    #[test]
    fn empty_single_line_and_plain_text_have_no_folds() {
        assert!(compute_fold_regions(Language::TypeScript, "").is_empty());
        assert!(compute_fold_regions(Language::TypeScript, "const one = { a: 1 };").is_empty());
        assert!(compute_fold_regions(Language::Text, "{\n}\n").is_empty());
    }

    #[test]
    fn oversized_sources_are_not_scanned() {
        let mut source = "function big() {\n".to_owned();
        source.push_str(&"  // filler\n".repeat(MAX_FOLD_SOURCE_BYTES / 12 + 1));
        source.push_str("}\n");
        assert!(source.len() > MAX_FOLD_SOURCE_BYTES);
        assert!(compute_fold_regions(Language::TypeScript, &source).is_empty());
    }

    #[test]
    fn region_count_is_bounded_and_sorted() {
        let mut source = String::new();
        for index in 0..(MAX_FOLD_REGIONS + 100) {
            source.push_str(&format!("function f{index}() {{\n  return {index};\n}}\n"));
        }
        let computed = compute_fold_regions(Language::TypeScript, &source);
        assert_eq!(computed.len(), MAX_FOLD_REGIONS);
        assert!(
            computed
                .windows(2)
                .all(|pair| pair[0].start_line < pair[1].start_line)
        );
    }

    #[test]
    fn widest_region_wins_when_two_blocks_start_on_the_same_line() {
        let source = "const x = { a: {\n  b: 1,\n} };\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(0, 2)]);
    }

    #[test]
    fn unmatched_closing_brackets_do_not_break_following_blocks() {
        let source = "}\nfunction ok() {\n  return 1;\n}\n";
        assert_eq!(regions(Language::TypeScript, source), vec![(1, 3)]);
    }

    #[test]
    fn fold_state_tracks_toggles_containment_and_all_operations() {
        let source = "function outer() {\n  if (true) {\n    return 1;\n  }\n  return 2;\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);
        assert_eq!(state.ranges().len(), 2);
        assert_eq!(state.collapsed_count(), 0);

        assert!(state.toggle(0));
        assert_eq!(state.ranges()[0].hidden_line_count(), 5);
        assert!(!state.toggle(99));

        assert!(state.toggle_at_line(2));
        assert!(
            !state.ranges()[0].collapsed,
            "a collapsed enclosing block unfolds first"
        );
        assert!(!state.ranges()[1].collapsed);
        assert!(state.toggle_at_line(2));
        assert!(state.ranges()[1].collapsed);
        assert!(!state.ranges()[0].collapsed);
        assert!(state.toggle_at_line(1));
        assert!(!state.ranges()[1].collapsed);
        assert!(state.toggle_at_line(4));
        assert!(state.ranges()[0].collapsed);
        assert!(state.toggle_at_line(4));
        assert!(!state.ranges()[0].collapsed);
        assert!(!state.toggle_at_line(99));

        assert!(state.toggle(1));
        assert_eq!(state.expand_all(), 1);
        assert_eq!(state.collapsed_count(), 0);
        assert_eq!(state.expand_all(), 0);

        assert_eq!(state.collapse_all(), 1);
        assert!(state.ranges()[0].collapsed);
        assert!(!state.ranges()[1].collapsed);
        assert_eq!(state.collapse_all(), 0);
    }

    #[test]
    fn fold_and_unfold_at_line_target_the_innermost_region() {
        let source = "function outer() {\n  if (true) {\n    return 1;\n  }\n  return 2;\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);

        assert!(!state.unfold_at_line(2), "nothing is collapsed yet");
        assert!(state.fold_at_line(2));
        assert!(state.ranges()[1].collapsed);
        assert!(!state.ranges()[0].collapsed);
        assert!(
            !state.fold_at_line(2),
            "an already collapsed block is unchanged"
        );

        assert!(state.unfold_at_line(2));
        assert!(!state.ranges()[1].collapsed);
        assert!(!state.unfold_at_line(2));

        assert!(state.fold_at_line(4));
        assert!(state.ranges()[0].collapsed);
        assert!(!state.ranges()[1].collapsed);
        assert!(
            state.unfold_at_line(2),
            "line 2 belongs to the collapsed outer block"
        );
        assert!(!state.ranges()[0].collapsed);
        assert!(
            !state.fold_at_line(99),
            "a line outside every region has no fold"
        );
        assert!(!state.unfold_at_line(99));
    }

    #[test]
    fn refresh_preserves_collapsed_headers_when_lines_shift() {
        let source = "function alpha() {\n  return 1;\n}\n\nfunction beta() {\n  return 2;\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);
        assert!(state.toggle(4));
        assert!(state.ranges()[1].collapsed);

        let shifted = format!("// header comment\n\n{source}");
        state.refresh(Language::TypeScript, &shifted);
        assert_eq!(state.ranges().len(), 2);
        assert!(!state.ranges()[0].collapsed);
        assert!(state.ranges()[1].collapsed);
        assert_eq!(
            state.ranges()[1],
            FoldRange::new(6, 8, true),
            "beta's block moved down two lines and must stay collapsed"
        );
    }

    #[test]
    fn refresh_preserves_collapsed_state_after_editing_the_header() {
        let source = "function alpha() {\n  return 1;\n}\nfunction beta() {\n  return 2;\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);
        assert!(state.toggle(0));
        assert!(state.ranges()[0].collapsed);

        let edited = source.replace("alpha", "renamed");
        state.refresh(Language::TypeScript, &edited);
        assert!(state.ranges()[0].collapsed);
        assert!(!state.ranges()[1].collapsed);
    }

    #[test]
    fn refresh_keeps_matching_duplicate_headers_paired_by_position() {
        let source = "if (flag) {\n  first();\n}\nif (flag) {\n  second();\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);
        assert!(state.toggle(3));
        let shifted = format!("\n\n{source}");
        state.refresh(Language::TypeScript, &shifted);
        assert_eq!(state.ranges().len(), 2);
        assert!(!state.ranges()[0].collapsed);
        assert!(state.ranges()[1].collapsed);
        assert_eq!(state.ranges()[1].start_line, 5);
    }

    #[test]
    fn refresh_expands_regions_that_disappear() {
        let source = "function alpha() {\n  return 1;\n}\n";
        let mut state = FoldState::compute(Language::TypeScript, source);
        assert!(state.toggle(0));
        state.refresh(Language::TypeScript, "const flat = 1;\n");
        assert!(state.ranges().is_empty());
        assert_eq!(state.collapsed_count(), 0);
    }
}
