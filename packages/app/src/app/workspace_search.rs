use std::path::{Path, PathBuf};

use regex::Regex;

use super::find::{self, FindOptions};

#[cfg(test)]
use std::collections::HashMap;

const PREVIEW_CHARS: usize = 180;
const PREVIEW_CONTEXT_CHARS: usize = 32;
const MAX_SCOPE_TEXT_BYTES: usize = 4_096;
const MAX_SCOPE_PATTERNS: usize = 64;
const MAX_SCOPE_PATTERN_CHARS: usize = 256;

#[derive(Clone, Debug, Default)]
pub struct SearchScope {
    includes: GlobRuleSet,
    excludes: GlobRuleSet,
    include_text: String,
    exclude_text: String,
}

impl SearchScope {
    pub fn compile(include: &str, exclude: &str) -> Result<Self, String> {
        Ok(Self {
            includes: GlobRuleSet::compile(include, "包含")?,
            excludes: GlobRuleSet::compile(exclude, "排除")?,
            include_text: include.to_owned(),
            exclude_text: exclude.to_owned(),
        })
    }

    pub fn allows(&self, path: &Path) -> bool {
        let path = path.to_string_lossy().replace('\\', "/");
        let path = path.trim_start_matches("./");
        self.includes.matches(path, true) && !self.excludes.matches(path, false)
    }

    pub fn is_active(&self) -> bool {
        !self.include_text.trim().is_empty() || !self.exclude_text.trim().is_empty()
    }

    pub fn include_text(&self) -> &str {
        &self.include_text
    }

    pub fn exclude_text(&self) -> &str {
        &self.exclude_text
    }
}

#[derive(Clone, Debug, Default)]
struct GlobRuleSet {
    positive: Vec<Regex>,
    negative: Vec<Regex>,
}

impl GlobRuleSet {
    fn compile(input: &str, label: &str) -> Result<Self, String> {
        if input.len() > MAX_SCOPE_TEXT_BYTES {
            return Err(format!("{label}筛选过长，最多 {MAX_SCOPE_TEXT_BYTES} 字节"));
        }
        let patterns =
            split_scope_patterns(input).map_err(|reason| format!("{label}筛选无效：{reason}"))?;
        if patterns.len() > MAX_SCOPE_PATTERNS {
            return Err(format!("{label}筛选最多包含 {MAX_SCOPE_PATTERNS} 个模式"));
        }
        let mut rules = Self::default();
        for pattern in patterns {
            let (negative, glob) = pattern
                .strip_prefix('!')
                .map_or((false, pattern.as_str()), |glob| (true, glob));
            if glob.is_empty() {
                return Err(format!("{label}筛选中的 ! 后缺少模式"));
            }
            let regex = compile_scope_glob(glob)
                .map_err(|reason| format!("{label}模式「{pattern}」无效：{reason}"))?;
            if negative {
                rules.negative.push(regex);
            } else {
                rules.positive.push(regex);
            }
        }
        Ok(rules)
    }

    fn matches(&self, path: &str, default: bool) -> bool {
        if self.negative.iter().any(|pattern| pattern.is_match(path)) {
            return false;
        }
        if self.positive.is_empty() {
            default
        } else {
            self.positive.iter().any(|pattern| pattern.is_match(path))
        }
    }
}

fn split_scope_patterns(input: &str) -> Result<Vec<String>, String> {
    let mut patterns = Vec::new();
    let mut start = 0usize;
    let mut braces = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    for (index, character) in input.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if character == '\\' {
            escaped = true;
            continue;
        }
        match character {
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '{' if !in_class => braces += 1,
            '}' if !in_class => {
                braces = braces
                    .checked_sub(1)
                    .ok_or_else(|| "存在多余的右花括号".to_owned())?;
            }
            ',' if braces == 0 && !in_class => {
                let pattern = input[start..index].trim();
                if !pattern.is_empty() {
                    validate_scope_pattern(pattern)?;
                    patterns.push(pattern.to_owned());
                }
                start = index + 1;
            }
            _ => {}
        }
    }
    if escaped {
        return Err("末尾不能是转义符".to_owned());
    }
    if in_class {
        return Err("方括号未闭合".to_owned());
    }
    if braces != 0 {
        return Err("花括号未闭合".to_owned());
    }
    let pattern = input[start..].trim();
    if !pattern.is_empty() {
        validate_scope_pattern(pattern)?;
        patterns.push(pattern.to_owned());
    }
    Ok(patterns)
}

fn validate_scope_pattern(pattern: &str) -> Result<(), String> {
    let length = pattern.chars().count();
    if length > MAX_SCOPE_PATTERN_CHARS {
        return Err(format!("单个模式最多 {MAX_SCOPE_PATTERN_CHARS} 个字符"));
    }
    Ok(())
}

fn compile_scope_glob(pattern: &str) -> Result<Regex, String> {
    let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
    if pattern.is_empty() {
        return Err("模式不能为空".to_owned());
    }
    let mut pattern = pattern.to_owned();
    if pattern.ends_with('/') {
        pattern.push_str("**");
    }
    let basename_only = !pattern.contains('/');
    let characters = pattern.chars().collect::<Vec<_>>();
    let body = compile_glob_tokens(&characters, 0)?;
    let expression = if basename_only {
        format!("^(?:.*/)?{body}$")
    } else {
        format!("^{body}$")
    };
    Regex::new(&expression).map_err(|_| "无法生成有效的文件模式".to_owned())
}

fn compile_glob_tokens(characters: &[char], depth: usize) -> Result<String, String> {
    if depth > 12 {
        return Err("花括号嵌套过深".to_owned());
    }
    let mut expression = String::new();
    let mut index = 0usize;
    while index < characters.len() {
        match characters[index] {
            '\\' => {
                let Some(character) = characters.get(index + 1).copied() else {
                    return Err("末尾不能是转义符".to_owned());
                };
                push_regex_literal(&mut expression, character);
                index += 2;
            }
            '*' => {
                if characters.get(index + 1) == Some(&'*') {
                    index += 2;
                    if characters.get(index) == Some(&'/') {
                        expression.push_str("(?:.*/)?");
                        index += 1;
                    } else {
                        expression.push_str(".*");
                    }
                } else {
                    expression.push_str("[^/]*");
                    index += 1;
                }
            }
            '?' => {
                expression.push_str("[^/]");
                index += 1;
            }
            '[' => {
                let (class, next) = parse_glob_class(characters, index)?;
                expression.push_str(&class);
                index = next;
            }
            '{' => {
                let (alternatives, next) = parse_brace_alternatives(characters, index)?;
                expression.push_str("(?:");
                for (alternative_index, alternative) in alternatives.iter().enumerate() {
                    if alternative_index > 0 {
                        expression.push('|');
                    }
                    expression.push_str(&compile_glob_tokens(alternative, depth + 1)?);
                }
                expression.push(')');
                index = next;
            }
            '}' | ']' => {
                return Err(format!("存在多余的「{}」", characters[index]));
            }
            character => {
                push_regex_literal(&mut expression, character);
                index += 1;
            }
        }
    }
    Ok(expression)
}

fn parse_glob_class(characters: &[char], start: usize) -> Result<(String, usize), String> {
    let mut index = start + 1;
    let negative = matches!(characters.get(index), Some('!' | '^'));
    if negative {
        index += 1;
    }
    let mut content = Vec::new();
    let mut closed = false;
    while index < characters.len() {
        let character = characters[index];
        if character == ']' && !content.is_empty() {
            closed = true;
            index += 1;
            break;
        }
        if character == '\\' {
            let Some(escaped) = characters.get(index + 1).copied() else {
                return Err("字符类中的转义符缺少字符".to_owned());
            };
            content.push((escaped, true));
            index += 2;
            continue;
        }
        if character == '/' {
            return Err("字符类不能包含路径分隔符 /".to_owned());
        }
        content.push((character, false));
        index += 1;
    }
    if !closed {
        return Err("方括号未闭合".to_owned());
    }
    let mut expression = String::from(if negative { "[^/" } else { "[" });
    for (position, (character, escaped)) in content.iter().copied().enumerate() {
        let is_range = character == '-' && !escaped && position > 0 && position + 1 < content.len();
        if is_range {
            expression.push('-');
        } else if matches!(character, '\\' | '^' | ']' | '[' | '-') {
            expression.push('\\');
            expression.push(character);
        } else {
            expression.push(character);
        }
    }
    expression.push(']');
    Ok((expression, index))
}

fn parse_brace_alternatives(
    characters: &[char],
    start: usize,
) -> Result<(Vec<Vec<char>>, usize), String> {
    let mut alternatives = Vec::new();
    let mut current = Vec::new();
    let mut index = start + 1;
    let mut depth = 0usize;
    let mut in_class = false;
    let mut escaped = false;
    while index < characters.len() {
        let character = characters[index];
        if escaped {
            current.push(character);
            escaped = false;
            index += 1;
            continue;
        }
        if character == '\\' {
            current.push(character);
            escaped = true;
            index += 1;
            continue;
        }
        if in_class {
            current.push(character);
            if character == ']' {
                in_class = false;
            }
            index += 1;
            continue;
        }
        match character {
            '[' => {
                in_class = true;
                current.push(character);
            }
            '{' => {
                depth += 1;
                current.push(character);
            }
            '}' if depth == 0 => {
                alternatives.push(current);
                return Ok((alternatives, index + 1));
            }
            '}' => {
                depth -= 1;
                current.push(character);
            }
            ',' if depth == 0 => {
                alternatives.push(std::mem::take(&mut current));
            }
            _ => current.push(character),
        }
        index += 1;
    }
    Err("花括号未闭合".to_owned())
}

fn push_regex_literal(expression: &mut String, character: char) {
    if matches!(
        character,
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
    ) {
        expression.push('\\');
    }
    expression.push(character);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub preview: String,
    pub preview_match_start: usize,
    pub preview_match_end: usize,
}

#[derive(Debug, Default)]
pub struct SearchOutcome {
    pub matches: Vec<SearchMatch>,
    pub truncated: bool,
}

struct Preview {
    text: String,
    match_start: usize,
    match_end: usize,
}

#[derive(Debug)]
pub struct WorkspaceMatcher {
    regex: Regex,
}

impl WorkspaceMatcher {
    pub fn new(query: &str, options: FindOptions) -> Result<Self, String> {
        match find::compile_pattern(query, options) {
            Ok(Some(regex)) => Ok(Self { regex }),
            Ok(None) => Err("请输入搜索内容".to_owned()),
            Err(error) => Err(format!("正则表达式无效：{error}")),
        }
    }

    pub fn search_text(&self, path: &Path, text: &str, max_results: usize) -> SearchOutcome {
        let mut outcome = SearchOutcome::default();
        let mut line_starts = vec![0usize];
        line_starts.extend(
            text.bytes()
                .enumerate()
                .filter_map(|(index, byte)| (byte == b'\n').then_some(index + 1)),
        );

        for matched in self.regex.find_iter(text) {
            if outcome.matches.len() >= max_results {
                outcome.truncated = true;
                break;
            }
            let line_index = line_starts
                .partition_point(|start| *start <= matched.start())
                .saturating_sub(1);
            let line_start = line_starts[line_index];
            let next_start = line_starts
                .get(line_index + 1)
                .copied()
                .unwrap_or(text.len());
            let mut line_end =
                if next_start > line_start && text.as_bytes().get(next_start - 1) == Some(&b'\n') {
                    next_start - 1
                } else {
                    next_start
                };
            if line_end > line_start && text.as_bytes().get(line_end - 1) == Some(&b'\r') {
                line_end -= 1;
            }
            let line = &text[line_start..line_end];
            let local_start = matched.start().saturating_sub(line_start).min(line.len());
            let local_end = matched
                .end()
                .clamp(line_start, line_end)
                .saturating_sub(line_start);
            let preview = make_preview(line, local_start, local_end);
            outcome.matches.push(SearchMatch {
                path: path.to_path_buf(),
                line: line_index + 1,
                column: line
                    .get(..local_start)
                    .map_or(1, |before| before.chars().count() + 1),
                byte_start: matched.start(),
                byte_end: matched.end(),
                preview: preview.text,
                preview_match_start: preview.match_start,
                preview_match_end: preview.match_end,
            });
        }
        outcome
    }

    #[cfg(test)]
    pub fn search_sources<'a>(
        &self,
        sources: impl IntoIterator<Item = (PathBuf, &'a str)>,
        limit: usize,
    ) -> SearchOutcome {
        let mut outcome = SearchOutcome::default();
        for (path, text) in sources {
            if outcome.matches.len() >= limit {
                outcome.truncated = self.search_text(&path, text, 0).truncated;
                break;
            }
            let remaining = limit - outcome.matches.len();
            let partial = self.search_text(&path, text, remaining);
            outcome.matches.extend(partial.matches);
            if partial.truncated {
                outcome.truncated = true;
                break;
            }
        }
        outcome
    }
}

#[cfg(test)]
pub fn choose_text<'a>(buffers: &HashMap<PathBuf, &'a str>, path: &Path, disk: &'a str) -> &'a str {
    buffers.get(path).copied().unwrap_or(disk)
}

fn make_preview(line: &str, match_start: usize, match_end: usize) -> Preview {
    let mut byte_starts = line
        .char_indices()
        .map(|(byte, _)| byte)
        .collect::<Vec<_>>();
    byte_starts.push(line.len());
    let char_index = |byte: usize| {
        byte_starts
            .partition_point(|start| *start <= byte.min(line.len()))
            .saturating_sub(1)
    };
    let match_start_char = char_index(match_start);
    let match_end_char = char_index(match_end.max(match_start));
    let char_count = byte_starts.len() - 1;
    let window_start = match_start_char.saturating_sub(PREVIEW_CONTEXT_CHARS);
    let leading_ellipsis = window_start > 0;
    let prefix_bytes = if leading_ellipsis { "…".len() } else { 0 };
    let window_end = (window_start + PREVIEW_CHARS.saturating_sub(prefix_bytes)).min(char_count);
    let trailing_ellipsis = window_end < char_count;
    let piece_start = byte_starts[window_start];
    let piece_end = byte_starts[window_end];

    let mut text = String::with_capacity(piece_end - piece_start + prefix_bytes + 3);
    if leading_ellipsis {
        text.push('…');
    }
    let content_start = text.len();
    text.push_str(&line[piece_start..piece_end]);
    if trailing_ellipsis {
        text.push('…');
    }

    let visible_start = match_start_char.clamp(window_start, window_end);
    let visible_end = match_end_char.clamp(visible_start, window_end);
    Preview {
        text,
        match_start: content_start + byte_starts[visible_start] - piece_start,
        match_end: content_start + byte_starts[visible_end] - piece_start,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(case_sensitive: bool, whole_word: bool, regex: bool) -> FindOptions {
        FindOptions {
            case_sensitive,
            whole_word,
            regex,
        }
    }

    #[test]
    fn finds_every_match_on_the_same_line_with_columns() {
        let matcher = WorkspaceMatcher::new("foo", FindOptions::default()).unwrap();
        let text = "let foo = foo;\nlet x = foo;\n";
        let outcome = matcher.search_text(Path::new("src/main.ts"), text, 20);

        assert_eq!(outcome.matches.len(), 3);
        assert_eq!(
            outcome
                .matches
                .iter()
                .map(|hit| (hit.line, hit.column))
                .collect::<Vec<_>>(),
            [(1, 5), (1, 11), (2, 9)]
        );
        assert_eq!(
            outcome
                .matches
                .iter()
                .map(|hit| &text[hit.byte_start..hit.byte_end])
                .collect::<Vec<_>>(),
            ["foo", "foo", "foo"]
        );
    }

    #[test]
    fn applies_case_whole_word_and_regex_options() {
        let narrowed = options(true, true, false);
        let matcher = WorkspaceMatcher::new("one", narrowed).unwrap();
        let outcome = matcher.search_text(Path::new("a.txt"), "one stone ONE one", 20);
        assert_eq!(
            outcome
                .matches
                .iter()
                .map(|hit| hit.column)
                .collect::<Vec<_>>(),
            [1, 15]
        );

        let regex_matcher =
            WorkspaceMatcher::new(r"item-(\d+)", options(true, false, true)).unwrap();
        let outcome = regex_matcher.search_text(Path::new("a.txt"), "item-12 item-34", 20);
        assert_eq!(
            outcome
                .matches
                .iter()
                .map(|hit| &"item-12 item-34"[hit.byte_start..hit.byte_end])
                .collect::<Vec<_>>(),
            ["item-12", "item-34"]
        );
    }

    #[test]
    fn reports_invalid_regex_and_treats_plain_metacharacters_literally() {
        let error = WorkspaceMatcher::new("(", options(false, false, true)).unwrap_err();
        assert!(error.contains("正则表达式无效"));

        let matcher = WorkspaceMatcher::new("(", FindOptions::default()).unwrap();
        let outcome = matcher.search_text(Path::new("a.txt"), "a ( b", 20);
        assert_eq!(outcome.matches.len(), 1);
        assert_eq!(outcome.matches[0].column, 3);
    }

    #[test]
    fn limits_results_and_reports_only_real_truncation() {
        let matcher = WorkspaceMatcher::new("hit", FindOptions::default()).unwrap();
        let text = "hit\nhit\nhit\nhit\n";
        let exact = matcher.search_text(Path::new("a.txt"), text, 4);
        assert_eq!(exact.matches.len(), 4);
        assert!(!exact.truncated);

        let limited = matcher.search_text(Path::new("a.txt"), text, 3);
        assert_eq!(limited.matches.len(), 3);
        assert!(limited.truncated);

        let sources = matcher.search_sources(
            [
                (PathBuf::from("a.txt"), "hit"),
                (PathBuf::from("b.txt"), "hit hit"),
            ],
            2,
        );
        assert_eq!(sources.matches.len(), 2);
        assert!(sources.truncated);
    }

    #[test]
    fn preview_highlights_the_match_after_unicode_safe_truncation() {
        let line = format!("{}目标{}", "a".repeat(100), "b".repeat(400));
        let start = 100;
        let end = start + "目标".len();
        let preview = make_preview(&line, start, end);

        assert!(preview.text.starts_with('…'));
        assert!(preview.text.ends_with('…'));
        assert_eq!(
            &preview.text[preview.match_start..preview.match_end],
            "目标"
        );

        let matcher = WorkspaceMatcher::new("命", FindOptions::default()).unwrap();
        let outcome = matcher.search_text(Path::new("中文.txt"), "第一行\n这里命中", 20);
        assert_eq!(outcome.matches[0].line, 2);
        assert_eq!(outcome.matches[0].column, 3);
        assert_eq!(
            &outcome.matches[0].preview
                [outcome.matches[0].preview_match_start..outcome.matches[0].preview_match_end],
            "命"
        );
    }

    #[test]
    fn dirty_buffers_override_the_disk_snapshot() {
        let path = PathBuf::from("src/main.ts");
        let mut buffers = HashMap::new();
        buffers.insert(path.clone(), "unsaved buffer");

        assert_eq!(
            choose_text(&buffers, &path, "disk snapshot"),
            "unsaved buffer"
        );
        assert_eq!(
            choose_text(&buffers, Path::new("src/other.ts"), "disk snapshot"),
            "disk snapshot"
        );
    }

    #[test]
    fn scope_filters_workspace_paths_with_include_exclude_and_negation() {
        let scope = SearchScope::compile("src/**, *.md, !**/draft.md", "**/generated/**, *.min.js")
            .unwrap();

        assert!(scope.allows(Path::new("src/main.ts")));
        assert!(scope.allows(Path::new("docs/README.md")));
        assert!(!scope.allows(Path::new("lib/main.ts")));
        assert!(!scope.allows(Path::new("src/draft.md")));
        assert!(!scope.allows(Path::new("src/generated/api.ts")));
        assert!(!scope.allows(Path::new("vendor/app.min.js")));
        assert!(scope.is_active());
        assert_eq!(scope.include_text(), "src/**, *.md, !**/draft.md");
        assert_eq!(scope.exclude_text(), "**/generated/**, *.min.js");
    }

    #[test]
    fn scope_supports_globs_braces_character_classes_and_directory_prefixes() {
        let typed = SearchScope::compile("src/**/*.{ts,tsx}", "").unwrap();
        assert!(typed.allows(Path::new("src/main.ts")));
        assert!(typed.allows(Path::new("src/ui/App.tsx")));
        assert!(!typed.allows(Path::new("src/ui/App.js")));
        assert!(!typed.allows(Path::new("tests/main.ts")));

        let prefixed = SearchScope::compile("src/", "").unwrap();
        assert!(prefixed.allows(Path::new("src/lib/main.ts")));
        assert!(!prefixed.allows(Path::new("src-old/main.ts")));

        let classes = SearchScope::compile("**/[!t]ile?.[ch]", "").unwrap();
        assert!(classes.allows(Path::new("nested/file1.c")));
        assert!(!classes.allows(Path::new("nested/tile1.c")));
        assert!(!classes.allows(Path::new("nested/file10.c")));

        let root = SearchScope::compile("**/*.rs", "").unwrap();
        assert!(root.allows(Path::new("main.rs")));
        assert!(root.allows(Path::new("crates/core/lib.rs")));
    }

    #[test]
    fn scope_reports_invalid_patterns_before_searching() {
        for (include, expected) in [
            ("src/**/*.{ts,tsx", "花括号未闭合"),
            ("src/[ab", "方括号未闭合"),
            (r"src/*\", "末尾不能是转义符"),
            ("!", "缺少模式"),
        ] {
            let error = SearchScope::compile(include, "").unwrap_err();
            assert!(
                error.contains(expected),
                "unexpected error for {include}: {error}"
            );
        }

        let too_many = (0..=MAX_SCOPE_PATTERNS)
            .map(|index| format!("file{index}.ts"))
            .collect::<Vec<_>>()
            .join(",");
        assert!(SearchScope::compile(&too_many, "").is_err());

        let default = SearchScope::default();
        assert!(default.allows(Path::new("any/path.txt")));
        assert!(!default.is_active());
    }
}
