use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEditOperation {
    pub text: String,
    pub selection_anchor: usize,
    pub selection_focus: usize,
    pub secondary_selections: Vec<TextSelectionRange>,
    pub changed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineClipboard {
    pub text: String,
    pub deletion: TextEditOperation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSelectionRange {
    pub anchor: usize,
    pub focus: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextCase {
    Upper,
    Lower,
    Title,
    Camel,
    Pascal,
    Snake,
    Kebab,
    Constant,
}

impl TextEditOperation {
    fn unchanged(text: &str, anchor: usize, focus: usize) -> Self {
        Self {
            text: text.to_owned(),
            selection_anchor: clamp_boundary(text, anchor),
            selection_focus: clamp_boundary(text, focus),
            secondary_selections: Vec::new(),
            changed: false,
        }
    }

    fn changed(text: String, selection_anchor: usize, selection_focus: usize) -> Self {
        let selection_anchor = clamp_boundary(&text, selection_anchor);
        let selection_focus = clamp_boundary(&text, selection_focus);
        Self {
            text,
            selection_anchor,
            selection_focus,
            secondary_selections: Vec::new(),
            changed: true,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct LineSpan {
    start: usize,
    content_end: usize,
    end: usize,
}

#[derive(Clone, Copy, Debug)]
struct BoundaryEdit {
    at: usize,
    removed: usize,
    inserted: usize,
}

#[derive(Clone, Copy, Debug)]
struct LineRecord<'a> {
    content: &'a str,
    eol: &'a str,
}

pub fn toggle_line_comment(
    text: &str,
    anchor: usize,
    focus: usize,
    marker: &str,
) -> TextEditOperation {
    if marker.is_empty() {
        return TextEditOperation::unchanged(text, anchor, focus);
    }
    let (anchor, focus) = ordered_range(text, anchor, focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, anchor, focus);
    let mut non_blank = false;
    let mut all_commented = true;
    for line in &lines[first..=last] {
        let content = line_content(text, *line);
        let indent = leading_whitespace_len(content);
        let rest = &content[indent..];
        if !rest.trim().is_empty() {
            non_blank = true;
            all_commented &= rest.starts_with(marker);
        }
    }
    all_commented &= non_blank;

    let mut edits = Vec::new();
    for line in &lines[first..=last] {
        let content = line_content(text, *line);
        let indent = leading_whitespace_len(content);
        let at = line.start + indent;
        let rest = &content[indent..];
        if all_commented {
            if let Some(after) = rest.strip_prefix(marker) {
                let removed = marker.len() + usize::from(after.starts_with(' '));
                if removed > 0 {
                    edits.push(BoundaryEdit {
                        at,
                        removed,
                        inserted: 0,
                    });
                }
            }
        } else {
            let inserted = marker.len() + usize::from(!rest.is_empty());
            edits.push(BoundaryEdit {
                at,
                removed: 0,
                inserted,
            });
        }
    }
    if edits.is_empty() {
        return TextEditOperation::unchanged(text, anchor, focus);
    }
    apply_boundary_edits(text, &edits, anchor, focus, marker)
}

pub fn toggle_block_comment(
    text: &str,
    anchor: usize,
    focus: usize,
    start_marker: &str,
    end_marker: &str,
    nested: bool,
) -> TextEditOperation {
    if start_marker.is_empty() || end_marker.is_empty() || start_marker == end_marker {
        return TextEditOperation::unchanged(text, anchor, focus);
    }
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let start = raw_anchor.min(raw_focus);
    let end = raw_anchor.max(raw_focus);
    if start < end {
        let selected = &text[start..end];
        let directly_wrapped = selected.len() >= start_marker.len() + end_marker.len()
            && selected.starts_with(start_marker)
            && selected.ends_with(end_marker);
        let removals = if directly_wrapped {
            vec![
                BoundaryEdit {
                    at: start,
                    removed: start_marker.len(),
                    inserted: 0,
                },
                BoundaryEdit {
                    at: end - end_marker.len(),
                    removed: end_marker.len(),
                    inserted: 0,
                },
            ]
        } else if let Some((open, close)) =
            enclosing_block_comment_span(text, start, start_marker, end_marker, nested)
                .filter(|(_, close)| end <= close + end_marker.len())
        {
            vec![
                BoundaryEdit {
                    at: open,
                    removed: start_marker.len(),
                    inserted: 0,
                },
                BoundaryEdit {
                    at: close,
                    removed: end_marker.len(),
                    inserted: 0,
                },
            ]
        } else {
            let mut next =
                String::with_capacity(text.len() + start_marker.len() + end_marker.len());
            next.push_str(&text[..start]);
            next.push_str(start_marker);
            next.push_str(selected);
            next.push_str(end_marker);
            next.push_str(&text[end..]);
            return TextEditOperation::changed(
                next,
                raw_anchor + start_marker.len(),
                raw_focus + start_marker.len(),
            );
        };
        return apply_block_comment_removals(text, &removals, raw_anchor, raw_focus);
    }
    if let Some((open, close)) =
        enclosing_block_comment_span(text, raw_focus, start_marker, end_marker, nested)
    {
        let removals = [
            BoundaryEdit {
                at: open,
                removed: start_marker.len(),
                inserted: 0,
            },
            BoundaryEdit {
                at: close,
                removed: end_marker.len(),
                inserted: 0,
            },
        ];
        return apply_block_comment_removals(text, &removals, raw_anchor, raw_focus);
    }
    let mut next = String::with_capacity(text.len() + start_marker.len() + end_marker.len());
    next.push_str(&text[..raw_focus]);
    next.push_str(start_marker);
    next.push_str(end_marker);
    next.push_str(&text[raw_focus..]);
    let caret = raw_focus + start_marker.len();
    TextEditOperation::changed(next, caret, caret)
}

pub fn duplicate_lines(text: &str, anchor: usize, focus: usize, above: bool) -> TextEditOperation {
    let (anchor, focus) = ordered_range(text, anchor, focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, anchor, focus);
    let block_start = lines[first].start;
    let block_end = lines[last].end;
    let block_body_end = lines[last].content_end;
    let body = &text[block_start..block_body_end];
    let trailing = &text[block_body_end..block_end];
    let eol = document_eol(text, &lines);
    let (insert_at, inserted, clone_start) = if above {
        (block_start, format!("{body}{eol}"), block_start)
    } else if !trailing.is_empty() {
        (block_end, format!("{body}{trailing}"), block_end)
    } else {
        (block_end, format!("{eol}{body}"), block_end + eol.len())
    };
    let mut next = String::with_capacity(text.len() + inserted.len());
    next.push_str(&text[..insert_at]);
    next.push_str(&inserted);
    next.push_str(&text[insert_at..]);
    let block_len = block_end - block_start;
    let anchor = clone_start + anchor.saturating_sub(block_start).min(block_len);
    let focus = clone_start + focus.saturating_sub(block_start).min(block_len);
    TextEditOperation::changed(next, anchor, focus)
}

pub fn move_lines(text: &str, anchor: usize, focus: usize, up: bool) -> TextEditOperation {
    let (anchor, focus) = ordered_range(text, anchor, focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, anchor, focus);
    if up && first == 0 {
        return TextEditOperation::unchanged(text, anchor, focus);
    }
    if !up && last + 1 >= lines.len() {
        return TextEditOperation::unchanged(text, anchor, focus);
    }

    let block_start = lines[first].start;
    let block_end = lines[last].end;
    let (region_first, region_last, order, selected_slot) = if up {
        let previous = first - 1;
        let mut order = Vec::with_capacity(last - first + 2);
        order.extend(first..=last);
        order.push(previous);
        (previous, last, order, 0)
    } else {
        let next = last + 1;
        let mut order = Vec::with_capacity(last - first + 2);
        order.push(next);
        order.extend(first..=last);
        (first, next, order, 1)
    };
    let records = (region_first..=region_last)
        .map(|index| LineRecord {
            content: line_content(text, lines[index]),
            eol: line_eol(text, lines[index]),
        })
        .collect::<Vec<_>>();
    let reordered = order
        .iter()
        .map(|index| records[*index - region_first])
        .collect::<Vec<_>>();
    let final_has_eol = !records.last().is_some_and(|line| line.eol.is_empty());
    let eol = document_eol(text, &lines);
    let replacement = render_records(&reordered, final_has_eol, eol);
    let selected_start = if selected_slot == 0 {
        0
    } else {
        rendered_record_len(reordered[0], true, eol)
    };
    let region_start = lines[region_first].start;
    let region_end = lines[region_last].end;
    let mut next = String::with_capacity(text.len() + replacement.len());
    next.push_str(&text[..region_start]);
    next.push_str(&replacement);
    next.push_str(&text[region_end..]);
    let new_block_start = region_start + selected_start;
    let block_len = block_end - block_start;
    let anchor = new_block_start + anchor.saturating_sub(block_start).min(block_len);
    let focus = new_block_start + focus.saturating_sub(block_start).min(block_len);
    TextEditOperation::changed(next, anchor, focus)
}

pub fn indent_lines(
    text: &str,
    anchor: usize,
    focus: usize,
    tab_width: usize,
    use_tabs: bool,
) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, raw_anchor, raw_focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, start, end);
    let unit = if use_tabs {
        "\t".to_owned()
    } else {
        " ".repeat(tab_width.max(1))
    };
    let edits = (first..=last)
        .filter_map(|index| {
            let content = line_content(text, lines[index]);
            content
                .bytes()
                .any(|byte| !matches!(byte, b' ' | b'\t'))
                .then_some(BoundaryEdit {
                    at: lines[index].start,
                    removed: 0,
                    inserted: unit.len(),
                })
        })
        .collect::<Vec<_>>();
    if edits.is_empty() {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    apply_indentation_edits(text, &edits, &unit, raw_anchor, raw_focus)
}

pub fn outdent_lines(
    text: &str,
    anchor: usize,
    focus: usize,
    tab_width: usize,
) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, raw_anchor, raw_focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, start, end);
    let tab_width = tab_width.max(1);
    let edits = (first..=last)
        .filter_map(|index| {
            let removed = outdent_removal_len(line_content(text, lines[index]), tab_width);
            (removed > 0).then_some(BoundaryEdit {
                at: lines[index].start,
                removed,
                inserted: 0,
            })
        })
        .collect::<Vec<_>>();
    if edits.is_empty() {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    apply_indentation_edits(text, &edits, "", raw_anchor, raw_focus)
}

pub fn join_lines(text: &str, anchor: usize, focus: usize) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, raw_anchor, raw_focus);
    let lines = text_lines(text);
    let first = line_index_at(&lines, start);
    let end_line = line_index_at(&lines, end);
    let last = if start == end || first == end_line {
        if first + 1 >= lines.len() {
            return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
        }
        first + 1
    } else {
        end_line
    };

    let region_start = lines[first].start;
    let region_end = lines[last].end;
    let final_eol = line_eol(text, lines[last]);
    let mut joined = String::from(line_content(text, lines[first]));
    let mut join_caret = joined.len();
    for line in &lines[first + 1..=last] {
        let content = line_content(text, *line);
        let piece = &content[leading_whitespace_len(content)..];
        if piece.is_empty() {
            join_caret = joined.len();
            continue;
        }
        let mut needs_space = !joined.is_empty();
        if needs_space && joined.chars().next_back().is_some_and(char::is_whitespace) {
            while joined.chars().next_back().is_some_and(char::is_whitespace) {
                joined.pop();
            }
            joined.push(' ');
            needs_space = false;
        }
        let piece_start = joined.len() + usize::from(needs_space);
        if needs_space {
            joined.push(' ');
        }
        joined.push_str(piece);
        join_caret = piece_start;
    }

    let joined_len = joined.len();
    let mut next = String::with_capacity(
        text.len() - (region_end - region_start) + joined_len + final_eol.len(),
    );
    next.push_str(&text[..region_start]);
    next.push_str(&joined);
    next.push_str(final_eol);
    next.push_str(&text[region_end..]);

    let (selection_anchor, selection_focus) = if start == end {
        let caret = region_start + join_caret;
        (caret, caret)
    } else if first == end_line {
        let map = |position: usize| {
            region_start
                + position
                    .saturating_sub(region_start)
                    .min(lines[first].content_end - region_start)
                    .min(joined_len)
        };
        (map(raw_anchor), map(raw_focus))
    } else {
        let mapped_start = region_start + (start - region_start).min(joined_len);
        let mapped_end =
            region_start + joined_len.saturating_sub(lines[last].content_end.saturating_sub(end));
        if raw_anchor <= raw_focus {
            (mapped_start, mapped_end)
        } else {
            (mapped_end, mapped_start)
        }
    };
    TextEditOperation::changed(next, selection_anchor, selection_focus)
}

pub fn insert_line(text: &str, focus: usize, above: bool) -> TextEditOperation {
    let focus = clamp_boundary(text, focus);
    let lines = text_lines(text);
    let line = lines[line_index_at(&lines, focus)];
    let content = line_content(text, line);
    let indent = &content[..leading_whitespace_len(content)];
    let trailing = line_eol(text, line);
    let eol = document_eol(text, &lines);
    let (at, inserted, caret) = if above {
        (
            line.start,
            format!("{indent}{eol}"),
            line.start + indent.len(),
        )
    } else if !trailing.is_empty() {
        (line.end, format!("{indent}{eol}"), line.end + indent.len())
    } else {
        (
            line.end,
            format!("{eol}{indent}"),
            line.end + eol.len() + indent.len(),
        )
    };
    let mut next = String::with_capacity(text.len() + inserted.len());
    next.push_str(&text[..at]);
    next.push_str(&inserted);
    next.push_str(&text[at..]);
    TextEditOperation::changed(next, caret, caret)
}

pub fn delete_lines(text: &str, anchor: usize, focus: usize) -> TextEditOperation {
    let (anchor, focus) = ordered_range(text, anchor, focus);
    let lines = text_lines(text);
    let (first, last) = selected_lines(&lines, anchor, focus);
    let block_start = lines[first].start;
    let block_end = lines[last].end;
    let (start, end) = if first == last
        && lines[last].end == lines[last].start
        && block_start == text.len()
        && first > 0
    {
        (lines[first - 1].content_end, text.len())
    } else {
        (block_start, block_end)
    };
    if start == end {
        return TextEditOperation::unchanged(text, anchor, focus);
    }
    let mut next = String::with_capacity(text.len() - (end - start));
    next.push_str(&text[..start]);
    next.push_str(&text[end..]);
    let caret = start.min(next.len());
    TextEditOperation::changed(next, caret, caret)
}

pub fn line_clipboard(text: &str, focus: usize) -> Option<LineClipboard> {
    if text.is_empty() {
        return None;
    }
    let focus = clamp_boundary(text, focus);
    let lines = text_lines(text);
    let index = line_index_at(&lines, focus);
    let line = lines[index];
    let eol = line_eol(text, line);
    let clipboard = if line.end > line.start {
        text[line.start..line.end].to_owned()
    } else {
        document_eol(text, &lines).to_owned()
    };
    let (delete_start, delete_end) = if line.end > line.start && !eol.is_empty() {
        (line.start, line.end)
    } else if line.end > line.start {
        (
            index
                .checked_sub(1)
                .map_or(line.start, |previous| lines[previous].content_end),
            line.end,
        )
    } else if line.start > 0 {
        (
            index
                .checked_sub(1)
                .map_or(line.start, |previous| lines[previous].content_end),
            line.start,
        )
    } else {
        return None;
    };
    let mut next = String::with_capacity(text.len() - (delete_end - delete_start));
    next.push_str(&text[..delete_start]);
    next.push_str(&text[delete_end..]);
    let caret = clamp_boundary(&next, delete_start);
    Some(LineClipboard {
        text: clipboard,
        deletion: TextEditOperation::changed(next, caret, caret),
    })
}

pub fn auto_indent_pasted_text(
    document: &str,
    position: usize,
    pasted: &str,
    tab_width: usize,
) -> Option<String> {
    if !pasted.contains(['\n', '\r']) {
        return None;
    }
    let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
    if !normalized.contains('\n') {
        return None;
    }
    let position = clamp_boundary(document, position);
    let line_start = document[..position]
        .rfind('\n')
        .map_or(0, |index| index + 1);
    let prefix = &document[line_start..position];
    let line_end = document[position..]
        .find('\n')
        .map_or(document.len(), |index| position + index);
    let suffix = document[position..line_end]
        .strip_suffix('\r')
        .unwrap_or(&document[position..line_end]);
    let line = &document[line_start..line_end];
    let line = line.strip_suffix('\r').unwrap_or(line);
    let target_indent = &line[..leading_whitespace_len(line)];
    let prefix_is_indentation = prefix.bytes().all(|byte| matches!(byte, b' ' | b'\t'));
    let first_line_indent = if prefix_is_indentation {
        &target_indent[prefix.len()..]
    } else {
        ""
    };
    let tab_width = tab_width.max(1);
    let lines = normalized.split('\n').collect::<Vec<_>>();
    let common_indent = lines
        .iter()
        .filter(|line| !line.bytes().all(|byte| matches!(byte, b' ' | b'\t')))
        .map(|line| leading_indentation_columns(line, tab_width))
        .min()
        .unwrap_or(0);
    let mut adjusted = String::with_capacity(normalized.len() + target_indent.len() * lines.len());
    for (index, line) in lines.iter().enumerate() {
        let stripped = strip_indentation_columns(line, common_indent, tab_width);
        if index == 0 {
            adjusted.push_str(first_line_indent);
        } else {
            adjusted.push('\n');
            if !stripped.is_empty() && !stripped.bytes().all(|byte| matches!(byte, b' ' | b'\t')) {
                adjusted.push_str(target_indent);
            }
        }
        adjusted.push_str(&stripped);
    }
    if normalized.ends_with('\n') && suffix.bytes().any(|byte| !matches!(byte, b' ' | b'\t')) {
        adjusted.push_str(if prefix_is_indentation {
            prefix
        } else {
            target_indent
        });
    }
    Some(adjusted)
}

pub fn auto_indent_multi_paste(
    text: &str,
    selections: &[TextSelectionRange],
    pasted: &str,
    tab_width: usize,
) -> Option<TextEditOperation> {
    if selections.len() < 2 {
        return None;
    }
    let normalized = pasted.replace("\r\n", "\n").replace('\r', "\n");
    if !normalized.contains('\n') {
        return None;
    }
    if normalized.split('\n').count() == selections.len() {
        return None;
    }

    let mut targets = Vec::with_capacity(selections.len());
    for selection in selections {
        let anchor = clamp_boundary(text, selection.anchor);
        let focus = clamp_boundary(text, selection.focus);
        let start = anchor.min(focus);
        let end = anchor.max(focus);
        let replacement = auto_indent_pasted_text(text, start, &normalized, tab_width)?;
        targets.push((start, end, replacement));
    }

    let mut order = (0..targets.len()).collect::<Vec<_>>();
    order.sort_by_key(|index| targets[*index].0);
    for pair in order.windows(2) {
        let previous = &targets[pair[0]];
        let next = &targets[pair[1]];
        if next.0 < previous.1 || next.0 == previous.0 {
            return None;
        }
    }

    let mut new_positions = vec![0; targets.len()];
    let mut delta = 0isize;
    for &index in &order {
        let (start, end, replacement) = &targets[index];
        let position = (*start as isize + delta).max(0) as usize + replacement.len();
        new_positions[index] = position;
        delta += replacement.len() as isize - (*end - *start) as isize;
    }

    let mut next = text.to_owned();
    for index in order.into_iter().rev() {
        let (start, end, replacement) = &targets[index];
        next.replace_range(*start..*end, replacement);
    }
    let primary = new_positions[0];
    let mut operation = TextEditOperation::changed(next, primary, primary);
    operation.secondary_selections = new_positions
        .into_iter()
        .skip(1)
        .map(|position| TextSelectionRange {
            anchor: position,
            focus: position,
        })
        .collect();
    Some(operation)
}

pub fn transform_case(
    text: &str,
    anchor: usize,
    focus: usize,
    case: TextCase,
) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    if raw_anchor == raw_focus {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let reversed = raw_anchor > raw_focus;
    let start = raw_anchor.min(raw_focus);
    let end = raw_anchor.max(raw_focus);
    let selected = &text[start..end];
    let Some(replacement) = transform_case_text(selected, case) else {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    };
    if replacement == selected {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let mut next = String::with_capacity(text.len() - (end - start) + replacement.len());
    next.push_str(&text[..start]);
    next.push_str(&replacement);
    next.push_str(&text[end..]);
    let new_end = start + replacement.len();
    let (selection_anchor, selection_focus) = if reversed {
        (new_end, start)
    } else {
        (start, new_end)
    };
    TextEditOperation::changed(next, selection_anchor, selection_focus)
}

fn transform_case_text(selected: &str, case: TextCase) -> Option<String> {
    match case {
        TextCase::Upper => selected.to_uppercase(),
        TextCase::Lower => selected.to_lowercase(),
        TextCase::Title => title_case(selected),
        TextCase::Camel
        | TextCase::Pascal
        | TextCase::Snake
        | TextCase::Kebab
        | TextCase::Constant => return transform_named_case(selected, case),
    }
    .into()
}

pub fn transform_case_selections(
    text: &str,
    selections: &[TextSelectionRange],
    case: TextCase,
) -> TextEditOperation {
    let Some(primary) = selections.first() else {
        return TextEditOperation::unchanged(text, 0, 0);
    };
    let primary_anchor = clamp_boundary(text, primary.anchor);
    let primary_focus = clamp_boundary(text, primary.focus);
    let normalized = selections
        .iter()
        .map(|selection| {
            let anchor = clamp_boundary(text, selection.anchor);
            let focus = clamp_boundary(text, selection.focus);
            (anchor, focus, anchor.min(focus), anchor.max(focus))
        })
        .collect::<Vec<_>>();
    let mut ordered = normalized
        .iter()
        .map(|(_, _, start, end)| (*start, *end))
        .collect::<Vec<_>>();
    ordered.sort_unstable();
    if ordered.windows(2).any(|pair| pair[1].0 < pair[0].1) {
        return TextEditOperation::unchanged(text, primary_anchor, primary_focus);
    }

    let replacements = normalized
        .iter()
        .map(|(_, _, start, end)| {
            let selected = &text[*start..*end];
            transform_case_text(selected, case).filter(|replacement| replacement != selected)
        })
        .collect::<Vec<_>>();
    let mut edit_indices = replacements
        .iter()
        .enumerate()
        .filter_map(|(index, replacement)| replacement.as_ref().map(|_| index))
        .collect::<Vec<_>>();
    if edit_indices.is_empty() {
        return TextEditOperation::unchanged(text, primary_anchor, primary_focus);
    }
    edit_indices.sort_unstable_by_key(|index| normalized[*index].2);

    struct AppliedEdit {
        original_index: usize,
        original_end: usize,
        new_start: usize,
        new_end: usize,
    }

    let mut next = String::new();
    let mut source_cursor = 0;
    let mut applied = Vec::with_capacity(edit_indices.len());
    for index in edit_indices {
        let (_, _, start, end) = normalized[index];
        let replacement = replacements[index].as_deref().unwrap_or_default();
        next.push_str(&text[source_cursor..start]);
        let new_start = next.len();
        next.push_str(replacement);
        applied.push(AppliedEdit {
            original_index: index,
            original_end: end,
            new_start,
            new_end: next.len(),
        });
        source_cursor = end;
    }
    next.push_str(&text[source_cursor..]);

    let shift_position = |position: usize| {
        let mut shifted = position;
        for edit in &applied {
            if edit.original_end > position {
                break;
            }
            let (_, _, start, end) = normalized[edit.original_index];
            shifted = shifted - (end - start) + (edit.new_end - edit.new_start);
        }
        shifted
    };
    let mapped = normalized
        .iter()
        .enumerate()
        .map(|(index, (anchor, focus, _, _))| {
            if let Some(edit) = applied.iter().find(|edit| edit.original_index == index) {
                if anchor > focus {
                    TextSelectionRange {
                        anchor: edit.new_end,
                        focus: edit.new_start,
                    }
                } else {
                    TextSelectionRange {
                        anchor: edit.new_start,
                        focus: edit.new_end,
                    }
                }
            } else {
                TextSelectionRange {
                    anchor: shift_position(*anchor),
                    focus: shift_position(*focus),
                }
            }
        })
        .collect::<Vec<_>>();
    let mut operation = TextEditOperation::changed(next, mapped[0].anchor, mapped[0].focus);
    operation.secondary_selections = mapped.into_iter().skip(1).collect();
    operation
}

pub fn replace_selection(
    text: &str,
    anchor: usize,
    focus: usize,
    replacement: &str,
) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let start = raw_anchor.min(raw_focus);
    let end = raw_anchor.max(raw_focus);
    let selected = &text[start..end];
    if selected == replacement {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let mut next = String::with_capacity(text.len() - selected.len() + replacement.len());
    next.push_str(&text[..start]);
    next.push_str(replacement);
    next.push_str(&text[end..]);
    let new_end = start + replacement.len();
    TextEditOperation::changed(next, start, new_end)
}

pub fn trim_trailing_whitespace(text: &str, anchor: usize, focus: usize) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let lines = text_lines(text);
    let mut edits = Vec::new();
    for line in lines {
        let content = line_content(text, line);
        let trimmed = content.trim_end_matches([' ', '\t']);
        let removed = content.len() - trimmed.len();
        if removed > 0 {
            edits.push(BoundaryEdit {
                at: line.start + trimmed.len(),
                removed,
                inserted: 0,
            });
        }
    }
    if edits.is_empty() {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let removed = edits.iter().map(|edit| edit.removed).sum::<usize>();
    let mut next = String::with_capacity(text.len() - removed);
    let mut cursor = 0;
    for edit in &edits {
        next.push_str(&text[cursor..edit.at]);
        cursor = edit.at + edit.removed;
    }
    next.push_str(&text[cursor..]);
    let selection_anchor = map_boundary_position(raw_anchor, &edits);
    let selection_focus = map_boundary_position(raw_focus, &edits);
    TextEditOperation::changed(next, selection_anchor, selection_focus)
}

pub fn sort_lines(text: &str, anchor: usize, focus: usize, descending: bool) -> TextEditOperation {
    let raw_anchor = clamp_boundary(text, anchor);
    let raw_focus = clamp_boundary(text, focus);
    let lines = text_lines(text);
    let (first, mut last) = if raw_anchor == raw_focus {
        (0, lines.len().saturating_sub(1))
    } else {
        let (ordered_anchor, ordered_focus) = ordered_range(text, raw_anchor, raw_focus);
        selected_lines(&lines, ordered_anchor, ordered_focus)
    };
    if last > first
        && lines[last].start == lines[last].content_end
        && lines[last].end == text.len()
        && text.ends_with('\n')
    {
        last -= 1;
    }
    if last <= first || last >= lines.len() {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let original = (first..=last)
        .map(|index| line_content(text, lines[index]))
        .collect::<Vec<_>>();
    let mut sorted = original.clone();
    sorted.sort_by(|left, right| {
        if descending {
            right.cmp(left)
        } else {
            left.cmp(right)
        }
    });
    if sorted == original {
        return TextEditOperation::unchanged(text, raw_anchor, raw_focus);
    }
    let region_start = lines[first].start;
    let region_end = lines[last].end;
    let mut replacement = String::with_capacity(region_end - region_start);
    let mut new_line_starts = Vec::with_capacity(sorted.len());
    for (offset, content) in sorted.iter().enumerate() {
        let line = lines[first + offset];
        new_line_starts.push(region_start + replacement.len());
        replacement.push_str(content);
        replacement.push_str(line_eol(text, line));
    }
    let mut next =
        String::with_capacity(text.len() - (region_end - region_start) + replacement.len());
    next.push_str(&text[..region_start]);
    next.push_str(&replacement);
    next.push_str(&text[region_end..]);
    let delta = replacement.len() as isize - (region_end - region_start) as isize;
    let map_position = |position: usize| -> usize {
        let position = clamp_boundary(text, position);
        if position < region_start {
            return position;
        }
        if position >= region_end {
            return shifted(position, delta);
        }
        let line_index = line_index_at(&lines, position);
        if line_index < first || line_index > last {
            return shifted(position, delta);
        }
        let sorted_content = sorted[line_index - first];
        let offset = position
            .saturating_sub(lines[line_index].start)
            .min(sorted_content.len());
        let offset = clamp_boundary(sorted_content, offset);
        new_line_starts[line_index - first] + offset
    };
    let selection_anchor = map_position(raw_anchor);
    let selection_focus = map_position(raw_focus);
    TextEditOperation::changed(next, selection_anchor, selection_focus)
}

pub fn expand_selection(text: &str, anchor: usize, focus: usize) -> Option<TextSelectionRange> {
    if text.is_empty() {
        return None;
    }
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, anchor, focus);
    selection_candidates(text, start, end, focus)
        .into_iter()
        .filter(|range| range.start <= start && range.end >= end)
        .filter(|range| range.start != start || range.end != end)
        .min_by_key(|range| (range.end - range.start, range.start))
        .map(|range| oriented_selection(range.start, range.end, anchor > focus))
}

pub fn shrink_selection(text: &str, anchor: usize, focus: usize) -> Option<TextSelectionRange> {
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, anchor, focus);
    if start == end {
        return None;
    }
    let candidates = selection_candidates(text, start, end, focus);
    let contained = candidates
        .into_iter()
        .filter(|range| start <= range.start && range.end <= end)
        .filter(|range| range.start != start || range.end != end)
        .collect::<Vec<_>>();
    let selected = contained
        .iter()
        .filter(|range| range.start <= focus && focus <= range.end)
        .max_by_key(|range| (range.end - range.start, range.start))
        .or_else(|| {
            contained
                .iter()
                .max_by_key(|range| (range.end - range.start, range.start))
        });
    let Some(range) = selected else {
        return Some(TextSelectionRange {
            anchor: focus,
            focus,
        });
    };
    let mapped_focus = focus.clamp(range.start, range.end);
    Some(if anchor > focus {
        TextSelectionRange {
            anchor: range.end,
            focus: mapped_focus,
        }
    } else {
        TextSelectionRange {
            anchor: range.start,
            focus: mapped_focus,
        }
    })
}

pub fn expand_line_selection(text: &str, anchor: usize, focus: usize) -> TextSelectionRange {
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, anchor, focus);
    let lines = text_lines(text);
    let first = line_index_at(&lines, start);
    let last = line_index_at(&lines, end);
    let target_end = if last + 1 < lines.len() {
        lines[last + 1].start
    } else {
        lines[last].content_end
    };
    TextSelectionRange {
        anchor: lines[first].start,
        focus: target_end,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ColumnSelectionState {
    pub anchor_line: usize,
    pub end_line: usize,
    pub anchor_column: usize,
    pub focus_column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColumnSelectionStep {
    Applied {
        state: Option<ColumnSelectionState>,
        selections: Vec<TextSelectionRange>,
    },
    AtBoundary,
    NotRectangular,
}

#[derive(Clone, Copy, Debug)]
struct ColumnCaretMetrics {
    line: usize,
    line_len: usize,
    anchor_column: usize,
    focus_column: usize,
}

pub fn step_column_selection(
    text: &str,
    selections: &[TextSelectionRange],
    direction: i8,
    previous: Option<ColumnSelectionState>,
) -> ColumnSelectionStep {
    if direction == 0 {
        return ColumnSelectionStep::NotRectangular;
    }
    let Some(primary) = selections.first().copied() else {
        return ColumnSelectionStep::NotRectangular;
    };
    let lines = text_lines(text);
    let mut metrics = Vec::with_capacity(selections.len());
    for selection in selections {
        let anchor = clamp_boundary(text, selection.anchor);
        let focus = clamp_boundary(text, selection.focus);
        let anchor_line = line_index_at(&lines, anchor);
        let focus_line = line_index_at(&lines, focus);
        let Some((line, anchor, focus)) =
            normalize_column_caret(&lines, anchor, focus, anchor_line, focus_line)
        else {
            metrics.clear();
            break;
        };
        let line_len = line_char_len(text, &lines, line);
        metrics.push(ColumnCaretMetrics {
            line,
            line_len,
            anchor_column: char_column_at(text, &lines, line, anchor).min(line_len),
            focus_column: char_column_at(text, &lines, line, focus).min(line_len),
        });
    }

    let rectangle = if let Some(previous) = previous
        && !metrics.is_empty()
        && rectangle_matches(&metrics, previous)
    {
        let (anchor_line, end_line) =
            reconcile_rectangle_ends(previous.anchor_line, previous.end_line, metrics[0].line);
        Some(ColumnSelectionState {
            anchor_line,
            end_line,
            anchor_column: previous.anchor_column,
            focus_column: previous.focus_column,
        })
    } else if selections.len() == 1 {
        let focus = clamp_boundary(text, primary.focus);
        let line = line_index_at(&lines, focus);
        let column = char_column_at(text, &lines, line, focus);
        Some(ColumnSelectionState {
            anchor_line: line,
            end_line: line,
            anchor_column: column,
            focus_column: column,
        })
    } else if !metrics.is_empty() {
        infer_column_rectangle(&metrics, direction)
    } else {
        None
    };
    let Some(rectangle) = rectangle else {
        return ColumnSelectionStep::NotRectangular;
    };

    let next_end = rectangle.end_line as isize + direction as isize;
    if next_end < 0 || next_end as usize >= lines.len() {
        return ColumnSelectionStep::AtBoundary;
    }
    let next_end = next_end as usize;
    if next_end == rectangle.anchor_line {
        return ColumnSelectionStep::Applied {
            state: None,
            selections: vec![column_selection_range(
                text,
                &lines,
                next_end,
                rectangle.anchor_column,
                rectangle.focus_column,
            )],
        };
    }

    let state = ColumnSelectionState {
        anchor_line: rectangle.anchor_line,
        end_line: next_end,
        anchor_column: rectangle.anchor_column,
        focus_column: rectangle.focus_column,
    };
    let first = state.anchor_line.min(state.end_line);
    let last = state.anchor_line.max(state.end_line);
    let mut ordered = Vec::with_capacity(last - first + 1);
    ordered.push(column_selection_range(
        text,
        &lines,
        state.end_line,
        state.anchor_column,
        state.focus_column,
    ));
    for line in first..=last {
        if line != state.end_line {
            ordered.push(column_selection_range(
                text,
                &lines,
                line,
                state.anchor_column,
                state.focus_column,
            ));
        }
    }
    ColumnSelectionStep::Applied {
        state: Some(state),
        selections: ordered,
    }
}

fn normalize_column_caret(
    lines: &[LineSpan],
    anchor: usize,
    focus: usize,
    anchor_line: usize,
    focus_line: usize,
) -> Option<(usize, usize, usize)> {
    if anchor_line == focus_line {
        return Some((anchor_line, anchor, focus));
    }
    if focus_line > anchor_line
        && anchor >= lines[anchor_line].content_end
        && anchor <= lines[anchor_line].end
    {
        let end = lines[anchor_line].content_end;
        return Some((anchor_line, end, end));
    }
    if anchor_line > focus_line
        && focus >= lines[focus_line].content_end
        && focus <= lines[focus_line].end
    {
        let end = lines[focus_line].content_end;
        return Some((focus_line, end, end));
    }
    None
}

fn line_char_len(text: &str, lines: &[LineSpan], line: usize) -> usize {
    text[lines[line].start..lines[line].content_end]
        .chars()
        .count()
}

fn char_column_at(text: &str, lines: &[LineSpan], line: usize, position: usize) -> usize {
    let span = lines[line];
    let end = position.clamp(span.start, span.content_end);
    text[span.start..end].chars().count()
}

fn byte_offset_for_line_char_column(
    text: &str,
    lines: &[LineSpan],
    line: usize,
    column: usize,
) -> usize {
    let span = lines[line];
    let content = &text[span.start..span.content_end];
    content
        .char_indices()
        .nth(column)
        .map_or(span.content_end, |(offset, _)| span.start + offset)
}

fn column_selection_range(
    text: &str,
    lines: &[LineSpan],
    line: usize,
    anchor_column: usize,
    focus_column: usize,
) -> TextSelectionRange {
    TextSelectionRange {
        anchor: byte_offset_for_line_char_column(text, lines, line, anchor_column),
        focus: byte_offset_for_line_char_column(text, lines, line, focus_column),
    }
}

fn rectangle_matches(metrics: &[ColumnCaretMetrics], state: ColumnSelectionState) -> bool {
    let first = state.anchor_line.min(state.end_line);
    let last = state.anchor_line.max(state.end_line);
    if metrics.len() != last - first + 1 {
        return false;
    }
    let mut seen = vec![false; metrics.len()];
    for metric in metrics {
        if metric.line < first || metric.line > last {
            return false;
        }
        let index = metric.line - first;
        if seen[index] {
            return false;
        }
        seen[index] = true;
        let expected_anchor = state.anchor_column.min(metric.line_len);
        let expected_focus = state.focus_column.min(metric.line_len);
        if metric.anchor_column != expected_anchor || metric.focus_column != expected_focus {
            return false;
        }
    }
    seen.into_iter().all(|value| value)
}

fn reconcile_rectangle_ends(
    anchor_line: usize,
    end_line: usize,
    primary_line: usize,
) -> (usize, usize) {
    let first = anchor_line.min(end_line);
    let last = anchor_line.max(end_line);
    if primary_line == first {
        (last, first)
    } else if primary_line == last {
        (first, last)
    } else {
        (anchor_line, end_line)
    }
}

fn infer_column_rectangle(
    metrics: &[ColumnCaretMetrics],
    direction: i8,
) -> Option<ColumnSelectionState> {
    let first = metrics.iter().map(|metric| metric.line).min()?;
    let last = metrics.iter().map(|metric| metric.line).max()?;
    if last - first + 1 != metrics.len() {
        return None;
    }
    let mut seen = vec![false; metrics.len()];
    for metric in metrics {
        let index = metric.line - first;
        if seen[index] {
            return None;
        }
        seen[index] = true;
    }
    let anchor_column = metrics.iter().map(|metric| metric.anchor_column).max()?;
    let focus_column = metrics.iter().map(|metric| metric.focus_column).max()?;
    if metrics.iter().any(|metric| {
        metric.anchor_column != anchor_column.min(metric.line_len)
            || metric.focus_column != focus_column.min(metric.line_len)
    }) {
        return None;
    }
    let primary_line = metrics[0].line;
    let (anchor_line, end_line) = if primary_line == first {
        (last, first)
    } else if primary_line == last {
        (first, last)
    } else if direction > 0 {
        (first, primary_line)
    } else {
        (last, primary_line)
    };
    Some(ColumnSelectionState {
        anchor_line,
        end_line,
        anchor_column,
        focus_column,
    })
}

pub fn selected_line_end_positions(text: &str, anchor: usize, focus: usize) -> Vec<usize> {
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    let (start, end) = ordered_range(text, anchor, focus);
    if start == end {
        return Vec::new();
    }
    let lines = text_lines(text);
    let first = line_index_at(&lines, start);
    let last = line_index_at(&lines, end);
    let mut positions = Vec::with_capacity(last - first + 1);
    for line in &lines[first..last] {
        positions.push(line.content_end);
    }
    if end > lines[last].start {
        positions.push(end);
    }
    positions
}

fn oriented_selection(start: usize, end: usize, reversed: bool) -> TextSelectionRange {
    if reversed {
        TextSelectionRange {
            anchor: end,
            focus: start,
        }
    } else {
        TextSelectionRange {
            anchor: start,
            focus: end,
        }
    }
}

fn selection_candidates(text: &str, start: usize, end: usize, focus: usize) -> Vec<Range<usize>> {
    let mut candidates = Vec::new();
    if let Some(word) = super::occurrences::word_range_at(text, focus)
        && word.start < word.end
    {
        candidates.push(word);
    }
    let lines = text_lines(text);
    let focus_line = line_index_at(&lines, focus);
    let line = lines[focus_line];
    if line.start < line.content_end {
        candidates.push(line.start..line.content_end);
    }
    if line.start < line.end {
        candidates.push(line.start..line.end);
    }
    let (first, last) = selected_lines(&lines, start, end);
    if lines[first].start < lines[last].content_end {
        candidates.push(lines[first].start..lines[last].content_end);
    }
    if lines[first].start < lines[last].end {
        candidates.push(lines[first].start..lines[last].end);
    }
    candidates.extend(
        delimited_selection_regions(text)
            .into_iter()
            .filter(|range| {
                (range.start <= focus && focus <= range.end)
                    || (range.start <= start && range.end >= end)
                    || (start <= range.start && range.end <= end)
            }),
    );
    if !text.is_empty() {
        candidates.push(0..text.len());
    }
    candidates.retain(|range| range.start < range.end);
    candidates.sort_unstable_by_key(|range| (range.start, range.end));
    candidates.dedup();
    candidates
}

fn delimited_selection_regions(text: &str) -> Vec<Range<usize>> {
    let bytes = text.as_bytes();
    let mut ranges = Vec::new();
    let mut brackets = Vec::<(usize, u8)>::new();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'/' && bytes.get(cursor + 1) == Some(&b'/') {
            cursor += 2;
            while cursor < bytes.len() && !matches!(bytes[cursor], b'\n' | b'\r') {
                cursor += 1;
            }
            continue;
        }
        if byte == b'/' && bytes.get(cursor + 1) == Some(&b'*') {
            cursor = block_comment_end(bytes, cursor);
            continue;
        }
        if matches!(byte, b'"' | b'\'' | b'`') {
            let width = if bytes.get(cursor..cursor + 3) == Some(&[byte, byte, byte]) {
                3
            } else {
                1
            };
            let Some(end) = quoted_region_end(bytes, cursor, byte, width) else {
                if byte == b'\'' {
                    cursor += 1;
                    continue;
                }
                break;
            };
            let content_start = cursor + width;
            let content_end = end - width;
            if content_start < content_end {
                ranges.push(content_start..content_end);
            }
            ranges.push(cursor..end);
            cursor = end;
            continue;
        }
        if let Some(close) = match byte {
            b'(' => Some(b')'),
            b'[' => Some(b']'),
            b'{' => Some(b'}'),
            _ => None,
        } {
            brackets.push((cursor, close));
            cursor += 1;
            continue;
        }
        if matches!(byte, b')' | b']' | b'}')
            && brackets.last().is_some_and(|(_, close)| *close == byte)
            && let Some((open, _)) = brackets.pop()
        {
            if open + 1 < cursor {
                ranges.push(open + 1..cursor);
            }
            ranges.push(open..cursor + 1);
        }
        cursor += 1;
    }
    ranges
}

fn block_comment_end(bytes: &[u8], start: usize) -> usize {
    let mut depth = 1usize;
    let mut cursor = start + 2;
    while cursor < bytes.len() {
        if bytes.get(cursor..cursor + 2) == Some(b"/*") {
            depth += 1;
            cursor += 2;
        } else if bytes.get(cursor..cursor + 2) == Some(b"*/") {
            depth -= 1;
            cursor += 2;
            if depth == 0 {
                return cursor;
            }
        } else {
            cursor += 1;
        }
    }
    bytes.len()
}

fn quoted_region_end(bytes: &[u8], start: usize, quote: u8, width: usize) -> Option<usize> {
    if width == 3 {
        let mut cursor = start + width;
        while cursor + width <= bytes.len() {
            if bytes[cursor] == b'\\' {
                cursor += 2;
                continue;
            }
            if bytes.get(cursor..cursor + width) == Some(&[quote, quote, quote]) {
                return Some(cursor + width);
            }
            cursor += 1;
        }
        return None;
    }
    let mut cursor = start + 1;
    while cursor < bytes.len() {
        let byte = bytes[cursor];
        if byte == b'\\' {
            cursor = (cursor + 2).min(bytes.len());
            continue;
        }
        if quote == b'\'' && matches!(byte, b'\n' | b'\r') {
            return None;
        }
        if byte == quote {
            let end = cursor + 1;
            if quote == b'\''
                && bytes
                    .get(end)
                    .is_some_and(|next| next.is_ascii_alphanumeric() || matches!(next, b'_' | b'$'))
            {
                cursor = end;
                continue;
            }
            return Some(end);
        }
        cursor += 1;
    }
    None
}

fn title_case(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut word_start = true;
    for character in value.chars() {
        if character.is_alphanumeric() || character == '_' {
            if word_start {
                result.extend(character.to_uppercase());
                word_start = false;
            } else {
                result.extend(character.to_lowercase());
            }
        } else {
            result.push(character);
            word_start = true;
        }
    }
    result
}

fn transform_named_case(value: &str, case: TextCase) -> Option<String> {
    let words = split_case_words(value);
    if words.is_empty() {
        return None;
    }
    let mut result = String::new();
    match case {
        TextCase::Camel => {
            for (index, word) in words.iter().enumerate() {
                if index == 0 {
                    result.push_str(&word.to_lowercase());
                } else {
                    push_capitalized_word(&mut result, word);
                }
            }
        }
        TextCase::Pascal => {
            for word in &words {
                push_capitalized_word(&mut result, word);
            }
        }
        TextCase::Snake | TextCase::Kebab | TextCase::Constant => {
            let separator = if case == TextCase::Kebab { '-' } else { '_' };
            for (index, word) in words.iter().enumerate() {
                if index > 0 {
                    result.push(separator);
                }
                if case == TextCase::Constant {
                    result.push_str(&word.to_uppercase());
                } else {
                    result.push_str(&word.to_lowercase());
                }
            }
        }
        _ => return None,
    }
    Some(result)
}

fn split_case_words(value: &str) -> Vec<&str> {
    let chars = value.char_indices().collect::<Vec<_>>();
    let mut words = Vec::new();
    let mut start = None;
    let mut end = 0;
    for (index, &(byte, character)) in chars.iter().enumerate() {
        if !character.is_alphanumeric() {
            if let Some(word_start) = start.take() {
                words.push(&value[word_start..end]);
            }
            continue;
        }
        if start.is_none() {
            start = Some(byte);
        } else {
            let previous = chars[index - 1].1;
            let next = chars.get(index + 1).map(|(_, character)| *character);
            if case_word_boundary(previous, character, next)
                && let Some(word_start) = start.replace(byte)
            {
                words.push(&value[word_start..byte]);
            }
        }
        end = byte + character.len_utf8();
    }
    if let Some(word_start) = start {
        words.push(&value[word_start..end]);
    }
    words
}

fn case_word_boundary(previous: char, current: char, next: Option<char>) -> bool {
    if !current.is_uppercase() {
        return false;
    }
    if previous.is_lowercase() || previous.is_numeric() {
        return true;
    }
    if previous.is_uppercase() {
        return next.is_some_and(char::is_lowercase);
    }
    true
}

fn push_capitalized_word(result: &mut String, word: &str) {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return;
    };
    result.extend(first.to_uppercase());
    result.push_str(&chars.as_str().to_lowercase());
}

fn apply_boundary_edits(
    text: &str,
    edits: &[BoundaryEdit],
    anchor: usize,
    focus: usize,
    marker: &str,
) -> TextEditOperation {
    let mut next = String::with_capacity(text.len() + edits.len() * (marker.len() + 1));
    let mut cursor = 0;
    for edit in edits {
        next.push_str(&text[cursor..edit.at]);
        if edit.inserted > 0 {
            next.push_str(marker);
            if edit.inserted > marker.len() {
                next.push(' ');
            }
        }
        cursor = edit.at + edit.removed;
    }
    next.push_str(&text[cursor..]);
    let selection_anchor = map_boundary_position(anchor, edits);
    let selection_focus = map_boundary_position(focus, edits);
    TextEditOperation::changed(next, selection_anchor, selection_focus)
}

fn apply_indentation_edits(
    text: &str,
    edits: &[BoundaryEdit],
    unit: &str,
    anchor: usize,
    focus: usize,
) -> TextEditOperation {
    let inserted = edits.iter().map(|edit| edit.inserted).sum::<usize>();
    let removed = edits.iter().map(|edit| edit.removed).sum::<usize>();
    let mut next = String::with_capacity(text.len() + inserted - removed);
    let mut cursor = 0;
    for edit in edits {
        next.push_str(&text[cursor..edit.at]);
        if edit.inserted > 0 {
            next.push_str(unit);
        }
        cursor = edit.at + edit.removed;
    }
    next.push_str(&text[cursor..]);
    TextEditOperation::changed(
        next,
        map_boundary_position(anchor, edits),
        map_boundary_position(focus, edits),
    )
}

fn apply_block_comment_removals(
    text: &str,
    removals: &[BoundaryEdit],
    anchor: usize,
    focus: usize,
) -> TextEditOperation {
    let removed = removals.iter().map(|edit| edit.removed).sum::<usize>();
    let mut next = String::with_capacity(text.len() - removed);
    let mut cursor = 0;
    for edit in removals {
        next.push_str(&text[cursor..edit.at]);
        cursor = edit.at + edit.removed;
    }
    next.push_str(&text[cursor..]);
    TextEditOperation::changed(
        next,
        map_boundary_position(anchor, removals),
        map_boundary_position(focus, removals),
    )
}

fn enclosing_block_comment_span(
    text: &str,
    offset: usize,
    start_marker: &str,
    end_marker: &str,
    nested: bool,
) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let start = start_marker.as_bytes();
    let end = end_marker.as_bytes();
    let slash_style = start_marker == "/*";
    let mut stack = Vec::new();
    let mut cursor = 0;
    while cursor < bytes.len() {
        if stack.is_empty() && slash_style {
            match bytes[cursor] {
                b'/' if bytes.get(cursor + 1) == Some(&b'/') => {
                    cursor += 2;
                    while cursor < bytes.len() && bytes[cursor] != b'\n' {
                        cursor += 1;
                    }
                    continue;
                }
                b'"' | b'`' => {
                    cursor = quoted_end(bytes, cursor, bytes[cursor]);
                    continue;
                }
                b'\'' => {
                    if let Some(end) = quoted_end_in_line(bytes, cursor) {
                        cursor = end;
                        continue;
                    }
                }
                _ => {}
            }
        }
        if bytes[cursor..].starts_with(start) {
            if nested || stack.is_empty() {
                stack.push(cursor);
            }
            cursor += start.len();
            continue;
        }
        if bytes[cursor..].starts_with(end) {
            if let Some(open) = stack.pop() {
                let close = cursor;
                if offset >= open && offset <= close + end.len() {
                    return Some((open, close));
                }
            }
            cursor += end.len();
            continue;
        }
        cursor += 1;
    }
    None
}

fn quoted_end(bytes: &[u8], quote_at: usize, quote: u8) -> usize {
    let mut cursor = quote_at + 1;
    while cursor < bytes.len() {
        if bytes[cursor] == b'\\' {
            cursor = (cursor + 2).min(bytes.len());
            continue;
        }
        if bytes[cursor] == quote {
            return cursor + 1;
        }
        cursor += 1;
    }
    bytes.len()
}

fn quoted_end_in_line(bytes: &[u8], quote_at: usize) -> Option<usize> {
    let mut cursor = quote_at + 1;
    while cursor < bytes.len() && !matches!(bytes[cursor], b'\n' | b'\r') {
        if bytes[cursor] == b'\\' {
            cursor = (cursor + 2).min(bytes.len());
            continue;
        }
        if bytes[cursor] == b'\'' {
            return Some(cursor + 1);
        }
        cursor += 1;
    }
    None
}

fn map_boundary_position(position: usize, edits: &[BoundaryEdit]) -> usize {
    let mut delta = 0isize;
    for edit in edits {
        if position < edit.at {
            break;
        }
        if edit.removed == 0 {
            delta += edit.inserted as isize;
        } else if position < edit.at + edit.removed {
            return shifted(edit.at, delta);
        } else {
            delta -= edit.removed as isize;
        }
    }
    shifted(position, delta)
}

fn shifted(position: usize, delta: isize) -> usize {
    (position as isize + delta).max(0) as usize
}

fn render_records(records: &[LineRecord<'_>], final_has_eol: bool, fallback_eol: &str) -> String {
    let capacity = records
        .iter()
        .map(|record| record.content.len() + record.eol.len() + fallback_eol.len())
        .sum();
    let mut output = String::with_capacity(capacity);
    for (index, record) in records.iter().enumerate() {
        output.push_str(record.content);
        if index + 1 < records.len() || final_has_eol {
            output.push_str(if record.eol.is_empty() {
                fallback_eol
            } else {
                record.eol
            });
        }
    }
    output
}

fn rendered_record_len(record: LineRecord<'_>, followed: bool, fallback_eol: &str) -> usize {
    record.content.len()
        + usize::from(followed)
            * if record.eol.is_empty() {
                fallback_eol.len()
            } else {
                record.eol.len()
            }
}

fn text_lines(text: &str) -> Vec<LineSpan> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte != b'\n' {
            continue;
        }
        let content_end = if index > start && bytes[index - 1] == b'\r' {
            index - 1
        } else {
            index
        };
        lines.push(LineSpan {
            start,
            content_end,
            end: index + 1,
        });
        start = index + 1;
    }
    lines.push(LineSpan {
        start,
        content_end: text.len(),
        end: text.len(),
    });
    lines
}

fn selected_lines(lines: &[LineSpan], anchor: usize, focus: usize) -> (usize, usize) {
    let first = line_index_at(lines, anchor);
    let mut last = line_index_at(lines, focus);
    if focus > anchor && last > first && lines[last].start == focus {
        last -= 1;
    }
    (first, last)
}

fn line_index_at(lines: &[LineSpan], position: usize) -> usize {
    lines
        .partition_point(|line| line.start <= position)
        .saturating_sub(1)
        .min(lines.len().saturating_sub(1))
}

fn line_content(text: &str, line: LineSpan) -> &str {
    &text[line.start..line.content_end]
}

fn line_eol(text: &str, line: LineSpan) -> &str {
    &text[line.content_end..line.end]
}

fn document_eol<'a>(text: &'a str, lines: &[LineSpan]) -> &'a str {
    lines
        .iter()
        .map(|line| line_eol(text, *line))
        .find(|eol| !eol.is_empty())
        .unwrap_or("\n")
}

fn leading_whitespace_len(value: &str) -> usize {
    value
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count()
}

fn leading_indentation_columns(value: &str, tab_width: usize) -> usize {
    let mut columns = 0usize;
    for byte in value.bytes() {
        match byte {
            b' ' => columns += 1,
            b'\t' => columns += tab_width - columns % tab_width,
            _ => break,
        }
    }
    columns
}

fn outdent_removal_len(value: &str, tab_width: usize) -> usize {
    let tab_width = tab_width.max(1);
    let mut columns = 0usize;
    let mut boundary = 0usize;
    for (index, byte) in value.bytes().enumerate() {
        let width = match byte {
            b' ' => 1,
            b'\t' => tab_width - columns % tab_width,
            _ => break,
        };
        columns += width;
        boundary = index + 1;
        if columns >= tab_width {
            break;
        }
    }
    boundary
}

fn strip_indentation_columns(value: &str, columns: usize, tab_width: usize) -> String {
    if columns == 0 {
        return value.to_owned();
    }
    let mut consumed = 0usize;
    let mut boundary = 0usize;
    for (index, byte) in value.bytes().enumerate() {
        let width = match byte {
            b' ' => 1,
            b'\t' => tab_width - consumed % tab_width,
            _ => break,
        };
        if consumed + width > columns {
            let mut stripped = " ".repeat(consumed + width - columns);
            stripped.push_str(&value[index + 1..]);
            return stripped;
        }
        consumed += width;
        boundary = index + 1;
        if consumed == columns {
            break;
        }
    }
    value[boundary..].to_owned()
}

fn ordered_range(text: &str, anchor: usize, focus: usize) -> (usize, usize) {
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    if anchor <= focus {
        (anchor, focus)
    } else {
        (focus, anchor)
    }
}

fn clamp_boundary(text: &str, mut position: usize) -> usize {
    position = position.min(text.len());
    while position > 0 && !text.is_char_boundary(position) {
        position -= 1;
    }
    position
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_comments_while_preserving_indentation_and_crlf() {
        let source = "if ready {\r\n    build();\r\n}\r\n";
        let position = source.find("build").unwrap();
        let commented = toggle_line_comment(source, position, position, "//");
        assert_eq!(commented.text, "if ready {\r\n    // build();\r\n}\r\n");
        assert_eq!(commented.selection_anchor, position + 3);
        let restored = toggle_line_comment(
            &commented.text,
            commented.selection_anchor,
            commented.selection_focus,
            "//",
        );
        assert_eq!(restored.text, source);
        assert_eq!(restored.selection_anchor, position);
    }

    #[test]
    fn toggle_block_comment_wraps_and_unwraps_selections_in_both_directions() {
        let source = "let value = 42;\n";
        let start = source.find("value").unwrap();
        let end = start + "value = 42".len();
        let wrapped = toggle_block_comment(source, start, end, "/*", "*/", false);
        assert_eq!(wrapped.text, "let /*value = 42*/;\n");
        assert_eq!(
            (wrapped.selection_anchor, wrapped.selection_focus),
            (start + 2, end + 2)
        );

        let reversed = toggle_block_comment(source, end, start, "/*", "*/", false);
        assert_eq!(reversed.text, wrapped.text);
        assert_eq!(
            (reversed.selection_anchor, reversed.selection_focus),
            (end + 2, start + 2)
        );

        let restored = toggle_block_comment(
            &wrapped.text,
            wrapped.selection_anchor,
            wrapped.selection_focus,
            "/*",
            "*/",
            false,
        );
        assert_eq!(restored.text, source);
        assert_eq!(
            (restored.selection_anchor, restored.selection_focus),
            (start, end)
        );

        let whole_comment = toggle_block_comment(&wrapped.text, start, end + 4, "/*", "*/", false);
        assert_eq!(whole_comment.text, source);
    }

    #[test]
    fn toggle_block_comment_inserts_pairs_at_a_caret_and_uncomments_from_inside() {
        let source = "fn run() {\n    build();\n}\n";
        let caret = source.find("build").unwrap();
        let inserted = toggle_block_comment(source, caret, caret, "/*", "*/", true);
        assert_eq!(inserted.text, "fn run() {\n    /**/build();\n}\n");
        assert_eq!(inserted.selection_focus, caret + 2);

        let restored = toggle_block_comment(
            &inserted.text,
            inserted.selection_focus,
            inserted.selection_focus,
            "/*",
            "*/",
            true,
        );
        assert_eq!(restored.text, source);
        assert_eq!(restored.selection_focus, caret);
    }

    #[test]
    fn toggle_block_comment_skips_strings_and_respects_nested_rust_comments() {
        let source = "let text = \"/* not a comment */\";\nlet value = 1;\n";
        let start = source.find("value").unwrap();
        let selection_end = start + "value".len();
        let wrapped = toggle_block_comment(source, start, selection_end, "/*", "*/", false);
        assert_eq!(
            wrapped.text,
            "let text = \"/* not a comment */\";\nlet /*value*/ = 1;\n"
        );

        let nested = "/* outer /* inner */ outer */";
        let caret = nested.rfind("outer").unwrap();
        let unwrapped = toggle_block_comment(nested, caret, caret, "/*", "*/", true);
        assert_eq!(unwrapped.text, " outer /* inner */ outer ");

        let cmake = "set(NAME value)\n";
        let wrapped = toggle_block_comment(cmake, 0, cmake.trim_end().len(), "#[[", "]]", false);
        assert_eq!(wrapped.text, "#[[set(NAME value)]]\n");
        let restored = toggle_block_comment(
            &wrapped.text,
            wrapped.selection_anchor,
            wrapped.selection_focus,
            "#[[",
            "]]",
            false,
        );
        assert_eq!(restored.text, cmake);
    }

    #[test]
    fn comments_mixed_selection_then_removes_the_marker() {
        let source = "one\n// two\n\n";
        let selection_end = source.find("\n\n").unwrap();
        let added = toggle_line_comment(source, 0, selection_end, "#");
        assert_eq!(added.text, "# one\n# // two\n\n");
        let removed = toggle_line_comment(&added.text, 0, selection_end + 2, "#");
        assert_eq!(removed.text, source);
    }

    #[test]
    fn duplicates_multiline_selection_and_selects_the_clone() {
        let source = "one\ntwo\nthree";
        let duplicated = duplicate_lines(source, 0, "one\ntwo\n".len(), false);
        assert_eq!(duplicated.text, "one\ntwo\none\ntwo\nthree");
        assert_eq!(
            &duplicated.text[duplicated.selection_anchor..duplicated.selection_focus],
            "one\ntwo\n"
        );
        let above = duplicate_lines("abc", 0, 3, true);
        assert_eq!(above.text, "abc\nabc");
        assert_eq!(
            &above.text[above.selection_anchor..above.selection_focus],
            "abc"
        );
    }

    #[test]
    fn moves_selected_lines_and_keeps_the_selection_on_them() {
        let source = "one\ntwo\nthree";
        let up = move_lines(source, 4, 7, true);
        assert_eq!(up.text, "two\none\nthree");
        assert_eq!(&up.text[up.selection_anchor..up.selection_focus], "two");
        let down = move_lines(source, 4, 7, false);
        assert_eq!(down.text, "one\nthree\ntwo");
        assert_eq!(
            &down.text[down.selection_anchor..down.selection_focus],
            "two"
        );
        let boundary = move_lines(source, 0, 3, true);
        assert!(!boundary.changed);
        assert_eq!(boundary.text, source);
    }

    #[test]
    fn indents_and_outdents_selected_lines_with_spaces_crlf_and_reversed_selection() {
        let source = "one\r\n  two\r\n\r\nthree\r\n";
        let end = source.find("three").unwrap() + "three".len();
        let indented = indent_lines(source, 0, end, 2, false);
        assert_eq!(indented.text, "  one\r\n    two\r\n\r\n  three\r\n");
        let restored = outdent_lines(&indented.text, 0, indented.text.len(), 2);
        assert_eq!(restored.text, source);

        let reversed = indent_lines("one\ntwo", 7, 0, 2, false);
        assert_eq!(reversed.text, "  one\n  two");
        assert!(reversed.selection_anchor > reversed.selection_focus);
        assert_eq!(
            &reversed.text[reversed.selection_focus..reversed.selection_anchor],
            "one\n  two"
        );
    }

    #[test]
    fn indentation_uses_tabs_when_configured_and_skips_blank_lines() {
        let source = "one\n  two\n\n";
        let indented = indent_lines(source, 0, 0, 4, true);
        assert_eq!(indented.text, "\tone\n  two\n\n");
        assert_eq!(indented.selection_focus, 1);
        let restored = outdent_lines(&indented.text, 1, 1, 4);
        assert_eq!(restored.text, source);
        assert_eq!(restored.selection_focus, 0);

        let unchanged = indent_lines("\n \t\n", 0, 3, 4, false);
        assert!(!unchanged.changed);
        assert_eq!(unchanged.text, "\n \t\n");
    }

    #[test]
    fn outdent_removes_one_tab_stop_from_mixed_indentation() {
        let source = "\tone\n    two\n  three\n four\n      six";
        let selection_end = source.find('\n').unwrap();
        let outdented = outdent_lines(source, 0, source.len(), 4);
        assert_eq!(outdented.text, "one\ntwo\nthree\nfour\n  six");

        let single = outdent_lines(source, 0, selection_end, 4);
        assert_eq!(single.text, "one\n    two\n  three\n four\n      six");
        assert_eq!(single.selection_focus, 3);
        assert!(!outdent_lines("one\n  two", 0, 0, 4).changed);
    }

    #[test]
    fn joins_the_current_line_with_the_next_and_places_the_caret_at_the_join() {
        let source = "const a = 1;\r\n    const b = 2;\r\nconst c = 3;\r\n";
        let focus = source.find('a').unwrap();
        let joined = join_lines(source, focus, focus);
        assert_eq!(joined.text, "const a = 1; const b = 2;\r\nconst c = 3;\r\n");
        assert_eq!(joined.selection_focus, joined.text.find("const b").unwrap());
        assert!(!join_lines("single line", 2, 2).changed);
        assert!(!join_lines("one\ntwo", 4, 4).changed);
    }

    #[test]
    fn joins_selected_lines_and_collapses_trailing_whitespace_deterministically() {
        let source = "one  \n    two\t\n  three\nfour\n";
        let end = source.find("three").unwrap() + "three".len();
        let joined = join_lines(source, 0, end);
        assert_eq!(joined.text, "one two three\nfour\n");
        assert_eq!(joined.selection_anchor, 0);
        assert_eq!(joined.selection_focus, "one two three".len());

        let reversed = join_lines(source, end, 0);
        assert_eq!(reversed.text, joined.text);
        assert_eq!(
            &reversed.text[reversed.selection_focus..reversed.selection_anchor],
            "one two three"
        );
        let partial = join_lines("alpha beta\ngamma", 6, 10);
        assert_eq!(partial.text, "alpha beta gamma");
        assert_eq!(
            &partial.text[partial.selection_anchor..partial.selection_focus],
            "beta"
        );
    }

    #[test]
    fn join_lines_drops_blank_lines_and_tracks_utf8_positions() {
        let source = "alpha\n   \n    beta\n";
        let blank = join_lines(source, 0, 0);
        assert_eq!(blank.text, "alpha\n    beta\n");
        assert_eq!(blank.selection_focus, "alpha".len());

        let all = join_lines(source, 0, source.find("beta").unwrap() + "beta".len());
        assert_eq!(all.text, "alpha beta\n");
        assert_eq!(
            &all.text[all.selection_anchor..all.selection_focus],
            "alpha beta"
        );

        let unicode = join_lines("你好\n    世界", 0, 0);
        assert_eq!(unicode.text, "你好 世界");
        assert_eq!(unicode.selection_focus, unicode.text.find('世').unwrap());
    }

    #[test]
    fn inserts_indented_lines_above_and_below() {
        let source = "    one\nnext";
        let below = insert_line(source, 6, false);
        assert_eq!(below.text, "    one\n    \nnext");
        assert_eq!(below.selection_anchor, 12);
        let above = insert_line(source, 6, true);
        assert_eq!(above.text, "    \n    one\nnext");
        assert_eq!(above.selection_anchor, 4);
        let at_eof = insert_line("  one", 5, false);
        assert_eq!(at_eof.text, "  one\n  ");
        assert_eq!(at_eof.selection_anchor, 8);
    }

    #[test]
    fn deletes_selected_lines_and_trailing_empty_lines() {
        let deleted = delete_lines("one\ntwo\nthree", 4, 7);
        assert_eq!(deleted.text, "one\nthree");
        assert_eq!(deleted.selection_anchor, 4);
        let trailing = delete_lines("one\n", 4, 4);
        assert_eq!(trailing.text, "one");
        assert_eq!(trailing.selection_anchor, 3);
        let empty = delete_lines("", 0, 0);
        assert!(!empty.changed);
    }

    #[test]
    fn line_clipboard_copies_and_removes_the_current_line_without_stray_newlines() {
        let middle = line_clipboard("one\ntwo\nthree\n", 5).unwrap();
        assert_eq!(middle.text, "two\n");
        assert_eq!(middle.deletion.text, "one\nthree\n");
        assert_eq!(middle.deletion.selection_focus, 4);

        let last = line_clipboard("one\ntwo", 5).unwrap();
        assert_eq!(last.text, "two");
        assert_eq!(last.deletion.text, "one");
        assert_eq!(last.deletion.selection_focus, 3);

        let trailing = line_clipboard("one\r\ntwo\r\n", 10).unwrap();
        assert_eq!(trailing.text, "\r\n");
        assert_eq!(trailing.deletion.text, "one\r\ntwo");
        assert_eq!(trailing.deletion.selection_focus, 8);

        assert!(line_clipboard("", 0).is_none());
    }

    #[test]
    fn auto_indent_paste_reindents_a_multiline_block_to_the_current_line() {
        let document = "function run() {\n    right();\n}\n";
        let position = document.find("right").unwrap();
        let pasted = "        first();\n            second();\n        third();\n";
        let adjusted = auto_indent_pasted_text(document, position, pasted, 4).unwrap();
        assert_eq!(adjusted, "first();\n        second();\n    third();\n    ");
        assert_eq!(
            format!(
                "{}{}{}",
                &document[..position],
                adjusted,
                &document[position..]
            ),
            "function run() {\n    first();\n        second();\n    third();\n    right();\n}\n"
        );
    }

    #[test]
    fn auto_indent_paste_aligns_the_first_and_continuation_lines_from_the_line_start() {
        let document = "    target();\n";
        let pasted = "        first();\n            second();\n        third();\n";
        let adjusted = auto_indent_pasted_text(document, 0, pasted, 4).unwrap();
        assert_eq!(
            format!("{adjusted}{document}"),
            "    first();\n        second();\n    third();\n    target();\n"
        );

        let partial = auto_indent_pasted_text(document, 2, "one\ntwo\n", 4).unwrap();
        assert_eq!(
            format!("{}{partial}{}", &document[..2], &document[2..]),
            "    one\n    two\n    target();\n"
        );
    }

    #[test]
    fn auto_indent_paste_respects_partial_indentation_and_crlf_clipboard_text() {
        let document = "        value = ";
        let position = document.len();
        let adjusted =
            auto_indent_pasted_text(document, position, "alpha\r\n  beta\r\n", 4).unwrap();
        assert_eq!(adjusted, "alpha\n          beta\n");
        assert!(auto_indent_pasted_text(document, position, "single line", 4).is_none());

        let crlf_document = "function run() {\r\n    \r\n}";
        let crlf_position = crlf_document.find("\r\n").unwrap() + 6;
        let adjusted = auto_indent_pasted_text(
            crlf_document,
            crlf_position,
            "const a = 1;\nconst b = 2;\n",
            4,
        )
        .unwrap();
        assert_eq!(adjusted, "const a = 1;\n    const b = 2;\n");
    }

    #[test]
    fn auto_indent_paste_preserves_blank_lines_and_handles_tab_indentation() {
        let document = "{\n\t|";
        let position = document.find('|').unwrap();
        let pasted = "if ready {\n\tgo();\n}\n\nnext();";
        let adjusted = auto_indent_pasted_text(document, position, pasted, 4).unwrap();
        assert_eq!(adjusted, "if ready {\n\t\tgo();\n\t}\n\n\tnext();");

        let mixed = auto_indent_pasted_text(
            "\t\tvalue = |",
            "\t\tvalue = |".find('|').unwrap(),
            "\tone\n\t\ttwo",
            4,
        )
        .unwrap();
        assert_eq!(mixed, "one\n\t\t\ttwo");
    }

    #[test]
    fn auto_indent_multi_paste_aligns_each_caret_and_tracks_new_positions() {
        let document = "    first\n        second\n";
        let selections = vec![
            TextSelectionRange {
                anchor: 4,
                focus: 4,
            },
            TextSelectionRange {
                anchor: 18,
                focus: 18,
            },
        ];
        let pasted = "  a();\n    b();\n  c();\n";
        let operation = auto_indent_multi_paste(document, &selections, pasted, 4).unwrap();

        assert_eq!(
            operation.text,
            concat!(
                "    a();\n",
                "      b();\n",
                "    c();\n",
                "    first\n",
                "        a();\n",
                "          b();\n",
                "        c();\n",
                "        second\n"
            )
        );
        assert_eq!(operation.selection_anchor, 33);
        assert_eq!(operation.selection_focus, 33);
        assert_eq!(
            operation.secondary_selections,
            vec![TextSelectionRange {
                anchor: 88,
                focus: 88,
            }]
        );
        assert_eq!(
            &operation.text[33..],
            "first\n        a();\n          b();\n        c();\n        second\n"
        );
        assert_eq!(&operation.text[88..], "second\n");
    }

    #[test]
    fn auto_indent_multi_paste_defers_line_distribution_and_overlaps_to_native_paste() {
        let selections = vec![
            TextSelectionRange {
                anchor: 0,
                focus: 0,
            },
            TextSelectionRange {
                anchor: 4,
                focus: 4,
            },
        ];
        assert!(auto_indent_multi_paste("abcd", &selections, "alpha\nbeta", 4).is_none());

        let overlapping = vec![
            TextSelectionRange {
                anchor: 0,
                focus: 2,
            },
            TextSelectionRange {
                anchor: 1,
                focus: 3,
            },
        ];
        assert!(auto_indent_multi_paste("abcd", &overlapping, "x\ny\nz", 4).is_none());
    }

    #[test]
    fn transforms_selected_text_case_and_tracks_utf8_selection() {
        let source = "hello_world 中文";
        let upper = transform_case(source, 0, 11, TextCase::Upper);
        assert_eq!(upper.text, "HELLO_WORLD 中文");
        assert_eq!(
            &upper.text[upper.selection_anchor..upper.selection_focus],
            "HELLO_WORLD"
        );

        let title = transform_case("hello brave_world!", 0, 18, TextCase::Title);
        assert_eq!(title.text, "Hello Brave_world!");
        assert_eq!(
            &title.text[title.selection_anchor..title.selection_focus],
            "Hello Brave_world!"
        );

        let reversed = transform_case("straße", 7, 0, TextCase::Upper);
        assert_eq!(reversed.text, "STRASSE");
        assert!(reversed.selection_anchor > reversed.selection_focus);
        assert_eq!(
            &reversed.text[reversed.selection_focus..reversed.selection_anchor],
            "STRASSE"
        );

        let none = transform_case("abc", 1, 1, TextCase::Lower);
        assert!(!none.changed);
    }

    #[test]
    fn transforms_identifier_naming_styles_across_separators_and_acronyms() {
        let snake = transform_case("helloWorld", 0, 10, TextCase::Snake);
        assert_eq!(snake.text, "hello_world");

        let camel = transform_case("HTTPServer", 0, 10, TextCase::Camel);
        assert_eq!(camel.text, "httpServer");

        let source = "parse_http_response";
        let pascal = transform_case(source, 0, source.len(), TextCase::Pascal);
        assert_eq!(pascal.text, "ParseHttpResponse");

        let kebab = transform_case("fooBarBaz", 0, 9, TextCase::Kebab);
        assert_eq!(kebab.text, "foo-bar-baz");

        let constant = transform_case("foo-bar 2 baz", 0, 13, TextCase::Constant);
        assert_eq!(constant.text, "FOO_BAR_2_BAZ");

        let digits = transform_case("v2Beta", 0, 6, TextCase::Snake);
        assert_eq!(digits.text, "v2_beta");

        let unicode_source = "你好World";
        let unicode = transform_case(unicode_source, 0, unicode_source.len(), TextCase::Snake);
        assert_eq!(unicode.text, "你好_world");

        let reversed = transform_case("hello_world", 11, 0, TextCase::Camel);
        assert_eq!(reversed.text, "helloWorld");
        assert!(reversed.selection_anchor > reversed.selection_focus);
        assert_eq!(
            &reversed.text[reversed.selection_focus..reversed.selection_anchor],
            "helloWorld"
        );

        let already = transform_case("hello_world", 0, 11, TextCase::Snake);
        assert!(!already.changed);

        let punctuation_only = transform_case("---", 0, 3, TextCase::Camel);
        assert!(!punctuation_only.changed);
        assert_eq!(punctuation_only.text, "---");
    }

    #[test]
    fn transforms_multiple_case_selections_and_rewrites_each_selection() {
        let source = "helloWorld  helloWorld  plain";
        let transformed = transform_case_selections(
            source,
            &[
                TextSelectionRange {
                    anchor: 0,
                    focus: 10,
                },
                TextSelectionRange {
                    anchor: 22,
                    focus: 12,
                },
                TextSelectionRange {
                    anchor: 24,
                    focus: 24,
                },
            ],
            TextCase::Constant,
        );

        assert_eq!(transformed.text, "HELLO_WORLD  HELLO_WORLD  plain");
        assert_eq!(
            (transformed.selection_anchor, transformed.selection_focus),
            (0, 11)
        );
        assert_eq!(
            transformed.secondary_selections,
            vec![
                TextSelectionRange {
                    anchor: 24,
                    focus: 13,
                },
                TextSelectionRange {
                    anchor: 26,
                    focus: 26,
                },
            ]
        );

        let unchanged_tail = transform_case_selections(
            "helloWorld  HELLO_WORLD",
            &[
                TextSelectionRange {
                    anchor: 0,
                    focus: 10,
                },
                TextSelectionRange {
                    anchor: 23,
                    focus: 12,
                },
            ],
            TextCase::Constant,
        );
        assert_eq!(unchanged_tail.text, "HELLO_WORLD  HELLO_WORLD");
        assert_eq!(
            unchanged_tail.secondary_selections,
            vec![TextSelectionRange {
                anchor: 24,
                focus: 13,
            }]
        );
    }

    #[test]
    fn rejects_overlapping_case_selections_without_changing_the_document() {
        let source = "helloWorld helloWorld";
        let unchanged = transform_case_selections(
            source,
            &[
                TextSelectionRange {
                    anchor: 0,
                    focus: 8,
                },
                TextSelectionRange {
                    anchor: 6,
                    focus: 15,
                },
            ],
            TextCase::Snake,
        );

        assert!(!unchanged.changed);
        assert_eq!(unchanged.text, source);
    }

    #[test]
    fn replace_selection_supports_insertions_replacements_and_unicode_boundaries() {
        let inserted = replace_selection("const value = 1;", 6, 6, "renamed ");
        assert_eq!(inserted.text, "const renamed value = 1;");
        assert_eq!(
            (inserted.selection_anchor, inserted.selection_focus),
            (6, 14)
        );

        let replaced = replace_selection("你好世界", 12, 0, "文本");
        assert_eq!(replaced.text, "文本");
        assert_eq!(
            (replaced.selection_anchor, replaced.selection_focus),
            (0, 6)
        );

        let unchanged = replace_selection("same", 0, 4, "same");
        assert!(!unchanged.changed);
        assert_eq!(unchanged.text, "same");
    }

    #[test]
    fn trims_trailing_whitespace_and_preserves_crlf_and_selection() {
        let source = "one  \r\ntwo\t \r\nthree\n";
        let trimmed = trim_trailing_whitespace(source, 2, 7);
        assert_eq!(trimmed.text, "one\r\ntwo\r\nthree\n");
        assert!(trimmed.selection_anchor <= trimmed.selection_focus);
        let tidy = trim_trailing_whitespace(&trimmed.text, 0, trimmed.text.len());
        assert!(!tidy.changed);
        assert_eq!(tidy.text, trimmed.text);
    }

    #[test]
    fn sorts_selected_lines_or_the_whole_document_deterministically() {
        let source = "charlie\nalpha\nbravo\n";
        let sorted = sort_lines(source, 0, 0, false);
        assert_eq!(sorted.text, "alpha\nbravo\ncharlie\n");
        assert_eq!(sorted.selection_anchor, 0);

        let selected_start = source.find("charlie").unwrap();
        let selected_end = source.find("bravo").unwrap();
        let partial = sort_lines(source, selected_start, selected_end, true);
        assert_eq!(partial.text, "charlie\nalpha\nbravo\n");

        let partial_source = "z\ny\nb\na\n";
        let partial = sort_lines(partial_source, 0, 4, false);
        assert_eq!(partial.text, "y\nz\nb\na\n");

        let crlf = "b\r\na\r\n";
        let sorted_crlf = sort_lines(crlf, 0, 0, false);
        assert_eq!(sorted_crlf.text, "a\r\nb\r\n");

        let already = sort_lines("a\nb", 0, 0, false);
        assert!(!already.changed);
    }

    #[test]
    fn expands_from_a_word_through_string_brackets_lines_and_document() {
        let source = "const message = format(\"hello world\", value);\n";
        let caret = source.find("world").unwrap() + 2;
        let mut selection = expand_selection(source, caret, caret).expect("word");
        let mut chain = Vec::new();
        chain.push(&source[selection.anchor..selection.focus]);
        while let Some(next) = expand_selection(source, selection.anchor, selection.focus) {
            chain.push(&source[next.anchor.min(next.focus)..next.anchor.max(next.focus)]);
            selection = next;
        }
        assert_eq!(
            chain,
            vec![
                "world",
                "hello world",
                "\"hello world\"",
                "\"hello world\", value",
                "(\"hello world\", value)",
                "const message = format(\"hello world\", value);",
                "const message = format(\"hello world\", value);\n",
            ]
        );
    }

    #[test]
    fn expansion_preserves_reversed_selection_and_utf8_boundaries() {
        let source = "let 名称 = call(值);\n";
        let start = source.find('值').unwrap();
        let word = expand_selection(source, start, start).expect("expanded unicode word");
        assert_eq!(&source[word.anchor..word.focus], "值");

        let next = expand_selection(source, word.focus, word.anchor).expect("expanded call");
        assert!(next.anchor > next.focus);
        assert_eq!(&source[next.focus..next.anchor], "(值)");

        let clamped = expand_selection("alpha 中文 omega", 8, 8).expect("clamped word");
        assert_eq!(&"alpha 中文 omega"[clamped.anchor..clamped.focus], "中文");
    }

    #[test]
    fn selection_expansion_skips_brackets_inside_strings_and_comments() {
        let source =
            "const text = \"call(not, a, bracket)\"; // ignored { here\nfn run() {\n    value\n}\n";
        let caret = source.find("value").unwrap() + 2;
        let word = expand_selection(source, caret, caret).expect("word");
        let line = expand_selection(source, word.anchor, word.focus).expect("line");
        assert_eq!(
            &source[line.anchor.min(line.focus)..line.anchor.max(line.focus)],
            "    value"
        );
        let full_line = expand_selection(source, line.anchor, line.focus).expect("full line");
        assert_eq!(
            &source[full_line.anchor.min(full_line.focus)..full_line.anchor.max(full_line.focus)],
            "    value\n"
        );
        let inner =
            expand_selection(source, full_line.anchor, full_line.focus).expect("brace content");
        assert_eq!(
            &source[inner.anchor.min(inner.focus)..inner.anchor.max(inner.focus)],
            "\n    value\n"
        );
        let pair = expand_selection(source, inner.anchor, inner.focus).expect("braces");
        assert_eq!(
            &source[pair.anchor.min(pair.focus)..pair.anchor.max(pair.focus)],
            "{\n    value\n}"
        );
    }

    #[test]
    fn shrink_selection_walks_back_through_containing_syntax() {
        let source = "const message = format(\"hello world\", value);\n";
        let start = 0;
        let end = source.trim_end().len();
        let call = shrink_selection(source, start, end).expect("call");
        assert_eq!(&source[call.anchor..call.focus], "(\"hello world\", value)");
        let content = shrink_selection(source, call.anchor, call.focus).expect("call content");
        assert_eq!(
            &source[content.anchor..content.focus],
            "\"hello world\", value"
        );
        let word = shrink_selection(source, content.anchor, content.focus).expect("word");
        assert_eq!(&source[word.anchor..word.focus], "value");
        let caret = shrink_selection(source, word.anchor, word.focus).expect("caret");
        assert_eq!(caret.anchor, caret.focus);
        assert!(shrink_selection(source, caret.focus, caret.focus).is_none());

        let line_child = shrink_selection(source, 0, source.len()).expect("contained line");
        assert_eq!(
            &source[line_child.anchor..line_child.focus],
            "const message = format(\"hello world\", value);"
        );
        let call = shrink_selection(source, line_child.anchor, line_child.focus).expect("call");
        assert_eq!(&source[call.anchor..call.focus], "(\"hello world\", value)");

        let quoted = source.find("\"hello world\"").unwrap();
        let quoted_end = quoted + "\"hello world\"".len();
        let content = shrink_selection(source, quoted, quoted_end).expect("quoted content");
        assert_eq!(&source[content.anchor..content.focus], "hello world");
        let word = shrink_selection(source, content.anchor, content.focus).expect("word");
        assert_eq!(&source[word.anchor..word.focus], "world");
        let caret = shrink_selection(source, word.anchor, word.focus).expect("caret");
        assert_eq!(caret.anchor, caret.focus);
        assert!(shrink_selection(source, caret.focus, caret.focus).is_none());
    }

    #[test]
    fn expand_selection_handles_empty_and_complete_documents() {
        assert!(expand_selection("", 0, 0).is_none());
        assert!(expand_selection("alpha", 0, 5).is_none());

        let end = expand_selection("alpha", 5, 5).expect("word ending at caret");
        assert_eq!((end.anchor, end.focus), (0, 5));
        assert!(expand_selection("alpha", end.anchor, end.focus).is_none());
    }

    #[test]
    fn expand_line_selection_selects_whole_lines_and_extends_downward() {
        let source = "alpha\r\nbeta\r\ngamma";
        let first = expand_line_selection(source, 2, 2);
        assert_eq!((first.anchor, first.focus), (0, 7));
        assert_eq!(&source[first.anchor..first.focus], "alpha\r\n");

        let second = expand_line_selection(source, first.anchor, first.focus);
        assert_eq!((second.anchor, second.focus), (0, 13));
        assert_eq!(&source[second.anchor..second.focus], "alpha\r\nbeta\r\n");

        let last = expand_line_selection(source, second.anchor, second.focus);
        assert_eq!((last.anchor, last.focus), (0, source.len()));
        assert_eq!(expand_line_selection(source, last.anchor, last.focus), last);

        let reversed = expand_line_selection(source, 10, 2);
        assert_eq!((reversed.anchor, reversed.focus), (0, 13));

        let final_line = expand_line_selection(source, 15, 15);
        assert_eq!((final_line.anchor, final_line.focus), (13, source.len()));

        let trailing = "alpha\n";
        assert_eq!(
            expand_line_selection(trailing, 2, 2),
            TextSelectionRange {
                anchor: 0,
                focus: 6
            }
        );
        assert_eq!(
            expand_line_selection(trailing, 0, 6),
            TextSelectionRange {
                anchor: 0,
                focus: 6
            }
        );
        assert_eq!(
            expand_line_selection("", 4, 4),
            TextSelectionRange {
                anchor: 0,
                focus: 0
            }
        );

        let unicode = "你好\n世界\n";
        let expanded = expand_line_selection(unicode, 4, 4);
        assert_eq!((expanded.anchor, expanded.focus), (0, 7));
        assert_eq!(&unicode[expanded.anchor..expanded.focus], "你好\n");
    }

    #[test]
    fn selected_line_end_positions_follow_line_end_rules() {
        let source = "alpha\nbeta\ngamma";
        assert!(selected_line_end_positions(source, 2, 2).is_empty());
        assert_eq!(selected_line_end_positions(source, 0, 11), vec![5, 10]);
        assert_eq!(selected_line_end_positions(source, 1, 8), vec![5, 8]);
        assert_eq!(selected_line_end_positions(source, 11, 2), vec![5, 10]);
        assert_eq!(
            selected_line_end_positions(source, 0, source.len()),
            vec![5, 10, source.len()]
        );
        assert_eq!(selected_line_end_positions("alpha\n", 0, 6), vec![5]);
        assert!(selected_line_end_positions("", 0, 0).is_empty());

        let crlf = "one\r\ntwo\r\nthree";
        assert_eq!(selected_line_end_positions(crlf, 0, 5), vec![3]);
        assert_eq!(
            selected_line_end_positions(crlf, 0, crlf.len()),
            vec![3, 8, crlf.len()]
        );
    }

    #[test]
    fn column_selection_steps_vertically_across_unicode_lines_and_shrinks_back() {
        let selection = |anchor, focus| TextSelectionRange { anchor, focus };
        let source = "alpha\nbeta\n你好世界\nlast";
        let first = step_column_selection(source, &[selection(2, 2)], 1, None);
        let ColumnSelectionStep::Applied { state, selections } = first else {
            panic!("expected a column selection");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 0,
                end_line: 1,
                anchor_column: 2,
                focus_column: 2,
            })
        );
        assert_eq!(selections, vec![selection(8, 8), selection(2, 2)]);

        let ColumnSelectionStep::Applied { state, selections } =
            step_column_selection(source, &selections, 1, state)
        else {
            panic!("expected a second line");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 0,
                end_line: 2,
                anchor_column: 2,
                focus_column: 2,
            })
        );
        assert_eq!(
            selections,
            vec![selection(17, 17), selection(2, 2), selection(8, 8)]
        );

        let ColumnSelectionStep::Applied { state, selections } =
            step_column_selection(source, &selections, 1, state)
        else {
            panic!("expected the final line");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 0,
                end_line: 3,
                anchor_column: 2,
                focus_column: 2,
            })
        );
        assert_eq!(
            selections,
            vec![
                selection(26, 26),
                selection(2, 2),
                selection(8, 8),
                selection(17, 17)
            ]
        );
        assert_eq!(
            step_column_selection(source, &selections, 1, state),
            ColumnSelectionStep::AtBoundary
        );

        let ColumnSelectionStep::Applied {
            state: upward,
            selections: upward_selections,
        } = step_column_selection(source, &[selection(8, 8)], -1, None)
        else {
            panic!("expected an upward column selection");
        };
        assert_eq!(
            upward,
            Some(ColumnSelectionState {
                anchor_line: 1,
                end_line: 0,
                anchor_column: 2,
                focus_column: 2,
            })
        );
        assert_eq!(upward_selections, vec![selection(2, 2), selection(8, 8)]);
        assert_eq!(
            step_column_selection(source, &upward_selections, -1, upward),
            ColumnSelectionStep::AtBoundary
        );
        assert_eq!(
            step_column_selection(source, &upward_selections, 1, upward),
            ColumnSelectionStep::Applied {
                state: None,
                selections: vec![selection(8, 8)],
            }
        );
    }

    #[test]
    fn column_selection_tracks_horizontal_width_unicode_offsets_and_reversed_ranges() {
        let selection = |anchor, focus| TextSelectionRange { anchor, focus };
        let source = "a😀bc\nx😀yz\nlonger";
        let previous = ColumnSelectionState {
            anchor_line: 0,
            end_line: 1,
            anchor_column: 1,
            focus_column: 1,
        };
        let extended = step_column_selection(
            source,
            &[selection(9, 13), selection(1, 5)],
            1,
            Some(previous),
        );
        assert_eq!(
            extended,
            ColumnSelectionStep::Applied {
                state: Some(ColumnSelectionState {
                    anchor_line: 0,
                    end_line: 2,
                    anchor_column: 1,
                    focus_column: 2,
                }),
                selections: vec![selection(17, 18), selection(1, 5), selection(9, 13)],
            }
        );

        let reversed = step_column_selection(source, &[selection(13, 9), selection(5, 1)], 1, None);
        assert_eq!(
            reversed,
            ColumnSelectionStep::Applied {
                state: Some(ColumnSelectionState {
                    anchor_line: 0,
                    end_line: 2,
                    anchor_column: 2,
                    focus_column: 1,
                }),
                selections: vec![selection(18, 17), selection(5, 1), selection(13, 9)],
            }
        );
    }

    #[test]
    fn column_selection_tolerates_newline_overflow_when_short_rows_are_widened() {
        let selection = |anchor, focus| TextSelectionRange { anchor, focus };
        let source = "abcdefgh\nab\nabcdefgh\nabcdefgh";
        let previous = ColumnSelectionState {
            anchor_line: 0,
            end_line: 2,
            anchor_column: 4,
            focus_column: 4,
        };
        let outcome = step_column_selection(
            source,
            &[selection(16, 17), selection(4, 5), selection(11, 12)],
            1,
            Some(previous),
        );
        assert_eq!(
            outcome,
            ColumnSelectionStep::Applied {
                state: Some(ColumnSelectionState {
                    anchor_line: 0,
                    end_line: 3,
                    anchor_column: 4,
                    focus_column: 5,
                }),
                selections: vec![
                    selection(25, 26),
                    selection(4, 5),
                    selection(11, 11),
                    selection(16, 17)
                ],
            }
        );
    }

    #[test]
    fn column_selection_preserves_requested_columns_across_shorter_lines() {
        let selection = |anchor, focus| TextSelectionRange { anchor, focus };
        let source = "abcdefgh\nab\nabcdefgh";
        let ColumnSelectionStep::Applied { state, selections } =
            step_column_selection(source, &[selection(6, 6)], 1, None)
        else {
            panic!("expected column selection");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 0,
                end_line: 1,
                anchor_column: 6,
                focus_column: 6,
            })
        );
        assert_eq!(selections, vec![selection(11, 11), selection(6, 6)]);

        let ColumnSelectionStep::Applied { state, selections } =
            step_column_selection(source, &selections, 1, state)
        else {
            panic!("expected the short line to keep the requested column");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 0,
                end_line: 2,
                anchor_column: 6,
                focus_column: 6,
            })
        );
        assert_eq!(
            selections,
            vec![selection(18, 18), selection(6, 6), selection(11, 11)]
        );
    }

    #[test]
    fn column_selection_rejects_non_rectangular_carets_and_restarts_from_single_selections() {
        let selection = |anchor, focus| TextSelectionRange { anchor, focus };
        let source = "abcd\nabcd\nabcd";
        assert_eq!(
            step_column_selection(source, &[selection(0, 0), selection(10, 10)], 1, None),
            ColumnSelectionStep::NotRectangular
        );
        assert_eq!(
            step_column_selection(source, &[selection(0, 0), selection(2, 2)], 1, None),
            ColumnSelectionStep::NotRectangular
        );

        let multiline = "one\ntwo\nthree";
        let ColumnSelectionStep::Applied { state, selections } =
            step_column_selection(multiline, &[selection(0, 8)], -1, None)
        else {
            panic!("a single multi-line selection restarts from its focus");
        };
        assert_eq!(
            state,
            Some(ColumnSelectionState {
                anchor_line: 2,
                end_line: 1,
                anchor_column: 0,
                focus_column: 0,
            })
        );
        assert_eq!(selections, vec![selection(4, 4), selection(8, 8)]);

        assert_eq!(
            step_column_selection("", &[selection(0, 0)], 1, None),
            ColumnSelectionStep::AtBoundary
        );
        assert_eq!(
            step_column_selection("top", &[selection(0, 0)], -1, None),
            ColumnSelectionStep::AtBoundary
        );
        assert_eq!(
            step_column_selection("bottom", &[selection(6, 6)], 1, None),
            ColumnSelectionStep::AtBoundary
        );
    }
}
