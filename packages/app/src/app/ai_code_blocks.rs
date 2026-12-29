use std::path::{Component, Path, PathBuf};

use deveco_core::auto_indent_pasted_text;

pub(super) const MAX_AI_CODE_BLOCKS: usize = 8;
pub(super) const MAX_AI_CODE_BLOCK_BYTES: usize = 64 * 1024;
const MAX_AI_CODE_LANGUAGE_CHARS: usize = 24;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiCodeBlock {
    pub language: String,
    pub code: String,
    pub line_count: usize,
}

#[derive(Clone, Debug)]
struct OpenFence {
    marker: char,
    length: usize,
    language: String,
}

pub(super) fn parse_fenced_code_blocks(markdown: &str) -> Vec<AiCodeBlock> {
    let mut blocks = Vec::new();
    let mut open = None;
    let mut code = String::new();
    let mut oversized = false;
    for raw in markdown.split_inclusive('\n') {
        let without_lf = raw.strip_suffix('\n').unwrap_or(raw);
        let line = without_lf.strip_suffix('\r').unwrap_or(without_lf);
        if open
            .as_ref()
            .is_some_and(|fence| is_closing_fence(line, fence))
        {
            let fence = open.take().expect("checked above");
            if !oversized && !code.trim().is_empty() {
                let code = std::mem::take(&mut code);
                let line_count = code.lines().count().max(1);
                blocks.push(AiCodeBlock {
                    language: fence.language,
                    code,
                    line_count,
                });
                if blocks.len() >= MAX_AI_CODE_BLOCKS {
                    break;
                }
            } else {
                code.clear();
            }
            oversized = false;
            continue;
        }
        if open.is_some() {
            if oversized {
                continue;
            }
            let needed = line.len() + usize::from(raw.ends_with('\n'));
            if code.len().saturating_add(needed) > MAX_AI_CODE_BLOCK_BYTES {
                oversized = true;
                code.clear();
                continue;
            }
            code.push_str(line);
            if raw.ends_with('\n') {
                code.push('\n');
            }
        } else if let Some(fence) = opening_fence(line) {
            open = Some(fence);
            code.clear();
            oversized = false;
        }
    }
    blocks
}

fn opening_fence(line: &str) -> Option<OpenFence> {
    let indent = line.bytes().take_while(|byte| *byte == b' ').count();
    if indent > 3 {
        return None;
    }
    let rest = &line[indent..];
    let marker = rest.chars().next()?;
    if !matches!(marker, '`' | '~') {
        return None;
    }
    let length = rest
        .chars()
        .take_while(|character| *character == marker)
        .count();
    if length < 3 {
        return None;
    }
    let info = &rest[marker.len_utf8() * length..];
    if marker == '`' && info.contains('`') {
        return None;
    }
    let language = info
        .split_whitespace()
        .next()
        .map(normalize_language)
        .unwrap_or_default();
    Some(OpenFence {
        marker,
        length,
        language,
    })
}

fn is_closing_fence(line: &str, fence: &OpenFence) -> bool {
    let indent = line.bytes().take_while(|byte| *byte == b' ').count();
    if indent > 3 {
        return false;
    }
    let rest = &line[indent..];
    let length = rest
        .chars()
        .take_while(|character| *character == fence.marker)
        .count();
    length >= fence.length && rest[fence.marker.len_utf8() * length..].trim().is_empty()
}

fn normalize_language(value: &str) -> String {
    value
        .trim_matches(|character: char| {
            !character.is_ascii_alphanumeric() && !matches!(character, '+' | '#' | '-' | '_')
        })
        .chars()
        .take(MAX_AI_CODE_LANGUAGE_CHARS)
        .collect()
}

pub(super) fn prepare_ai_code_block(
    document: &str,
    position: usize,
    code: &str,
    auto_indent: bool,
    tab_width: usize,
) -> String {
    let normalized = code.replace("\r\n", "\n").replace('\r', "\n");
    let adjusted = if auto_indent {
        auto_indent_pasted_text(document, position, &normalized, tab_width).unwrap_or(normalized)
    } else {
        normalized
    };
    if document.contains("\r\n") {
        adjusted.replace('\n', "\r\n")
    } else {
        adjusted
    }
}

pub(super) fn prepare_ai_code_file(code: &str) -> String {
    code.replace("\r\n", "\n").replace('\r', "\n")
}

pub(super) fn normalize_ai_code_file_path(value: &str) -> Option<PathBuf> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
    let path = Path::new(&normalized);
    if path.is_absolute() {
        return None;
    }
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!relative.as_os_str().is_empty()).then_some(relative)
}

pub(super) fn suggest_ai_code_filename(language: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let (stem, extension) = match language.trim().to_ascii_lowercase().as_str() {
        "ts" | "typescript" => ("snippet", "ts"),
        "tsx" => ("snippet", "tsx"),
        "js" | "javascript" => ("snippet", "js"),
        "jsx" => ("snippet", "jsx"),
        "rs" | "rust" => ("snippet", "rs"),
        "py" | "python" => ("snippet", "py"),
        "sh" | "bash" | "shell" | "zsh" => ("snippet", "sh"),
        "json" => ("snippet", "json"),
        "json5" => ("snippet", "json5"),
        "jsonc" => ("snippet", "jsonc"),
        "html" => ("snippet", "html"),
        "css" => ("snippet", "css"),
        "scss" => ("snippet", "scss"),
        "cpp" | "c++" | "cc" | "cxx" => ("snippet", "cpp"),
        "c" => ("snippet", "c"),
        "cs" | "c#" | "csharp" => ("snippet", "cs"),
        "go" | "golang" => ("snippet", "go"),
        "java" => ("snippet", "java"),
        "kt" | "kotlin" => ("snippet", "kt"),
        "swift" => ("snippet", "swift"),
        "dart" => ("snippet", "dart"),
        "rb" | "ruby" => ("snippet", "rb"),
        "php" => ("snippet", "php"),
        "lua" => ("snippet", "lua"),
        "toml" => ("snippet", "toml"),
        "yaml" | "yml" => ("snippet", "yaml"),
        "md" | "markdown" => ("snippet", "md"),
        "diff" | "patch" => ("snippet", "diff"),
        "sql" => ("snippet", "sql"),
        "xml" => ("snippet", "xml"),
        "dockerfile" => ("Dockerfile", ""),
        _ => ("snippet", "txt"),
    };
    let candidate = |index: usize| {
        if extension.is_empty() {
            if index == 1 {
                stem.to_owned()
            } else {
                format!("{stem}-{index}")
            }
        } else if index == 1 {
            format!("{stem}.{extension}")
        } else {
            format!("{stem}-{index}.{extension}")
        }
    };
    for index in 1..=999 {
        let filename = candidate(index);
        if !is_taken(&filename) {
            return filename;
        }
    }
    candidate(1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_complete_fenced_blocks_with_language_and_preserved_newlines() {
        let markdown = "说明\n\n```typescript title=Demo\nconst value = 1;\nconsole.log(value);\n```\n\n~~~rust\nfn main() {\n    println!(\"ok\");\n}\n~~~\n\n```bash\nunterminated";
        let blocks = parse_fenced_code_blocks(markdown);

        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].language, "typescript");
        assert_eq!(blocks[0].code, "const value = 1;\nconsole.log(value);\n");
        assert_eq!(blocks[0].line_count, 2);
        assert_eq!(blocks[1].language, "rust");
        assert_eq!(blocks[1].code, "fn main() {\n    println!(\"ok\");\n}\n");
        assert_eq!(blocks[1].line_count, 3);
    }

    #[test]
    fn ignores_inline_fences_and_keeps_fence_like_code_inside_a_block() {
        let markdown =
            "前言 ```ts\nconst ignored = true;\n\n````md\nconst fence = \"```\";\n```\n````";
        let blocks = parse_fenced_code_blocks(markdown);

        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].language, "md");
        assert_eq!(blocks[0].code, "const fence = \"```\";\n```\n");
    }

    #[test]
    fn caps_block_count_and_skips_oversized_blocks_without_losing_later_blocks() {
        let oversized_code = "x".repeat(MAX_AI_CODE_BLOCK_BYTES + 1);
        let markdown = format!("```text\n{oversized_code}\n```\n```ts\nconst kept = 1;\n```");
        let blocks = parse_fenced_code_blocks(&markdown);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].code, "const kept = 1;\n");

        let many = (0..=MAX_AI_CODE_BLOCKS)
            .map(|index| format!("```text\nvalue {index}\n```\n"))
            .collect::<String>();
        let blocks = parse_fenced_code_blocks(&many);
        assert_eq!(blocks.len(), MAX_AI_CODE_BLOCKS);
        assert_eq!(blocks[0].line_count, 1);
    }

    #[test]
    fn prepares_code_with_auto_indent_and_preserves_document_line_endings() {
        let document = "function run() {\n    \n}";
        let position = document.find('\n').unwrap() + 5;
        let prepared =
            prepare_ai_code_block(document, position, "const a = 1;\nconst b = 2;\n", true, 4);
        assert_eq!(prepared, "const a = 1;\n    const b = 2;\n");

        let crlf = "function run() {\r\n    \r\n}";
        let position = crlf.find("\r\n").unwrap() + 6;
        let prepared =
            prepare_ai_code_block(crlf, position, "const a = 1;\nconst b = 2;\n", true, 4);
        assert_eq!(prepared, "const a = 1;\r\n    const b = 2;\r\n");
    }

    #[test]
    fn suggests_available_language_specific_file_names() {
        assert_eq!(
            suggest_ai_code_filename("typescript", |_| false),
            "snippet.ts"
        );
        assert_eq!(
            suggest_ai_code_filename("ts", |name| name == "snippet.ts" || name == "snippet-2.ts"),
            "snippet-3.ts"
        );
        assert_eq!(
            suggest_ai_code_filename("Dockerfile", |name| name == "Dockerfile"),
            "Dockerfile-2"
        );
        assert_eq!(
            suggest_ai_code_filename("unknown-language", |_| false),
            "snippet.txt"
        );
    }

    #[test]
    fn normalizes_ai_code_file_paths_without_allowing_escape() {
        assert_eq!(
            normalize_ai_code_file_path("./src\\demo.ts"),
            Some(PathBuf::from("src/demo.ts"))
        );
        assert_eq!(normalize_ai_code_file_path("   "), None);
        assert_eq!(normalize_ai_code_file_path("../outside.ts"), None);
        assert_eq!(normalize_ai_code_file_path("src/../../outside.ts"), None);
        assert_eq!(normalize_ai_code_file_path("/tmp/outside.ts"), None);
        assert_eq!(normalize_ai_code_file_path("./"), None);
    }

    #[test]
    fn normalizes_ai_code_new_file_contents_to_lf() {
        assert_eq!(
            prepare_ai_code_file("const first = 1;\r\nconst second = 2;\rconst third = 3;"),
            "const first = 1;\nconst second = 2;\nconst third = 3;"
        );
    }
}
