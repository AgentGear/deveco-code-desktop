//! Conservative, token-aware source formatter for TypeScript and JavaScript.
//!
//! The formatter only rewrites whitespace. It never inserts or removes line breaks, so
//! automatic semicolon insertion and multi-line template literals cannot change meaning.
//! Lines that overlap a multi-line token (template literal or block comment) are kept
//! byte-for-byte.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatOptions {
    pub tab_width: usize,
    pub use_tabs: bool,
}

impl Default for FormatOptions {
    fn default() -> Self {
        Self {
            tab_width: 4,
            use_tabs: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FormatResult {
    pub text: String,
    pub changed: bool,
}

pub fn format_source(source: &str, options: FormatOptions) -> FormatResult {
    let options = FormatOptions {
        tab_width: options.tab_width.clamp(1, 8),
        use_tabs: options.use_tabs,
    };
    let tokens = lex(source);
    if tokens.is_empty() {
        return FormatResult {
            text: source.to_owned(),
            changed: false,
        };
    }
    let matching = match_brackets(&tokens);
    let flags = classify_question_colons(&tokens);

    let trailing_newline = source.ends_with('\n');
    let raw_lines: Vec<&str> = source.split('\n').collect();
    let line_count = if trailing_newline {
        raw_lines.len() - 1
    } else {
        raw_lines.len()
    };
    if line_count == 0 {
        return FormatResult {
            text: source.to_owned(),
            changed: false,
        };
    }
    let mut line_starts = Vec::with_capacity(line_count);
    let mut cursor = 0usize;
    for _ in 0..line_count {
        line_starts.push(cursor);
        cursor = source[cursor..]
            .find('\n')
            .map(|offset| cursor + offset + 1)
            .unwrap_or(source.len());
    }

    let mut line_tokens: Vec<Vec<usize>> = vec![Vec::new(); line_count];
    for (index, token) in tokens.iter().enumerate() {
        if token.line < line_count {
            line_tokens[token.line].push(index);
        }
    }
    let mut verbatim = vec![false; line_count];
    for token in &tokens {
        if token.end_line > token.line {
            let end = token.end_line.min(line_count - 1);
            if let Some(range) = verbatim.get_mut(token.line..=end) {
                range.fill(true);
            }
        }
    }

    let mut state = IndentState::default();
    let mut output_lines = Vec::with_capacity(line_count);
    for line in 0..line_count {
        let indices = &line_tokens[line];
        let body = raw_lines[line]
            .strip_suffix('\r')
            .unwrap_or(raw_lines[line]);
        if verbatim[line] {
            output_lines.push(body.to_owned());
            let level = indent_level(&state, indices, &tokens, &flags);
            update_state(&mut state, indices, &tokens, &matching, level);
            continue;
        }
        if indices.is_empty() {
            output_lines.push(String::new());
            update_state(&mut state, indices, &tokens, &matching, 0);
            continue;
        }
        let level = indent_level(&state, indices, &tokens, &flags);
        let frames_at_start = state.frames.len();
        let is_member_chain = indices.first().is_some_and(|&index| {
            matches!(
                tokens[index].kind,
                TokenKind::Dot | TokenKind::OptionalChain
            )
        });
        if is_member_chain {
            if !matches!(state.chain_context, Some((depth, _)) if depth == frames_at_start) {
                state.chain_context = Some((frames_at_start, level));
            }
        } else if matches!(state.chain_context, Some((depth, _)) if depth == frames_at_start) {
            state.chain_context = None;
        }
        let indent = if options.use_tabs {
            "\t".repeat(level)
        } else {
            " ".repeat(level * options.tab_width)
        };
        let content = format_line(source, indices, &tokens, &matching, &flags);
        output_lines.push(format!("{indent}{content}"));
        update_state(&mut state, indices, &tokens, &matching, level);
    }

    let line_ending = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut output = output_lines.join(line_ending);
    if trailing_newline {
        output.push_str(line_ending);
    }
    let changed = output != source;
    FormatResult {
        text: output,
        changed,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TokenKind {
    Identifier,
    Number,
    String,
    Regex,
    LineComment,
    BlockComment,
    OpenParen,
    CloseParen,
    OpenBracket,
    CloseBracket,
    OpenBrace,
    CloseBrace,
    Comma,
    Semicolon,
    Colon,
    Dot,
    OptionalChain,
    Ellipsis,
    Question,
    Bang,
    At,
    Hash,
    Operator,
}

#[derive(Clone, Debug)]
struct Token<'a> {
    kind: TokenKind,
    text: &'a str,
    start: usize,
    end: usize,
    line: usize,
    end_line: usize,
}

const MULTI_OPERATORS: &[&str] = &[
    ">>>=", "===", "!==", "**=", "<<=", ">>=", ">>>", "&&=", "||=", "??=", "...", "=>", "==", "!=",
    "<=", ">=", "&&", "||", "??", "?.", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=",
    "<<", ">>", "**",
];

fn lex(source: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut index = 0usize;
    let mut line = 0usize;
    let mut regex_allowed = true;
    let mut angle_candidates = 0usize;

    while index < source.len() {
        let character = source[index..].chars().next().expect("character boundary");
        if character.is_whitespace() {
            if character == '\n' {
                line += 1;
            }
            index += character.len_utf8();
            continue;
        }
        if source[index..].starts_with("//") {
            let start = index;
            while index < source.len() {
                let next = source[index..].chars().next().expect("character boundary");
                if next == '\n' {
                    break;
                }
                index += next.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::LineComment,
                text: &source[start..index],
                start,
                end: index,
                line,
                end_line: line,
            });
            continue;
        }
        if source[index..].starts_with("/*") {
            let start = index;
            let start_line = line;
            index += 2;
            while index < source.len() {
                if source[index..].starts_with("*/") {
                    index += 2;
                    break;
                }
                let next = source[index..].chars().next().expect("character boundary");
                if next == '\n' {
                    line += 1;
                }
                index += next.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::BlockComment,
                text: &source[start..index],
                start,
                end: index,
                line: start_line,
                end_line: line,
            });
            continue;
        }
        if character == '\'' || character == '"' {
            let start = index;
            let start_line = line;
            index += character.len_utf8();
            while index < source.len() {
                let next = source[index..].chars().next().expect("character boundary");
                if next == '\\' {
                    index += next.len_utf8();
                    if index < source.len() {
                        let escaped = source[index..].chars().next().expect("character boundary");
                        if escaped == '\n' {
                            line += 1;
                        }
                        index += escaped.len_utf8();
                    }
                    continue;
                }
                if next == '\n' {
                    break;
                }
                index += next.len_utf8();
                if next == character {
                    break;
                }
            }
            tokens.push(Token {
                kind: TokenKind::String,
                text: &source[start..index],
                start,
                end: index,
                line: start_line,
                end_line: line,
            });
            regex_allowed = false;
            continue;
        }
        if character == '`' {
            let start = index;
            let start_line = line;
            let end = scan_template(source, index);
            line += source[start..end]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count();
            index = end;
            tokens.push(Token {
                kind: TokenKind::String,
                text: &source[start..end],
                start,
                end,
                line: start_line,
                end_line: line,
            });
            regex_allowed = false;
            continue;
        }
        if character == '/'
            && regex_allowed
            && let Some(end) = scan_regex(source, index)
        {
            let start = index;
            index = end;
            tokens.push(Token {
                kind: TokenKind::Regex,
                text: &source[start..end],
                start,
                end,
                line,
                end_line: line,
            });
            regex_allowed = false;
            continue;
        }
        if character.is_ascii_digit() {
            let start = index;
            index += character.len_utf8();
            while index < source.len() {
                let next = source[index..].chars().next().expect("character boundary");
                if !(next.is_alphanumeric() || matches!(next, '.' | '_' | 'x' | 'X')) {
                    break;
                }
                index += next.len_utf8();
            }
            tokens.push(Token {
                kind: TokenKind::Number,
                text: &source[start..index],
                start,
                end: index,
                line,
                end_line: line,
            });
            regex_allowed = false;
            continue;
        }
        if character.is_alphabetic() || character == '_' || character == '$' {
            let start = index;
            index += character.len_utf8();
            while index < source.len() {
                let next = source[index..].chars().next().expect("character boundary");
                if !(next.is_alphanumeric() || next == '_' || next == '$') {
                    break;
                }
                index += next.len_utf8();
            }
            let text = &source[start..index];
            tokens.push(Token {
                kind: TokenKind::Identifier,
                text,
                start,
                end: index,
                line,
                end_line: line,
            });
            regex_allowed = matches!(
                text,
                "return"
                    | "case"
                    | "throw"
                    | "typeof"
                    | "void"
                    | "delete"
                    | "in"
                    | "of"
                    | "yield"
                    | "await"
                    | "else"
                    | "do"
                    | "new"
            );
            continue;
        }

        let start = index;
        let mut matched: Option<&str> = None;
        for operator in MULTI_OPERATORS {
            if source[index..].starts_with(operator) {
                matched = Some(operator);
                break;
            }
        }
        let (kind, width) = if let Some(operator) = matched {
            let kind = match operator {
                "?." => TokenKind::OptionalChain,
                "..." => TokenKind::Ellipsis,
                _ => TokenKind::Operator,
            };
            (kind, operator.len())
        } else {
            let kind = match character {
                '(' => TokenKind::OpenParen,
                ')' => TokenKind::CloseParen,
                '[' => TokenKind::OpenBracket,
                ']' => TokenKind::CloseBracket,
                '{' => TokenKind::OpenBrace,
                '}' => TokenKind::CloseBrace,
                ',' => TokenKind::Comma,
                ';' => TokenKind::Semicolon,
                ':' => TokenKind::Colon,
                '.' => TokenKind::Dot,
                '?' => TokenKind::Question,
                '!' => TokenKind::Bang,
                '@' => TokenKind::At,
                '#' => TokenKind::Hash,
                _ => TokenKind::Operator,
            };
            (kind, character.len_utf8())
        };
        index += width;
        let text = &source[start..index];
        if kind == TokenKind::Operator
            && text.starts_with('>')
            && text.contains('=')
            && angle_candidates > 0
            && tokens.last().is_some_and(|previous| previous.end == start)
        {
            let leading = text
                .chars()
                .take_while(|character| *character == '>')
                .count();
            let closing = leading.min(angle_candidates);
            let close_end = start + closing;
            tokens.push(Token {
                kind: TokenKind::Operator,
                text: &source[start..close_end],
                start,
                end: close_end,
                line,
                end_line: line,
            });
            if close_end < index {
                tokens.push(Token {
                    kind: TokenKind::Operator,
                    text: &source[close_end..index],
                    start: close_end,
                    end: index,
                    line,
                    end_line: line,
                });
            }
            angle_candidates -= closing;
            regex_allowed = true;
            continue;
        }
        tokens.push(Token {
            kind,
            text,
            start,
            end: index,
            line,
            end_line: line,
        });
        regex_allowed = match kind {
            TokenKind::Number
            | TokenKind::String
            | TokenKind::Regex
            | TokenKind::CloseParen
            | TokenKind::CloseBracket
            | TokenKind::Dot
            | TokenKind::OptionalChain => false,
            TokenKind::Operator if matches!(text, "++" | "--") => false,
            TokenKind::Identifier => false,
            _ => true,
        };
        if kind == TokenKind::Operator && text.chars().all(|character| character == '>') {
            angle_candidates = angle_candidates.saturating_sub(text.len());
        } else if kind == TokenKind::Operator
            && text == "<"
            && tokens
                .get(tokens.len().saturating_sub(2))
                .is_some_and(|previous| {
                    previous.end == start
                        && matches!(
                            previous.kind,
                            TokenKind::Identifier | TokenKind::CloseParen | TokenKind::CloseBracket
                        )
                })
        {
            angle_candidates = (angle_candidates + 1).min(16);
        }
        if matches!(
            kind,
            TokenKind::CloseParen
                | TokenKind::CloseBracket
                | TokenKind::Semicolon
                | TokenKind::Question
                | TokenKind::Colon
        ) || (kind == TokenKind::Operator && matches!(text, "&&" | "||" | "??" | "=>"))
        {
            angle_candidates = 0;
        }
    }
    tokens
}

fn scan_template(source: &str, start: usize) -> usize {
    let mut index = start + 1;
    let mut expression_depths: Vec<usize> = Vec::new();
    while index < source.len() {
        let character = source[index..].chars().next().expect("character boundary");
        if expression_depths.is_empty() {
            match character {
                '\\' => {
                    index += character.len_utf8();
                    if index < source.len() {
                        index += source[index..]
                            .chars()
                            .next()
                            .expect("character boundary")
                            .len_utf8();
                    }
                }
                '`' => return index + character.len_utf8(),
                '$' if source[index..].starts_with("${") => {
                    expression_depths.push(1);
                    index += 2;
                }
                _ => index += character.len_utf8(),
            }
        } else {
            match character {
                '`' => index = scan_template(source, index),
                '\'' | '"' => {
                    let quote = character;
                    index += character.len_utf8();
                    while index < source.len() {
                        let next = source[index..].chars().next().expect("character boundary");
                        index += next.len_utf8();
                        if next == '\\' {
                            if index < source.len() {
                                index += source[index..]
                                    .chars()
                                    .next()
                                    .expect("character boundary")
                                    .len_utf8();
                            }
                            continue;
                        }
                        if next == quote || next == '\n' {
                            break;
                        }
                    }
                }
                '/' if source[index..].starts_with("//") => {
                    while index < source.len() {
                        let next = source[index..].chars().next().expect("character boundary");
                        if next == '\n' {
                            break;
                        }
                        index += next.len_utf8();
                    }
                }
                '/' if source[index..].starts_with("/*") => {
                    index += 2;
                    while index < source.len() && !source[index..].starts_with("*/") {
                        index += source[index..]
                            .chars()
                            .next()
                            .expect("character boundary")
                            .len_utf8();
                    }
                    index = (index + 2).min(source.len());
                }
                '{' => {
                    if let Some(depth) = expression_depths.last_mut() {
                        *depth += 1;
                    }
                    index += 1;
                }
                '}' => {
                    index += 1;
                    let closed = if let Some(depth) = expression_depths.last_mut() {
                        *depth = depth.saturating_sub(1);
                        *depth == 0
                    } else {
                        false
                    };
                    if closed {
                        expression_depths.pop();
                    }
                }
                _ => index += character.len_utf8(),
            }
        }
    }
    source.len()
}

fn scan_regex(source: &str, start: usize) -> Option<usize> {
    let mut index = start + 1;
    let mut in_class = false;
    while index < source.len() {
        let character = source[index..].chars().next().expect("character boundary");
        if character == '\n' {
            return None;
        }
        index += character.len_utf8();
        match character {
            '\\' => {
                if index < source.len() {
                    let next = source[index..].chars().next().expect("character boundary");
                    if next == '\n' {
                        return None;
                    }
                    index += next.len_utf8();
                }
            }
            '[' => in_class = true,
            ']' => in_class = false,
            '/' if !in_class => {
                while index < source.len() {
                    let flag = source[index..].chars().next().expect("character boundary");
                    if !flag.is_alphabetic() {
                        break;
                    }
                    index += flag.len_utf8();
                }
                return Some(index);
            }
            _ => {}
        }
    }
    None
}

fn match_brackets(tokens: &[Token<'_>]) -> Vec<Option<usize>> {
    let mut matching = vec![None; tokens.len()];
    let mut stack: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::OpenParen | TokenKind::OpenBracket | TokenKind::OpenBrace => {
                stack.push(index);
            }
            TokenKind::CloseParen | TokenKind::CloseBracket | TokenKind::CloseBrace => {
                let Some(&open) = stack.last() else {
                    continue;
                };
                let expected = match tokens[open].kind {
                    TokenKind::OpenParen => TokenKind::CloseParen,
                    TokenKind::OpenBracket => TokenKind::CloseBracket,
                    TokenKind::OpenBrace => TokenKind::CloseBrace,
                    _ => continue,
                };
                if expected == token.kind {
                    stack.pop();
                    matching[open] = Some(index);
                    matching[index] = Some(open);
                }
            }
            _ => {}
        }
    }
    matching
}

struct QuestionFlags {
    optional_marker: Vec<bool>,
    ternary_question: Vec<bool>,
    ternary_colon: Vec<bool>,
}

fn classify_question_colons(tokens: &[Token<'_>]) -> QuestionFlags {
    let mut flags = QuestionFlags {
        optional_marker: vec![false; tokens.len()],
        ternary_question: vec![false; tokens.len()],
        ternary_colon: vec![false; tokens.len()],
    };
    for (index, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Question || index == 0 {
            continue;
        }
        let attached = tokens[index - 1].end == token.start
            && matches!(
                tokens[index - 1].kind,
                TokenKind::Identifier | TokenKind::CloseParen | TokenKind::CloseBracket
            );
        let followed_by = tokens.get(index + 1).map(|next| next.kind);
        if attached
            && matches!(
                followed_by,
                Some(
                    TokenKind::Colon
                        | TokenKind::OpenParen
                        | TokenKind::Comma
                        | TokenKind::CloseParen
                        | TokenKind::CloseBracket
                        | TokenKind::Semicolon
                )
            )
        {
            flags.optional_marker[index] = true;
        }
    }
    let mut pending: Vec<(usize, usize)> = Vec::new();
    let mut brace_depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::Question if !flags.optional_marker[index] => {
                pending.push((index, brace_depth));
            }
            TokenKind::Colon => {
                while pending
                    .last()
                    .is_some_and(|(_, depth)| *depth > brace_depth)
                {
                    pending.pop();
                }
                if pending
                    .last()
                    .is_some_and(|(_, depth)| *depth == brace_depth)
                    && let Some((question, _)) = pending.pop()
                {
                    flags.ternary_question[question] = true;
                    flags.ternary_colon[index] = true;
                }
            }
            TokenKind::OpenBrace => brace_depth += 1,
            TokenKind::CloseBrace => brace_depth = brace_depth.saturating_sub(1),
            TokenKind::Semicolon => pending.clear(),
            _ => {}
        }
    }
    flags
}

#[derive(Default)]
struct IndentState {
    frames: Vec<Frame>,
    pending_continuation: bool,
    previous_line_started_closing: bool,
    chain_context: Option<(usize, usize)>,
}

struct Frame {
    kind: FrameKind,
    base_level: usize,
}

enum FrameKind {
    Brace { is_switch: bool, saw_case: bool },
    Paren,
}

fn indent_level(
    state: &IndentState,
    indices: &[usize],
    tokens: &[Token<'_>],
    flags: &QuestionFlags,
) -> usize {
    let first = indices.first().copied();
    let first_token = first.map(|index| &tokens[index]);
    if matches!(
        first_token.map(|token| token.kind),
        Some(TokenKind::CloseBrace | TokenKind::CloseParen | TokenKind::CloseBracket)
    ) {
        let mut simulated = state.frames.len();
        let mut base = None;
        for &index in indices {
            match tokens[index].kind {
                TokenKind::CloseBrace | TokenKind::CloseParen | TokenKind::CloseBracket => {
                    if simulated > 0 {
                        simulated -= 1;
                        base = Some(state.frames[simulated].base_level);
                    }
                }
                _ => break,
            }
        }
        return base.unwrap_or(0);
    }
    let mut level = state.frames.last().map_or(0, |frame| frame.base_level + 1);
    let is_case = matches!(
        first_token.map(|token| (token.kind, token.text)),
        Some((TokenKind::Identifier, "case" | "default"))
    );
    if is_case {
        return level;
    }
    if state.frames.last().is_some_and(|frame| {
        matches!(
            frame.kind,
            FrameKind::Brace {
                is_switch: true,
                saw_case: true
            }
        )
    }) {
        level += 1;
    }
    let innermost_is_paren = state
        .frames
        .last()
        .is_some_and(|frame| matches!(frame.kind, FrameKind::Paren));
    if !innermost_is_paren && let Some(token) = first_token {
        let is_member_chain = matches!(token.kind, TokenKind::Dot | TokenKind::OptionalChain);
        if is_member_chain
            && let Some((depth, chain_level)) = state.chain_context
            && depth == state.frames.len()
        {
            return chain_level;
        }
        let starts_member_chain = is_member_chain && !state.previous_line_started_closing;
        let starts_continuation = starts_member_chain
            || (token.kind == TokenKind::Question
                && first.is_some_and(|index| flags.ternary_question[index]))
            || (token.kind == TokenKind::Colon
                && first.is_some_and(|index| flags.ternary_colon[index]))
            || (token.kind == TokenKind::Operator && is_leading_continuation_operator(token.text));
        if starts_continuation || state.pending_continuation {
            level += 1;
        }
    }
    level
}

fn is_switch_brace(tokens: &[Token<'_>], matching: &[Option<usize>], index: usize) -> bool {
    if index == 0 || tokens[index - 1].kind != TokenKind::CloseParen {
        return false;
    }
    let Some(open) = matching[index - 1] else {
        return false;
    };
    open > 0 && tokens[open - 1].kind == TokenKind::Identifier && tokens[open - 1].text == "switch"
}

fn update_state(
    state: &mut IndentState,
    indices: &[usize],
    tokens: &[Token<'_>],
    matching: &[Option<usize>],
    line_level: usize,
) {
    for &index in indices {
        let token = &tokens[index];
        match token.kind {
            TokenKind::OpenBrace => {
                state.frames.push(Frame {
                    kind: FrameKind::Brace {
                        is_switch: is_switch_brace(tokens, matching, index),
                        saw_case: false,
                    },
                    base_level: line_level,
                });
            }
            TokenKind::CloseBrace => {
                if matches!(
                    state.frames.last().map(|frame| &frame.kind),
                    Some(FrameKind::Brace { .. })
                ) {
                    state.frames.pop();
                }
            }
            TokenKind::OpenParen | TokenKind::OpenBracket => {
                state.frames.push(Frame {
                    kind: FrameKind::Paren,
                    base_level: line_level,
                });
            }
            TokenKind::CloseParen | TokenKind::CloseBracket => {
                if matches!(
                    state.frames.last().map(|frame| &frame.kind),
                    Some(FrameKind::Paren)
                ) {
                    state.frames.pop();
                }
            }
            TokenKind::Identifier if matches!(token.text, "case" | "default") => {
                if let Some(Frame {
                    kind:
                        FrameKind::Brace {
                            is_switch: true,
                            saw_case,
                        },
                    ..
                }) = state.frames.last_mut()
                {
                    *saw_case = true;
                }
            }
            _ => {}
        }
    }
    let last_code = indices
        .iter()
        .rev()
        .find(|&&index| {
            !matches!(
                tokens[index].kind,
                TokenKind::LineComment | TokenKind::BlockComment
            )
        })
        .copied();
    state.pending_continuation = last_code.is_some_and(|index| {
        let token = &tokens[index];
        token.kind == TokenKind::Operator && is_trailing_continuation_operator(token.text)
    });
    if let Some(&first) = indices.first() {
        state.previous_line_started_closing = matches!(
            tokens[first].kind,
            TokenKind::CloseBrace | TokenKind::CloseParen | TokenKind::CloseBracket
        );
    }
}

fn is_leading_continuation_operator(text: &str) -> bool {
    matches!(
        text,
        "+" | "-"
            | "*"
            | "/"
            | "%"
            | "**"
            | "&&"
            | "||"
            | "??"
            | "=="
            | "==="
            | "!="
            | "!=="
            | "|"
            | "&"
            | "^"
            | "<<"
            | ">>"
            | ">>>"
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "**="
            | "&&="
            | "||="
            | "??="
            | "&="
            | "|="
            | "^="
    )
}

fn is_trailing_continuation_operator(text: &str) -> bool {
    matches!(
        text,
        "=" | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "**="
            | "&&="
            | "||="
            | "??="
            | "&="
            | "|="
            | "^="
            | "+"
            | "-"
            | "*"
            | "/"
            | "%"
            | "**"
            | "&&"
            | "||"
            | "??"
            | "=="
            | "==="
            | "!="
            | "!=="
            | "|"
            | "&"
            | "^"
            | "<<"
            | ">>"
            | ">>>"
            | "<"
            | ">"
            | "=>"
            | "?"
    )
}

fn is_spaced_operator(text: &str) -> bool {
    matches!(
        text,
        "=" | "=>"
            | "=="
            | "==="
            | "!="
            | "!=="
            | "<="
            | ">="
            | "&&"
            | "||"
            | "??"
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "**="
            | "&&="
            | "||="
            | "??="
            | "&="
            | "|="
            | "^="
    )
}

fn is_word_kind(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::Identifier | TokenKind::Number | TokenKind::String | TokenKind::Regex
    )
}

enum Gap {
    None,
    One,
    Keep,
}

fn desired_gap(
    tokens: &[Token<'_>],
    left_index: usize,
    right_index: usize,
    original: &str,
    matching: &[Option<usize>],
    flags: &QuestionFlags,
) -> Gap {
    let left = &tokens[left_index];
    let right = &tokens[right_index];
    let left_kind = left.kind;
    let right_kind = right.kind;

    if left_kind == TokenKind::LineComment || right_kind == TokenKind::LineComment {
        return Gap::Keep;
    }
    if right_kind == TokenKind::BlockComment {
        if left_kind == TokenKind::BlockComment {
            return Gap::Keep;
        }
        if matches!(left_kind, TokenKind::OpenParen | TokenKind::OpenBracket) {
            return Gap::None;
        }
        if matches!(
            left_kind,
            TokenKind::Semicolon
                | TokenKind::CloseBrace
                | TokenKind::Comma
                | TokenKind::CloseParen
                | TokenKind::CloseBracket
        ) {
            return Gap::One;
        }
        return Gap::Keep;
    }
    if left_kind == TokenKind::BlockComment {
        if matches!(
            right_kind,
            TokenKind::CloseParen
                | TokenKind::CloseBracket
                | TokenKind::CloseBrace
                | TokenKind::Comma
                | TokenKind::Semicolon
                | TokenKind::Dot
                | TokenKind::OptionalChain
        ) {
            return Gap::None;
        }
        let preceded_by_opener = left_index > 0
            && matches!(
                tokens[left_index - 1].kind,
                TokenKind::OpenParen | TokenKind::OpenBracket
            );
        if preceded_by_opener {
            return Gap::None;
        }
        return Gap::One;
    }
    if matches!(right_kind, TokenKind::Comma | TokenKind::Semicolon) {
        return Gap::None;
    }
    if matches!(right_kind, TokenKind::CloseParen | TokenKind::CloseBracket) {
        return Gap::None;
    }
    if matches!(left_kind, TokenKind::OpenParen | TokenKind::OpenBracket) {
        return Gap::None;
    }
    if matches!(
        left_kind,
        TokenKind::Dot | TokenKind::OptionalChain | TokenKind::Ellipsis
    ) {
        return Gap::None;
    }
    if matches!(right_kind, TokenKind::Dot | TokenKind::OptionalChain) {
        return Gap::None;
    }
    if left_kind == TokenKind::At || left_kind == TokenKind::Hash {
        return Gap::None;
    }
    if is_spaced_operator(left.text) || is_spaced_operator(right.text) {
        return Gap::One;
    }
    if left_kind == TokenKind::Bang || right_kind == TokenKind::Bang {
        return Gap::None;
    }
    if left_kind == TokenKind::Question {
        if flags.optional_marker[left_index] {
            return Gap::None;
        }
        if flags.ternary_question[left_index] {
            return Gap::One;
        }
        return Gap::Keep;
    }
    if right_kind == TokenKind::Question {
        if flags.optional_marker[right_index] {
            return Gap::None;
        }
        if flags.ternary_question[right_index] {
            return Gap::One;
        }
        return Gap::Keep;
    }
    if right_kind == TokenKind::Colon {
        if flags.ternary_colon[right_index] {
            return Gap::One;
        }
        return Gap::None;
    }
    if left_kind == TokenKind::Colon {
        return Gap::One;
    }
    if right_kind == TokenKind::OpenBrace {
        if matches!(
            left_kind,
            TokenKind::OpenParen | TokenKind::OpenBracket | TokenKind::OpenBrace
        ) {
            return Gap::None;
        }
        if matches!(
            left_kind,
            TokenKind::Identifier | TokenKind::CloseParen | TokenKind::CloseBracket
        ) {
            return Gap::One;
        }
        return Gap::Keep;
    }
    if left_kind == TokenKind::OpenBrace {
        if let Some(close) = matching[left_index] {
            if close == right_index {
                return Gap::None;
            }
            if tokens[close].line == left.line {
                return Gap::One;
            }
        }
        return Gap::Keep;
    }
    if right_kind == TokenKind::CloseBrace {
        if let Some(open) = matching[right_index] {
            if open == left_index {
                return Gap::None;
            }
            if tokens[open].line == right.line {
                return Gap::One;
            }
        }
        return Gap::Keep;
    }
    if right_kind == TokenKind::OpenParen {
        if left_kind == TokenKind::Identifier {
            if matches!(
                left.text,
                "if" | "for" | "while" | "switch" | "catch" | "with"
            ) {
                return Gap::One;
            }
            if matches!(
                left.text,
                "function"
                    | "async"
                    | "return"
                    | "typeof"
                    | "await"
                    | "yield"
                    | "new"
                    | "delete"
                    | "void"
                    | "throw"
                    | "in"
                    | "of"
                    | "case"
                    | "import"
                    | "export"
            ) {
                return Gap::Keep;
            }
            return Gap::None;
        }
        if matches!(left_kind, TokenKind::CloseParen | TokenKind::CloseBracket) {
            return Gap::None;
        }
        if left_kind == TokenKind::Operator && matches!(left.text, ">" | ">>" | ">>>") {
            return Gap::None;
        }
        return Gap::Keep;
    }
    if matches!(left_kind, TokenKind::CloseParen | TokenKind::CloseBracket)
        && matches!(right_kind, TokenKind::Identifier)
    {
        return Gap::One;
    }
    if left_kind == TokenKind::CloseBrace
        && matches!(right_kind, TokenKind::Identifier)
        && matches!(right.text, "else" | "catch" | "finally" | "while")
    {
        return Gap::One;
    }
    if matches!(left_kind, TokenKind::Comma | TokenKind::Semicolon) {
        return Gap::One;
    }
    if is_word_kind(left_kind) && is_word_kind(right_kind) {
        if original.is_empty() {
            return Gap::Keep;
        }
        return Gap::One;
    }
    Gap::Keep
}

fn format_line(
    source: &str,
    indices: &[usize],
    tokens: &[Token<'_>],
    matching: &[Option<usize>],
    flags: &QuestionFlags,
) -> String {
    let first = indices[0];
    let mut output = String::new();
    let mut cursor = tokens[first].start;
    for pair in indices.windows(2) {
        let left_index = pair[0];
        let right_index = pair[1];
        let left = &tokens[left_index];
        let right = &tokens[right_index];
        let gap = &source[left.end..right.start];
        output.push_str(&source[cursor..left.end]);
        match desired_gap(tokens, left_index, right_index, gap, matching, flags) {
            Gap::None => {}
            Gap::One => output.push(' '),
            Gap::Keep => output.push_str(gap),
        }
        cursor = right.start;
    }
    let last = *indices.last().expect("non-empty line");
    output.push_str(&source[cursor..tokens[last].end]);
    output.trim_end_matches([' ', '\t']).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn format(source: &str) -> String {
        format_source(
            source,
            FormatOptions {
                tab_width: 4,
                use_tabs: false,
            },
        )
        .text
    }

    #[test]
    fn formats_indentation_and_spacing_in_common_typescript() {
        let source = r#"@sealed
@Injectable
class Index{
@field count:number=0
render(){
container(){
label('hi')
.onClick(()=>{this.count+=1})
}
}
}
"#;
        let expected = r#"@sealed
@Injectable
class Index {
    @field count: number = 0
    render() {
        container() {
            label('hi')
                .onClick(() => { this.count += 1 })
        }
    }
}
"#;
        assert_eq!(format(source), expected);
    }

    #[test]
    fn formats_control_flow_switch_and_types() {
        let source = r#"function classify(n:number):string{
switch(n){
case 0:
return 'zero';
default:
return 'other';
}
}
type Box<T=string>={value:T};
interface User{name?:string;age:number}
const value=x?y:z;
const list:Array<string>=[];
const ok=!flag||a&&b;
let count=-1;
count++;
"#;
        let expected = r#"function classify(n: number): string {
    switch (n) {
        case 0:
            return 'zero';
        default:
            return 'other';
    }
}
type Box<T = string> = { value: T };
interface User { name?: string; age: number }
const value = x ? y : z;
const list: Array<string> = [];
const ok = !flag || a && b;
let count = -1;
count++;
"#;
        assert_eq!(format(source), expected);
    }

    #[test]
    fn preserves_templates_comments_regex_and_crlf() {
        let source = "const message = `line one\r\n  line two ${value}`;\r\n/* block\r\n   comment */\r\nconst re = /a{1,2}\\s+/g;\r\nif (ok) {\r\nconst charset = /[},]/;\r\n}\r\n";
        let expected = "const message = `line one\r\n  line two ${value}`;\r\n/* block\r\n   comment */\r\nconst re = /a{1,2}\\s+/g;\r\nif (ok) {\r\n    const charset = /[},]/;\r\n}\r\n";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn preserves_continuation_indentation_and_is_idempotent() {
        let source = r#"const total =
a +
b;
const chained = service
.load()
.then((value) => {
return value;
});
function collect(
first: number,
second: number,
): number {
return first + second;
}
"#;
        let expected = r#"const total =
    a +
    b;
const chained = service
    .load()
    .then((value) => {
        return value;
    });
function collect(
    first: number,
    second: number,
): number {
    return first + second;
}
"#;
        let formatted = format(source);
        assert_eq!(formatted, expected);
        assert_eq!(format(&formatted), formatted);
    }

    #[test]
    fn converts_tabs_and_spaces_according_to_options() {
        let source = "function f() {\nreturn 1;\n}\n";
        let tabs = format_source(
            source,
            FormatOptions {
                tab_width: 2,
                use_tabs: true,
            },
        );
        assert_eq!(tabs.text, "function f() {\n\treturn 1;\n}\n");
        let spaces = format_source(
            &tabs.text,
            FormatOptions {
                tab_width: 2,
                use_tabs: false,
            },
        );
        assert_eq!(spaces.text, "function f() {\n  return 1;\n}\n");
        assert!(spaces.changed);
        assert!(
            !format_source(
                &spaces.text,
                FormatOptions {
                    tab_width: 2,
                    use_tabs: false
                }
            )
            .changed
        );
    }

    #[test]
    fn leaves_already_formatted_and_whitespace_only_sources_unchanged() {
        let formatted = "const value: number = 1;\n";
        assert!(!format_source(formatted, FormatOptions::default()).changed);
        let blank = "   \n\n";
        assert_eq!(format_source(blank, FormatOptions::default()).text, blank);
        assert_eq!(format_source("", FormatOptions::default()).text, "");
    }

    #[test]
    fn indents_callbacks_nested_in_calls_relative_to_their_opener() {
        let source = r#"const task = service.fetch(
resource,
).then((result) => {
return result.items;
});
foo(
    bar(() => {
        run();
    }),
);
"#;
        let expected = r#"const task = service.fetch(
    resource,
).then((result) => {
    return result.items;
});
foo(
    bar(() => {
        run();
    }),
);
"#;
        assert_eq!(format(source), expected);
    }

    #[test]
    fn splits_generic_closers_before_assignment_and_keeps_expression_comparisons() {
        let source = "const list:Array<string>=[];\nconst nested:Array<Record<string, number>>=values;\nif (a<b && c>=d) {\nrun();\n}\n";
        let expected = "const list: Array<string> = [];\nconst nested: Array<Record<string, number>> = values;\nif (a<b && c >= d) {\n    run();\n}\n";
        assert_eq!(format(source), expected);
    }

    #[test]
    fn handles_nested_template_interpolations_and_block_comments_inline() {
        let source =
            "const text=`outer ${`inner ${value}`} end`;\nconst value=1;/*inline*/const other=2;\n";
        let expected = "const text = `outer ${`inner ${value}`} end`;\nconst value = 1; /*inline*/ const other = 2;\n";
        let formatted = format(source);
        assert_eq!(formatted, expected);
        assert_eq!(format(&formatted), formatted);
    }

    #[test]
    fn keeps_blank_line_structure_and_line_count() {
        let source = "function f(){\n\n\nreturn 1;\n}\n";
        let formatted = format(source);
        assert_eq!(formatted, "function f() {\n\n\n    return 1;\n}\n");
        assert_eq!(formatted.lines().count(), source.lines().count());
        assert_eq!(
            source.matches('\n').count(),
            formatted.matches('\n').count()
        );
    }
}
