use std::path::{Component, Path, PathBuf};

use crate::analysis::{DiagnosticSeverity, SourceDiagnostic};

const MAX_OUTPUT_DIAGNOSTICS: usize = 200;

pub fn parse_output_diagnostics(output: &str, workspace_root: &Path) -> Vec<SourceDiagnostic> {
    let lines = output.lines().collect::<Vec<_>>();
    let mut diagnostics = Vec::new();
    let mut pending_rust: Option<(DiagnosticSeverity, String, String)> = None;
    let mut index = 0;
    while index < lines.len() {
        let trimmed = lines[index].trim();
        if trimmed.is_empty() {
            index += 1;
            continue;
        }
        if let Some(location) = trimmed.strip_prefix("--> ") {
            if let Some((severity, code, message)) = pending_rust.take()
                && let Some((path, line, column)) = split_path_line_column(location.trim())
                && let Some(path) = normalize_output_path(path, workspace_root)
            {
                push_diagnostic(
                    &mut diagnostics,
                    path,
                    line,
                    column,
                    severity,
                    code,
                    message,
                );
            }
            index += 1;
            continue;
        }
        if let Some(header) = parse_rust_header(trimmed) {
            pending_rust = Some(header);
            index += 1;
            continue;
        }
        if let Some(parsed) = parse_compiler_line(trimmed)
            && let Some(path) = normalize_output_path(parsed.path, workspace_root)
        {
            push_diagnostic(
                &mut diagnostics,
                path,
                parsed.line,
                parsed.column,
                parsed.severity,
                parsed.code,
                parsed.message,
            );
        }
        pending_rust = None;
        index += 1;
    }
    diagnostics
}

fn parse_rust_header(trimmed: &str) -> Option<(DiagnosticSeverity, String, String)> {
    let (severity, rest) = if let Some(rest) = trimmed.strip_prefix("error") {
        (DiagnosticSeverity::Error, rest)
    } else {
        (
            DiagnosticSeverity::Warning,
            trimmed.strip_prefix("warning")?,
        )
    };
    if let Some(code_part) = rest.strip_prefix('[') {
        let end = code_part.find(']')?;
        let code = code_part[..end].trim();
        let message = code_part[end + 1..].strip_prefix(':')?.trim();
        if code.is_empty() || message.is_empty() {
            return None;
        }
        Some((severity, code.to_owned(), message.to_owned()))
    } else if let Some(message) = rest.strip_prefix(':') {
        let message = message.trim();
        if message.is_empty() {
            return None;
        }
        Some((severity, String::new(), message.to_owned()))
    } else {
        None
    }
}

struct CompilerDiagnostic<'a> {
    path: &'a str,
    line: usize,
    column: usize,
    severity: DiagnosticSeverity,
    code: String,
    message: String,
}

fn parse_compiler_line(line: &str) -> Option<CompilerDiagnostic<'_>> {
    if let Some(open) = line.find('(')
        && let Some(close_relative) = line[open + 1..].find(')')
    {
        let close = open + 1 + close_relative;
        let inside = &line[open + 1..close];
        if let Some((line_number, column)) = parse_line_column_pair(inside) {
            let path = &line[..open];
            if looks_like_path(path)
                && let Some(rest) = line[close + 1..].trim_start().strip_prefix(':')
                && let Some((severity, code, message)) = parse_severity_prefix(rest.trim_start())
            {
                return Some(CompilerDiagnostic {
                    path,
                    line: line_number,
                    column,
                    severity,
                    code,
                    message,
                });
            }
        }
    }
    let (path, line_number, column, trailing) = find_location_prefix(line)?;
    let rest = trailing.trim_start();
    let rest = rest
        .strip_prefix(':')
        .or_else(|| rest.strip_prefix('-'))
        .unwrap_or(rest)
        .trim_start();
    let (severity, code, message) = parse_severity_prefix(rest)?;
    Some(CompilerDiagnostic {
        path,
        line: line_number,
        column,
        severity,
        code,
        message,
    })
}

fn parse_line_column_pair(text: &str) -> Option<(usize, usize)> {
    let (line, column) = text.split_once(',')?;
    let line = line.trim().parse::<usize>().ok()?;
    let column = column.trim().parse::<usize>().ok()?;
    (line > 0 && column > 0).then_some((line, column))
}

fn parse_severity_prefix(text: &str) -> Option<(DiagnosticSeverity, String, String)> {
    let (severity, rest) = if let Some(rest) = strip_word(text, "fatal error") {
        (DiagnosticSeverity::Error, rest)
    } else if let Some(rest) = strip_word(text, "error") {
        (DiagnosticSeverity::Error, rest)
    } else if let Some(rest) = strip_word(text, "warning") {
        (DiagnosticSeverity::Warning, rest)
    } else if let Some(rest) = strip_word(text, "info") {
        (DiagnosticSeverity::Information, rest)
    } else {
        (DiagnosticSeverity::Information, strip_word(text, "note")?)
    };
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':').map_or(rest, str::trim_start);
    let (code, rest) = extract_code(rest);
    let message = rest
        .trim_start()
        .strip_prefix(':')
        .unwrap_or(rest.trim_start())
        .trim();
    if message.is_empty() {
        return None;
    }
    Some((severity, code, message.to_owned()))
}

fn strip_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    if text.len() < word.len() || !text[..word.len()].eq_ignore_ascii_case(word) {
        return None;
    }
    let rest = &text[word.len()..];
    (rest.is_empty()
        || rest.starts_with(|character: char| {
            character == ':' || character == '[' || character.is_whitespace()
        }))
    .then_some(rest)
}

fn extract_code(text: &str) -> (String, &str) {
    let token_end = text
        .find(|character: char| character == ':' || character.is_whitespace())
        .unwrap_or(text.len());
    let token = &text[..token_end];
    if !token.is_empty()
        && token.len() <= 16
        && token
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
        && token.chars().any(|character| character.is_ascii_digit())
    {
        let rest = text[token_end..].trim_start();
        let rest = rest.strip_prefix(':').map_or(rest, str::trim_start);
        (token.to_owned(), rest)
    } else {
        (String::new(), text)
    }
}

fn find_location_prefix(text: &str) -> Option<(&str, usize, usize, &str)> {
    for (colon, _) in text.match_indices(':') {
        if colon == 0 {
            continue;
        }
        let path = &text[..colon];
        if !looks_like_path(path) {
            continue;
        }
        let after = &text[colon + 1..];
        let line_length = after
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if line_length == 0 {
            continue;
        }
        let Ok(line) = after[..line_length].parse::<usize>() else {
            continue;
        };
        if line == 0 {
            continue;
        }
        let after_line = &after[line_length..];
        let (column, rest) = if let Some(after_colon) = after_line.strip_prefix(':') {
            let column_length = after_colon
                .bytes()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if column_length > 0 {
                let Ok(column) = after_colon[..column_length].parse::<usize>() else {
                    continue;
                };
                (column, &after_colon[column_length..])
            } else {
                (1, after_line)
            }
        } else {
            (1, after_line)
        };
        let boundary_ok = rest.is_empty()
            || rest.starts_with(|character: char| {
                character == ':' || character == '-' || character.is_whitespace()
            });
        if boundary_ok && column > 0 {
            return Some((path, line, column, rest));
        }
    }
    None
}

fn split_path_line_column(text: &str) -> Option<(&str, usize, usize)> {
    for (colon, _) in text.match_indices(':') {
        if colon == 0 || !looks_like_path(&text[..colon]) {
            continue;
        }
        let after = &text[colon + 1..];
        let line_length = after
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if line_length == 0 {
            continue;
        }
        let Ok(line) = after[..line_length].parse::<usize>() else {
            continue;
        };
        if line == 0 {
            continue;
        }
        let after_line = &after[line_length..];
        let mut column = 1;
        let mut rest = after_line;
        if let Some(after_colon) = after_line.strip_prefix(':') {
            let column_length = after_colon
                .bytes()
                .take_while(|byte| byte.is_ascii_digit())
                .count();
            if column_length > 0
                && let Ok(parsed) = after_colon[..column_length].parse::<usize>()
            {
                column = parsed;
                rest = &after_colon[column_length..];
            }
        }
        if column > 0
            && (rest.is_empty() || rest.starts_with(|character: char| character.is_whitespace()))
        {
            return Some((&text[..colon], line, column));
        }
    }
    None
}

fn looks_like_path(path: &str) -> bool {
    if path.is_empty() || path.contains("://") || path.contains(char::is_whitespace) {
        return false;
    }
    path.contains('/')
        || path.contains('\\')
        || path
            .rsplit(['/', '\\'])
            .next()
            .is_some_and(|name| name.contains('.') && !name.starts_with('.') && name.len() > 1)
}

fn normalize_output_path(raw: &str, workspace_root: &Path) -> Option<PathBuf> {
    let raw = raw.trim_matches(|character| matches!(character, '"' | '\'' | '`'));
    if raw.is_empty() {
        return None;
    }
    let path = Path::new(raw);
    if path.is_absolute() {
        strip_workspace_path(path, workspace_root)
            .or_else(|| {
                std::fs::canonicalize(path)
                    .ok()
                    .and_then(|canonical| strip_workspace_path(&canonical, workspace_root))
            })
            .or_else(|| canonical_parent_relative(path, workspace_root))
    } else {
        clean_relative_path(path)
    }
}

fn strip_workspace_path(path: &Path, workspace_root: &Path) -> Option<PathBuf> {
    clean_relative_path(path.strip_prefix(workspace_root).ok()?)
}

fn canonical_parent_relative(path: &Path, workspace_root: &Path) -> Option<PathBuf> {
    let file_name = path.file_name()?;
    let parent = path.parent()?;
    let canonical_parent = std::fs::canonicalize(parent).ok()?;
    strip_workspace_path(&canonical_parent.join(file_name), workspace_root)
}

fn clean_relative_path(path: &Path) -> Option<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!normalized.as_os_str().is_empty()).then_some(normalized)
}

#[allow(clippy::too_many_arguments)]
fn push_diagnostic(
    diagnostics: &mut Vec<SourceDiagnostic>,
    path: PathBuf,
    line: usize,
    column: usize,
    severity: DiagnosticSeverity,
    code: impl Into<String>,
    message: String,
) {
    if diagnostics.len() >= MAX_OUTPUT_DIAGNOSTICS {
        return;
    }
    let message = message.trim().to_owned();
    if message.is_empty() {
        return;
    }
    if diagnostics.iter().any(|existing| {
        existing.path == path
            && existing.line == line
            && existing.column == column
            && existing.message == message
    }) {
        return;
    }
    diagnostics.push(SourceDiagnostic {
        path,
        line,
        column,
        end_line: line,
        end_column: column,
        severity,
        code: code.into(),
        message,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_typescript_and_compiler_style_lines() {
        let output = "\
src/app.ts(12,5): error TS2322: Type 'string' is not assignable to type 'number'.
src/app.ts:20:9 - error TS2304: Cannot find name 'foo'.
src/main.c:7:2: warning: unused variable 'x' [-Wunused-variable]
";
        let diagnostics = parse_output_diagnostics(output, Path::new("/work/app"));
        assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].path, PathBuf::from("src/app.ts"));
        assert_eq!((diagnostics[0].line, diagnostics[0].column), (12, 5));
        assert_eq!(diagnostics[0].code, "TS2322");
        assert_eq!(diagnostics[0].severity, DiagnosticSeverity::Error);
        assert_eq!(diagnostics[1].code, "TS2304");
        assert_eq!((diagnostics[1].line, diagnostics[1].column), (20, 9));
        assert_eq!(diagnostics[2].path, PathBuf::from("src/main.c"));
        assert_eq!(diagnostics[2].severity, DiagnosticSeverity::Warning);
        assert_eq!(
            diagnostics[2].message,
            "unused variable 'x' [-Wunused-variable]"
        );
    }

    #[test]
    fn parses_cargo_errors_and_ignores_summary() {
        let output = "\
   Compiling demo v0.1.0 (/work/app)
error[E0308]: mismatched types
 --> src/main.rs:4:18
  |
4 |     let x: u32 = \"a\";
  |            ---   ^^^ expected `u32`, found `&str`
error: could not compile `demo` (bin \"demo\") due to 1 previous error
";
        let diagnostics = parse_output_diagnostics(output, Path::new("/work/app"));
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].path, PathBuf::from("src/main.rs"));
        assert_eq!((diagnostics[0].line, diagnostics[0].column), (4, 18));
        assert_eq!(diagnostics[0].code, "E0308");
        assert_eq!(diagnostics[0].message, "mismatched types");
    }

    #[test]
    fn normalizes_paths_and_skips_outside_workspace() {
        let workspace = std::env::temp_dir().join("deveco-output-workspace");
        let inside = workspace
            .join("src")
            .join(".")
            .join("pages")
            .join("Index.ts");
        let outside = std::env::temp_dir()
            .join("deveco-output-other")
            .join("project")
            .join("Index.ts");
        let output = format!(
            "{}:3:1: error: inside\n{}:1:1: error: outside\n../escape/Index.ts:2:2: error: escape\n",
            inside.display(),
            outside.display()
        );
        let diagnostics = parse_output_diagnostics(&output, &workspace);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(
            diagnostics[0].path,
            PathBuf::from("src").join("pages").join("Index.ts")
        );
    }

    #[test]
    fn ignores_noise_lines_and_deduplicates_repeated_errors() {
        let output = "\
12:34:56 error: not a file location
https://example.com/a.ts:12:1: error: fake url location
Built at 2026-12-19T12:00:00
src/a.ts:3:4: error: duplicate line
src/a.ts:3:4: error: duplicate line
";
        let diagnostics = parse_output_diagnostics(output, Path::new("/work/app"));
        assert_eq!(diagnostics.len(), 1, "{diagnostics:#?}");
        assert_eq!(diagnostics[0].path, PathBuf::from("src/a.ts"));
    }
}
