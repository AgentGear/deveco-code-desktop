use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{EntryKind, Language, Workspace};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Information,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceDiagnostic {
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
    pub severity: DiagnosticSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Struct,
    Class,
    Interface,
    Enum,
    Type,
    Function,
    Constant,
    Variable,
    Namespace,
    Heading,
    Section,
    Property,
}

impl SymbolKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Struct => "struct",
            Self::Class => "class",
            Self::Interface => "interface",
            Self::Enum => "enum",
            Self::Type => "type",
            Self::Function => "function",
            Self::Constant => "constant",
            Self::Variable => "variable",
            Self::Namespace => "namespace",
            Self::Heading => "heading",
            Self::Section => "section",
            Self::Property => "property",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SourceSymbol {
    pub name: String,
    pub kind: SymbolKind,
    #[serde(default)]
    pub depth: usize,
    pub path: PathBuf,
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub exported: bool,
    pub is_default: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct FileAnalysis {
    pub path: PathBuf,
    pub symbols: Vec<SourceSymbol>,
    pub diagnostics: Vec<SourceDiagnostic>,
    #[serde(skip)]
    pub(crate) exports: Vec<ExportReference>,
    #[serde(skip)]
    pub(crate) default_export: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WorkspaceAnalysis {
    pub files: Vec<FileAnalysis>,
    pub diagnostics: Vec<SourceDiagnostic>,
    pub symbols: Vec<SourceSymbol>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CompletionKind {
    Keyword,
    Symbol,
    Word,
    Import,
    Decorator,
    Component,
    Member,
    ModulePath,
    Command,
    Variable,
    Property,
    Path,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: String,
    pub insert_text: String,
    pub replacement_start: usize,
    pub replacement_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DefinitionTarget {
    pub path: PathBuf,
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ReferenceLocation {
    pub path: PathBuf,
    pub name: String,
    pub line: usize,
    pub column: usize,
    pub byte_start: usize,
    pub byte_end: usize,
    pub is_definition: bool,
    pub replace_on_rename: bool,
    pub is_module_path: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModulePathEdit {
    pub path: PathBuf,
    pub byte_start: usize,
    pub byte_end: usize,
    pub replacement: String,
}

pub fn analyze_workspace(workspace: &Workspace) -> WorkspaceAnalysis {
    let mut files = Vec::new();
    for entry in workspace
        .snapshot()
        .entries
        .iter()
        .filter(|entry| entry.kind == EntryKind::File && entry.language.is_some())
    {
        let Some(language) = entry.language else {
            continue;
        };
        let Ok(source) = workspace.read_text(&entry.relative_path) else {
            continue;
        };
        files.push(analyze_source(&entry.relative_path, language, &source));
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    let diagnostics = files
        .iter()
        .flat_map(|file| file.diagnostics.iter().cloned())
        .collect();
    let symbols = files
        .iter()
        .flat_map(|file| file.symbols.iter().cloned())
        .collect();
    WorkspaceAnalysis {
        files,
        diagnostics,
        symbols,
    }
}

pub fn analyze_source(path: &Path, language: Language, source: &str) -> FileAnalysis {
    let script = matches!(language, Language::TypeScript | Language::JavaScript);
    FileAnalysis {
        path: path.to_path_buf(),
        symbols: extract_symbols(path, language, source),
        diagnostics: delimiter_diagnostics(path, language, source),
        exports: if script {
            parse_export_references(source)
        } else {
            Vec::new()
        },
        default_export: if script {
            parse_default_export_identifier(source)
        } else {
            None
        },
    }
}

pub fn complete(language: Language, source: &str, cursor_byte: usize) -> Vec<CompletionItem> {
    complete_for_path(language, Path::new(""), source, cursor_byte)
}

pub fn completion_prefix(source: &str, cursor_byte: usize) -> String {
    identifier_prefix(source, cursor_byte.min(source.len()))
}

pub fn complete_for_path(
    language: Language,
    path: &Path,
    source: &str,
    cursor_byte: usize,
) -> Vec<CompletionItem> {
    let cursor = cursor_byte.min(source.len());
    let prefix = completion_prefix(source, cursor);
    let replacement_start = cursor.saturating_sub(prefix.len());
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for keyword in keywords(language) {
        push_completion(
            &mut items,
            &mut seen,
            keyword,
            CompletionKind::Keyword,
            "keyword",
            &prefix,
            replacement_start,
            cursor,
        );
    }
    for symbol in extract_symbols(path, language, source) {
        push_completion(
            &mut items,
            &mut seen,
            &symbol.name,
            CompletionKind::Symbol,
            symbol.kind.label(),
            &prefix,
            replacement_start,
            cursor,
        );
    }
    let mut words = source
        .split(|character: char| !(character.is_alphanumeric() || character == '_'))
        .filter(|word| word.len() >= 2 && word.chars().any(|character| character.is_alphabetic()))
        .collect::<BTreeSet<_>>();
    words.retain(|word| seen.insert((*word).to_owned()));
    for word in words {
        if !word.starts_with(&prefix) || items.len() >= 200 {
            break;
        }
        items.push(CompletionItem {
            label: word.to_owned(),
            kind: CompletionKind::Word,
            detail: "word".to_owned(),
            insert_text: word.to_owned(),
            replacement_start,
            replacement_end: cursor,
        });
    }
    items
}

pub fn definition_at(
    analysis: &WorkspaceAnalysis,
    source: &str,
    cursor_byte: usize,
) -> Option<DefinitionTarget> {
    definition_for_path(
        analysis,
        Language::TypeScript,
        Path::new(""),
        source,
        cursor_byte,
    )
}

pub fn definition_for_path(
    analysis: &WorkspaceAnalysis,
    language: Language,
    current_path: &Path,
    source: &str,
    cursor_byte: usize,
) -> Option<DefinitionTarget> {
    if let Some(target) =
        module_specifier_definition(analysis, language, current_path, source, cursor_byte)
    {
        return Some(target);
    }
    let (name, _, _) = identifier_at(source, cursor_byte)?;
    if matches!(language, Language::TypeScript | Language::JavaScript) {
        if let Some(target) =
            namespace_member_definition(analysis, current_path, language, source, cursor_byte)
        {
            return Some(target);
        }
        if let Some(target) =
            export_binding_definition(analysis, current_path, language, source, cursor_byte)
        {
            return Some(target);
        }
        if let Some(target) = imported_definition(analysis, current_path, language, source, &name) {
            return Some(target);
        }
    }
    let same_file = analysis
        .symbols
        .iter()
        .filter(|symbol| symbol.path == current_path && symbol.name == name)
        .min_by_key(|symbol| (symbol.byte_start.abs_diff(cursor_byte), symbol.byte_start))
        .map(definition_target);
    if same_file.is_some() || matches!(language, Language::TypeScript | Language::JavaScript) {
        return same_file;
    }
    analysis
        .symbols
        .iter()
        .filter(|symbol| symbol.name == name)
        .min_by_key(|symbol| (!symbol.exported, symbol.path.clone(), symbol.byte_start))
        .map(definition_target)
}

fn definition_target(symbol: &SourceSymbol) -> DefinitionTarget {
    DefinitionTarget {
        path: symbol.path.clone(),
        name: symbol.name.clone(),
        line: symbol.line,
        column: symbol.column,
        byte_start: symbol.byte_start,
        byte_end: symbol.byte_end,
    }
}

fn module_specifier_definition(
    analysis: &WorkspaceAnalysis,
    language: Language,
    current_path: &Path,
    source: &str,
    cursor_byte: usize,
) -> Option<DefinitionTarget> {
    if !matches!(language, Language::TypeScript | Language::JavaScript) {
        return None;
    }
    let specifier = parse_import_references(source)
        .into_iter()
        .find(|reference| span_contains(reference.module_start, reference.module_end, cursor_byte))
        .map(|reference| reference.module)
        .or_else(|| {
            parse_export_references(source)
                .into_iter()
                .find(|reference| {
                    reference
                        .module_span
                        .is_some_and(|(start, end)| span_contains(start, end, cursor_byte))
                })
                .and_then(|reference| reference.module)
        })?;
    let path = resolve_module_path(current_path, &specifier, analysis, language)?;
    let name = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(specifier.as_str())
        .to_owned();
    Some(DefinitionTarget {
        path,
        name,
        line: 1,
        column: 1,
        byte_start: 0,
        byte_end: 0,
    })
}

fn span_contains(start: usize, end: usize, cursor: usize) -> bool {
    cursor >= start && cursor <= end
}

pub fn in_import_specifier(source: &str, cursor_byte: usize) -> bool {
    import_specifier_context(source, cursor_byte).is_some()
}

pub fn import_specifier_text(source: &str, cursor_byte: usize) -> Option<String> {
    let context = import_specifier_context(source, cursor_byte)?;
    source
        .get(context.content_start..context.content_end)
        .map(str::to_owned)
}

struct ImportSpecifierContext<'a> {
    content_start: usize,
    content_end: usize,
    typed: &'a str,
}

fn import_specifier_context(
    source: &str,
    cursor_byte: usize,
) -> Option<ImportSpecifierContext<'_>> {
    let cursor = cursor_byte.min(source.len());
    if cursor == 0 || !source.is_char_boundary(cursor) {
        return None;
    }
    let line_start = source[..cursor].rfind('\n').map_or(0, |index| index + 1);
    let line_prefix = source.get(line_start..cursor)?;
    let quote_offset = line_prefix.rfind(['\'', '"'])?;
    let quote_at = line_start + quote_offset;
    if cursor <= quote_at {
        return None;
    }
    let quote = line_prefix.as_bytes()[quote_offset];
    let before_quote = line_prefix[..quote_offset].trim_end();
    let keyword_start = import_specifier_leader(before_quote)?;
    let keyword_at = line_start + keyword_start;
    let masked = mask_ts_code(source);
    if masked.get(keyword_at..quote_at) != Some(&source.as_bytes()[keyword_at..quote_at]) {
        return None;
    }
    let content_start = quote_at + 1;
    let typed = source.get(content_start..cursor)?;
    let content_end = {
        let rest = source.get(cursor..)?;
        let line_end = rest
            .find(['\n', '\r'])
            .map_or(source.len(), |offset| cursor + offset);
        source[cursor..line_end]
            .find(quote as char)
            .map_or(cursor, |offset| cursor + offset)
    };
    Some(ImportSpecifierContext {
        content_start,
        content_end,
        typed,
    })
}

fn import_specifier_leader(before_quote: &str) -> Option<usize> {
    for suffix in ["from", "import", "import(", "require("] {
        let Some(prefix) = before_quote.strip_suffix(suffix) else {
            continue;
        };
        let boundary = prefix
            .chars()
            .next_back()
            .is_none_or(|character| !is_import_identifier_continue(character) && character != '.');
        if boundary {
            return Some(before_quote.len() - suffix.len());
        }
    }
    None
}

pub fn complete_import_specifiers(
    analysis: &WorkspaceAnalysis,
    language: Language,
    current_path: &Path,
    source: &str,
    cursor_byte: usize,
) -> Option<Vec<CompletionItem>> {
    if !matches!(language, Language::TypeScript | Language::JavaScript) {
        return None;
    }
    let context = import_specifier_context(source, cursor_byte)?;
    let Some((dir_spec, name_prefix)) = import_specifier_query(context.typed) else {
        return Some(Vec::new());
    };
    let Some(directory) = relative_directory_components(current_path, &dir_spec) else {
        return Some(Vec::new());
    };
    let mut directories = BTreeSet::new();
    let mut files = BTreeSet::new();
    for file in &analysis.files {
        if file.path == current_path {
            continue;
        }
        let Some(extension) = file.path.extension().and_then(|value| value.to_str()) else {
            continue;
        };
        if !matches!(
            extension,
            "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs"
        ) {
            continue;
        }
        let Some(relative) = path_components_under(&directory, &file.path) else {
            continue;
        };
        if relative.len() > 1 {
            let child = &relative[0];
            if name_prefix.is_empty() || child.starts_with(&name_prefix) {
                directories.insert(child.clone());
            }
            continue;
        }
        let Some(stem) = file.path.file_stem().and_then(|value| value.to_str()) else {
            continue;
        };
        if stem == "index" {
            continue;
        }
        if !name_prefix.is_empty() && !stem.starts_with(&name_prefix) {
            continue;
        }
        let insert_name = if matches!(extension, "ts" | "tsx" | "js" | "jsx") {
            stem.to_owned()
        } else {
            format!("{stem}.{extension}")
        };
        let file_name = file
            .path
            .file_name()
            .map(|value| value.to_string_lossy().into_owned())
            .unwrap_or_default();
        files.insert((insert_name, file_name));
    }
    let mut items = Vec::new();
    for name in directories {
        if items.len() >= MAX_IMPORT_COMPLETIONS {
            break;
        }
        items.push(CompletionItem {
            label: format!("{name}/"),
            kind: CompletionKind::ModulePath,
            detail: "目录".to_owned(),
            insert_text: format!("{dir_spec}{name}/"),
            replacement_start: context.content_start,
            replacement_end: context.content_end,
        });
    }
    for (insert_name, file_name) in files {
        if items.len() >= MAX_IMPORT_COMPLETIONS {
            break;
        }
        items.push(CompletionItem {
            label: insert_name.clone(),
            kind: CompletionKind::ModulePath,
            detail: file_name,
            insert_text: format!("{dir_spec}{insert_name}"),
            replacement_start: context.content_start,
            replacement_end: context.content_end,
        });
    }
    Some(items)
}

const MAX_IMPORT_COMPLETIONS: usize = 64;

fn import_specifier_query(typed: &str) -> Option<(String, String)> {
    match typed {
        "" | "." => return Some(("./".to_owned(), String::new())),
        ".." => return Some(("../".to_owned(), String::new())),
        _ => {}
    }
    if !typed.starts_with('.') {
        return None;
    }
    let slash = typed.rfind('/')?;
    Some((typed[..=slash].to_owned(), typed[slash + 1..].to_owned()))
}

fn relative_directory_components(current_path: &Path, dir_specifier: &str) -> Option<Vec<String>> {
    let mut parts = current_path
        .parent()
        .map(|parent| {
            parent
                .iter()
                .map(|component| component.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for component in dir_specifier.replace('\\', "/").split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            component => parts.push(component.to_owned()),
        }
    }
    Some(parts)
}

fn path_components_under(directory: &[String], path: &Path) -> Option<Vec<String>> {
    let components = path
        .iter()
        .map(|component| component.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    if components.len() <= directory.len() || components[..directory.len()] != directory[..] {
        return None;
    }
    Some(components[directory.len()..].to_vec())
}

pub fn module_references_for_path(
    analysis: &WorkspaceAnalysis,
    language: Language,
    current_path: &Path,
    source: &str,
    cursor_byte: usize,
    files: &[(PathBuf, Language, String)],
) -> Option<Vec<ReferenceLocation>> {
    if !matches!(language, Language::TypeScript | Language::JavaScript) {
        return None;
    }
    let context = import_specifier_context(source, cursor_byte)?;
    let specifier = source.get(context.content_start..context.content_end)?;
    let Some(target) = resolve_module_path(current_path, specifier, analysis, language) else {
        return Some(Vec::new());
    };
    let name = target
        .file_stem()
        .and_then(|stem| stem.to_str())
        .filter(|stem| !stem.is_empty())
        .unwrap_or(specifier)
        .to_owned();
    let mut normalized_files = files
        .iter()
        .filter(|(path, _, _)| path != current_path)
        .map(|(path, language, text)| (path.as_path(), *language, text.as_str()))
        .collect::<Vec<_>>();
    normalized_files.push((current_path, language, source));
    let mut references = Vec::new();
    push_module_reference(&mut references, &target, source, &name, 0, 0, true);
    for (path, file_language, text) in normalized_files {
        if !matches!(file_language, Language::TypeScript | Language::JavaScript) {
            continue;
        }
        for import in parse_import_references(text) {
            let Some(module_path) =
                resolve_module_path(path, &import.module, analysis, file_language)
            else {
                continue;
            };
            if module_path == target {
                push_module_reference(
                    &mut references,
                    path,
                    text,
                    &name,
                    import.module_start,
                    import.module_end,
                    false,
                );
            }
        }
        for export in parse_export_references(text) {
            let (Some(module), Some((start, end))) = (export.module.as_deref(), export.module_span)
            else {
                continue;
            };
            let Some(module_path) = resolve_module_path(path, module, analysis, file_language)
            else {
                continue;
            };
            if module_path == target {
                push_module_reference(&mut references, path, text, &name, start, end, false);
            }
        }
    }
    references.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.byte_start.cmp(&right.byte_start))
            .then_with(|| left.byte_end.cmp(&right.byte_end))
            .then_with(|| right.is_definition.cmp(&left.is_definition))
    });
    references.dedup_by(|left, right| {
        left.path == right.path
            && left.byte_start == right.byte_start
            && left.byte_end == right.byte_end
            && left.is_definition == right.is_definition
    });
    Some(references)
}

pub fn module_path_edits_for_move(
    analysis: &WorkspaceAnalysis,
    source: &Path,
    destination: &Path,
    source_is_dir: bool,
    files: &[(PathBuf, Language, String)],
) -> Vec<ModulePathEdit> {
    if source == destination {
        return Vec::new();
    }
    let mut edits = Vec::new();
    for (old_importer, language, text) in files {
        if !matches!(language, Language::TypeScript | Language::JavaScript) {
            continue;
        }
        let new_importer = moved_importer_path(old_importer, source, destination, source_is_dir);
        let importer_moved = new_importer != *old_importer;
        for import in parse_import_references(text) {
            let Some(old_target) =
                resolve_module_path(old_importer, &import.module, analysis, *language)
            else {
                continue;
            };
            let moved_target = moved_target_path(&old_target, source, destination, source_is_dir);
            if moved_target.is_none() && !importer_moved {
                continue;
            }
            let new_target = moved_target.unwrap_or_else(|| old_target.clone());
            let Some((byte_start, byte_end)) =
                quoted_module_content_span(text, import.module_start, import.module_end)
            else {
                continue;
            };
            if text.get(byte_start..byte_end) != Some(import.module.as_str()) {
                continue;
            }
            let Some(replacement) =
                moved_module_specifier(&new_importer, &old_target, &new_target, &import.module)
            else {
                continue;
            };
            if replacement != import.module {
                edits.push(ModulePathEdit {
                    path: new_importer.clone(),
                    byte_start,
                    byte_end,
                    replacement,
                });
            }
        }
        for export in parse_export_references(text) {
            let (Some(module), Some((quote_start, quote_end))) =
                (export.module.as_deref(), export.module_span)
            else {
                continue;
            };
            let Some(old_target) = resolve_module_path(old_importer, module, analysis, *language)
            else {
                continue;
            };
            let moved_target = moved_target_path(&old_target, source, destination, source_is_dir);
            if moved_target.is_none() && !importer_moved {
                continue;
            }
            let new_target = moved_target.unwrap_or_else(|| old_target.clone());
            let Some((byte_start, byte_end)) =
                quoted_module_content_span(text, quote_start, quote_end)
            else {
                continue;
            };
            if text.get(byte_start..byte_end) != Some(module) {
                continue;
            }
            let Some(replacement) =
                moved_module_specifier(&new_importer, &old_target, &new_target, module)
            else {
                continue;
            };
            if replacement != module {
                edits.push(ModulePathEdit {
                    path: new_importer.clone(),
                    byte_start,
                    byte_end,
                    replacement,
                });
            }
        }
    }
    edits.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.byte_start.cmp(&right.byte_start))
            .then_with(|| left.byte_end.cmp(&right.byte_end))
    });
    edits.dedup_by(|left, right| {
        left.path == right.path
            && left.byte_start == right.byte_start
            && left.byte_end == right.byte_end
    });
    edits
}

pub fn apply_module_path_edits(source: &str, edits: &[ModulePathEdit]) -> Option<String> {
    let mut ordered = edits.to_vec();
    ordered.sort_by_key(|edit| (edit.byte_start, edit.byte_end));
    let mut previous_end = 0_usize;
    for edit in &ordered {
        if edit.byte_start < previous_end
            || edit.byte_start > edit.byte_end
            || edit.byte_end > source.len()
            || !source.is_char_boundary(edit.byte_start)
            || !source.is_char_boundary(edit.byte_end)
        {
            return None;
        }
        previous_end = edit.byte_end;
    }
    let mut next = source.to_owned();
    for edit in ordered.iter().rev() {
        next.replace_range(edit.byte_start..edit.byte_end, &edit.replacement);
    }
    Some(next)
}

fn moved_importer_path(
    path: &Path,
    source: &Path,
    destination: &Path,
    source_is_dir: bool,
) -> PathBuf {
    if source_is_dir {
        if let Ok(suffix) = path.strip_prefix(source) {
            return destination.join(suffix);
        }
    } else if path == source {
        return destination.to_path_buf();
    }
    path.to_path_buf()
}

fn moved_target_path(
    target: &Path,
    source: &Path,
    destination: &Path,
    source_is_dir: bool,
) -> Option<PathBuf> {
    if source_is_dir {
        target
            .strip_prefix(source)
            .ok()
            .map(|suffix| destination.join(suffix))
    } else if target == source {
        Some(destination.to_path_buf())
    } else {
        None
    }
}

fn quoted_module_content_span(source: &str, start: usize, end: usize) -> Option<(usize, usize)> {
    if end <= start + 1 || end > source.len() {
        return None;
    }
    let bytes = source.as_bytes();
    let quote = *bytes.get(start)?;
    if !matches!(quote, b'\'' | b'"') || bytes.get(end - 1) != Some(&quote) {
        return None;
    }
    let content_start = start + 1;
    let content_end = end - 1;
    (source.is_char_boundary(content_start) && source.is_char_boundary(content_end))
        .then_some((content_start, content_end))
}

fn moved_module_specifier(
    new_importer: &Path,
    old_target: &Path,
    new_target: &Path,
    old_specifier: &str,
) -> Option<String> {
    let normalized = old_specifier.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    let last_segment = trimmed.rsplit('/').next().unwrap_or(trimmed);
    let old_extension = module_script_extension(last_segment);
    let new_stem = new_target.file_stem()?.to_str()?;
    let new_extension = new_target
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    let emitted_extension = match old_extension {
        Some(extension) => {
            if extension == new_extension
                || matches!(
                    (extension, new_extension),
                    ("js", "ts" | "tsx") | ("jsx", "tsx") | ("mjs", "mts") | ("cjs", "cts")
                )
            {
                Some(extension)
            } else {
                Some(new_extension)
            }
        }
        None => matches!(new_extension, "mts" | "cts" | "mjs" | "cjs").then_some(new_extension),
    };
    let old_target_is_index =
        old_target.file_stem().and_then(|stem| stem.to_str()) == Some("index");
    let index_shorthand = old_target_is_index
        && old_extension.is_none()
        && last_segment != "index"
        && new_stem == "index";
    let file_name = match emitted_extension {
        Some(extension) if !extension.is_empty() => format!("{new_stem}.{extension}"),
        _ => new_stem.to_owned(),
    };
    let importer_parts = normal_path_parts(new_importer.parent().unwrap_or_else(|| Path::new("")))?;
    let target_parts = normal_path_parts(new_target.parent().unwrap_or_else(|| Path::new("")))?;
    let mut common = 0_usize;
    while common < importer_parts.len()
        && common < target_parts.len()
        && importer_parts[common] == target_parts[common]
    {
        common += 1;
    }
    let mut segments = Vec::new();
    for _ in common..importer_parts.len() {
        segments.push("..".to_owned());
    }
    segments.extend(target_parts[common..].iter().cloned());
    if !index_shorthand {
        segments.push(file_name);
    }
    if segments.is_empty() {
        return Some("./".to_owned());
    }
    let joined = segments.join("/");
    if segments[0] == ".." {
        Some(joined)
    } else {
        Some(format!("./{joined}"))
    }
}

fn module_script_extension(segment: &str) -> Option<&str> {
    let (_, extension) = segment.rsplit_once('.')?;
    matches!(
        extension,
        "ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs"
    )
    .then_some(extension)
}

fn normal_path_parts(path: &Path) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    for component in path.components() {
        match component {
            std::path::Component::Normal(part) => {
                parts.push(part.to_string_lossy().into_owned());
            }
            std::path::Component::CurDir => {}
            _ => return None,
        }
    }
    Some(parts)
}

pub fn references_for_path(
    analysis: &WorkspaceAnalysis,
    language: Language,
    current_path: &Path,
    source: &str,
    cursor_byte: usize,
    files: &[(PathBuf, Language, String)],
) -> Vec<ReferenceLocation> {
    let Some((identifier, _, _)) = identifier_at(source, cursor_byte) else {
        return Vec::new();
    };
    let imported = matches!(language, Language::TypeScript | Language::JavaScript)
        .then(|| {
            namespace_member_definition(analysis, current_path, language, source, cursor_byte)
                .or_else(|| {
                    export_binding_definition(analysis, current_path, language, source, cursor_byte)
                })
                .or_else(|| {
                    imported_definition(analysis, current_path, language, source, &identifier)
                })
        })
        .flatten();
    let same_file = analysis
        .symbols
        .iter()
        .filter(|symbol| symbol.path == current_path && symbol.name == identifier)
        .min_by_key(|symbol| (symbol.byte_start.abs_diff(cursor_byte), symbol.byte_start))
        .map(definition_target);
    let definition = imported.or(same_file);

    let mut normalized_files = files
        .iter()
        .filter(|(path, _, _)| path != current_path)
        .map(|(path, language, text)| (path.as_path(), *language, text.as_str()))
        .collect::<Vec<_>>();
    normalized_files.push((current_path, language, source));

    let mut references = Vec::new();
    if let Some(definition) = definition.as_ref() {
        let definition_symbol = analysis.symbols.iter().find(|symbol| {
            symbol.path == definition.path
                && symbol.byte_start == definition.byte_start
                && symbol.byte_end == definition.byte_end
        });
        let cross_file = matches!(language, Language::TypeScript | Language::JavaScript)
            && definition_symbol.is_some();
        for (path, file_language, text) in &normalized_files {
            if *path == definition.path.as_path() {
                collect_identifier_references(
                    &mut references,
                    path,
                    *file_language,
                    text,
                    &definition.name,
                    Some((definition.byte_start, definition.byte_end)),
                    true,
                );
                if identifier != definition.name {
                    collect_identifier_references(
                        &mut references,
                        path,
                        *file_language,
                        text,
                        &identifier,
                        None,
                        false,
                    );
                }
                if matches!(file_language, Language::TypeScript | Language::JavaScript) {
                    for export in parse_export_references(text) {
                        if export.module.is_some() {
                            continue;
                        }
                        for binding in export.bindings {
                            if binding.imported == definition.name
                                && binding.exported != binding.imported
                            {
                                push_reference(
                                    &mut references,
                                    path,
                                    text,
                                    binding.exported,
                                    binding.exported_start,
                                    binding.exported_end,
                                    false,
                                    false,
                                );
                            }
                        }
                    }
                }
                continue;
            }
            if !cross_file || !matches!(file_language, Language::TypeScript | Language::JavaScript)
            {
                continue;
            }
            let mut collected = false;
            for import in parse_import_references(text) {
                let Some(module_path) =
                    resolve_module_path(path, &import.module, analysis, *file_language)
                else {
                    continue;
                };
                for binding in &import.bindings {
                    if binding.imported == "*" {
                        if collect_namespace_member_references(
                            &mut references,
                            path,
                            *file_language,
                            text,
                            &binding.local,
                            analysis,
                            &module_path,
                            definition,
                        ) {
                            collected = true;
                        }
                        continue;
                    }
                    if binding.imported == "default" {
                        let resolved =
                            exported_definition(analysis, &module_path, "default", &HashSet::new());
                        if !resolved
                            .as_ref()
                            .is_some_and(|target| same_definition_target(target, definition))
                        {
                            continue;
                        }
                        collect_identifier_references(
                            &mut references,
                            path,
                            *file_language,
                            text,
                            &binding.local,
                            None,
                            binding.local == definition.name,
                        );
                        collected = true;
                        continue;
                    }
                    if let Some(namespace_module) = namespace_export_module(
                        analysis,
                        &module_path,
                        &binding.imported,
                        &HashSet::new(),
                    ) {
                        let alias = binding.local.clone();
                        if collect_namespace_member_references(
                            &mut references,
                            path,
                            *file_language,
                            text,
                            &alias,
                            analysis,
                            &namespace_module,
                            definition,
                        ) {
                            collected = true;
                        }
                        push_reference(
                            &mut references,
                            path,
                            text,
                            binding.imported.clone(),
                            binding.imported_start,
                            binding.imported_end,
                            false,
                            false,
                        );
                        continue;
                    }
                    let resolved = exported_definition(
                        analysis,
                        &module_path,
                        &binding.imported,
                        &HashSet::new(),
                    );
                    if !resolved
                        .as_ref()
                        .is_some_and(|target| same_definition_target(target, definition))
                    {
                        continue;
                    }
                    if binding.imported == definition.name {
                        if binding.local == definition.name {
                            collect_identifier_references(
                                &mut references,
                                path,
                                *file_language,
                                text,
                                &binding.local,
                                None,
                                true,
                            );
                        } else {
                            push_reference(
                                &mut references,
                                path,
                                text,
                                definition.name.clone(),
                                binding.imported_start,
                                binding.imported_end,
                                false,
                                true,
                            );
                            collect_identifier_references(
                                &mut references,
                                path,
                                *file_language,
                                text,
                                &binding.local,
                                None,
                                false,
                            );
                        }
                    } else {
                        push_reference(
                            &mut references,
                            path,
                            text,
                            binding.imported.clone(),
                            binding.imported_start,
                            binding.imported_end,
                            false,
                            false,
                        );
                        collect_identifier_references(
                            &mut references,
                            path,
                            *file_language,
                            text,
                            &binding.local,
                            None,
                            false,
                        );
                    }
                    collected = true;
                }
            }
            for export in parse_export_references(text) {
                if let Some(specifier) = export.module.as_deref() {
                    let Some(child_path) =
                        resolve_module_path(path, specifier, analysis, *file_language)
                    else {
                        continue;
                    };
                    for binding in &export.bindings {
                        if binding.imported == "*" {
                            continue;
                        }
                        let resolved = exported_definition(
                            analysis,
                            &child_path,
                            &binding.imported,
                            &HashSet::new(),
                        );
                        if !resolved
                            .as_ref()
                            .is_some_and(|target| same_definition_target(target, definition))
                        {
                            continue;
                        }
                        push_reference(
                            &mut references,
                            path,
                            text,
                            binding.imported.clone(),
                            binding.imported_start,
                            binding.imported_end,
                            false,
                            binding.imported == definition.name,
                        );
                        if binding.exported != binding.imported {
                            push_reference(
                                &mut references,
                                path,
                                text,
                                binding.exported.clone(),
                                binding.exported_start,
                                binding.exported_end,
                                false,
                                false,
                            );
                        }
                        collected = true;
                    }
                    continue;
                }
                for binding in &export.bindings {
                    if binding.imported == "*" {
                        continue;
                    }
                    let local_definition = analysis.symbols.iter().any(|symbol| {
                        symbol.path == *path
                            && symbol.name == binding.imported
                            && symbol.byte_start == definition.byte_start
                            && symbol.byte_end == definition.byte_end
                    });
                    if !local_definition {
                        continue;
                    }
                    push_reference(
                        &mut references,
                        path,
                        text,
                        binding.imported.clone(),
                        binding.imported_start,
                        binding.imported_end,
                        false,
                        binding.imported == definition.name,
                    );
                    if binding.exported != binding.imported {
                        push_reference(
                            &mut references,
                            path,
                            text,
                            binding.exported.clone(),
                            binding.exported_start,
                            binding.exported_end,
                            false,
                            false,
                        );
                    }
                    collected = true;
                }
            }
            if !collected && *path == current_path {
                collect_identifier_references(
                    &mut references,
                    path,
                    *file_language,
                    text,
                    &identifier,
                    None,
                    true,
                );
            }
        }
    } else {
        collect_identifier_references(
            &mut references,
            current_path,
            language,
            source,
            &identifier,
            None,
            true,
        );
    }

    references.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.byte_start.cmp(&right.byte_start))
            .then_with(|| left.byte_end.cmp(&right.byte_end))
    });
    references.dedup_by(|left, right| {
        left.path == right.path
            && left.byte_start == right.byte_start
            && left.byte_end == right.byte_end
    });
    references
}

pub fn apply_reference_renames(
    source: &str,
    path: &Path,
    references: &[ReferenceLocation],
    new_name: &str,
) -> Option<String> {
    let mut replacements = references
        .iter()
        .filter(|reference| reference.path == path && reference.replace_on_rename)
        .map(|reference| {
            (
                reference.byte_start,
                reference.byte_end,
                reference.name.as_str(),
            )
        })
        .collect::<Vec<_>>();
    if replacements.is_empty() {
        return Some(source.to_owned());
    }
    replacements.sort_by_key(|(start, end, _)| (*start, *end));
    if replacements.windows(2).any(|pair| pair[0].1 > pair[1].0) {
        return None;
    }
    let mut next = source.to_owned();
    for (start, end, old_name) in replacements.into_iter().rev() {
        if source.get(start..end) != Some(old_name)
            || end > source.len()
            || !source.is_char_boundary(start)
            || !source.is_char_boundary(end)
        {
            return None;
        }
        next.replace_range(start..end, new_name);
    }
    Some(next)
}

pub fn local_import_alias_at(
    language: Language,
    source: &str,
    cursor_byte: usize,
) -> Option<(String, usize, usize)> {
    if !matches!(language, Language::TypeScript | Language::JavaScript) {
        return None;
    }
    let (name, start, end) = identifier_at(source, cursor_byte)?;
    for import in parse_import_references(source) {
        for binding in import.bindings {
            if binding.local != name {
                continue;
            }
            let is_local_alias = binding.imported == "*"
                || binding.imported == "default"
                || binding.local != binding.imported;
            if is_local_alias && source.get(start..end) == Some(name.as_str()) {
                return Some((name, start, end));
            }
        }
    }
    None
}

pub fn identifier_references_for_path(
    language: Language,
    path: &Path,
    source: &str,
    identifier: &str,
) -> Vec<ReferenceLocation> {
    let mut references = Vec::new();
    collect_identifier_references(
        &mut references,
        path,
        language,
        source,
        identifier,
        None,
        true,
    );
    references
}

#[allow(clippy::too_many_arguments)]
fn collect_identifier_references(
    references: &mut Vec<ReferenceLocation>,
    path: &Path,
    language: Language,
    source: &str,
    identifier: &str,
    definition: Option<(usize, usize)>,
    replace_on_rename: bool,
) {
    let masked = reference_code_mask(source, language);
    for (start, end) in identifier_occurrences(source, &masked, identifier) {
        push_reference(
            references,
            path,
            source,
            identifier.to_owned(),
            start,
            end,
            definition == Some((start, end)),
            replace_on_rename,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_namespace_member_references(
    references: &mut Vec<ReferenceLocation>,
    path: &Path,
    language: Language,
    source: &str,
    namespace: &str,
    analysis: &WorkspaceAnalysis,
    namespace_module: &Path,
    definition: &DefinitionTarget,
) -> bool {
    let masked = reference_code_mask(source, language);
    let mut collected = false;
    for (_, alias_end) in identifier_occurrences(source, &masked, namespace) {
        let Some(member_start) = member_access_identifier_start(&masked, alias_end) else {
            continue;
        };
        let mut member_end = member_start;
        while masked
            .get(member_end)
            .is_some_and(|byte| is_import_identifier_byte(*byte))
        {
            member_end += 1;
        }
        let Some(member) = source.get(member_start..member_end) else {
            continue;
        };
        let resolved = exported_definition(analysis, namespace_module, member, &HashSet::new());
        if !resolved
            .as_ref()
            .is_some_and(|target| same_definition_target(target, definition))
        {
            continue;
        }
        push_reference(
            references,
            path,
            source,
            member.to_owned(),
            member_start,
            member_end,
            false,
            member == definition.name,
        );
        collected = true;
    }
    collected
}

fn same_definition_target(left: &DefinitionTarget, right: &DefinitionTarget) -> bool {
    left.path == right.path
        && left.byte_start == right.byte_start
        && left.byte_end == right.byte_end
}

#[allow(clippy::too_many_arguments)]
fn push_reference(
    references: &mut Vec<ReferenceLocation>,
    path: &Path,
    source: &str,
    name: String,
    byte_start: usize,
    byte_end: usize,
    is_definition: bool,
    replace_on_rename: bool,
) {
    let (line, column) = line_column_at(source, byte_start);
    references.push(ReferenceLocation {
        path: path.to_path_buf(),
        name,
        line,
        column,
        byte_start,
        byte_end,
        is_definition,
        replace_on_rename,
        is_module_path: false,
    });
}

#[allow(clippy::too_many_arguments)]
fn push_module_reference(
    references: &mut Vec<ReferenceLocation>,
    path: &Path,
    source: &str,
    name: &str,
    byte_start: usize,
    byte_end: usize,
    is_definition: bool,
) {
    let (line, column) = line_column_at(source, byte_start);
    references.push(ReferenceLocation {
        path: path.to_path_buf(),
        name: name.to_owned(),
        line,
        column,
        byte_start,
        byte_end,
        is_definition,
        replace_on_rename: false,
        is_module_path: true,
    });
}

fn identifier_occurrences(source: &str, masked: &[u8], identifier: &str) -> Vec<(usize, usize)> {
    if identifier.is_empty() || !identifier.is_ascii() {
        return Vec::new();
    }
    let bytes = identifier.as_bytes();
    let mut occurrences = Vec::new();
    let mut cursor = 0_usize;
    while cursor + bytes.len() <= masked.len() {
        let Some(relative) = masked[cursor..]
            .windows(bytes.len())
            .position(|window| window == bytes)
        else {
            break;
        };
        let start = cursor + relative;
        let end = start + bytes.len();
        let before_is_identifier = start
            .checked_sub(1)
            .is_some_and(|index| is_import_identifier_byte(masked[index]));
        let after_is_identifier = masked
            .get(end)
            .is_some_and(|byte| is_import_identifier_byte(*byte));
        if !before_is_identifier
            && !after_is_identifier
            && source.is_char_boundary(start)
            && source.is_char_boundary(end)
        {
            occurrences.push((start, end));
        }
        cursor = start + 1;
    }
    occurrences
}

fn member_access_identifier_start(masked: &[u8], namespace_end: usize) -> Option<usize> {
    let mut cursor = namespace_end;
    while masked
        .get(cursor)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        cursor += 1;
    }
    if masked.get(cursor) != Some(&b'.') {
        return None;
    }
    cursor += 1;
    while masked
        .get(cursor)
        .is_some_and(|byte| byte.is_ascii_whitespace())
    {
        cursor += 1;
    }
    let first = *masked.get(cursor)?;
    (first.is_ascii_alphabetic() || matches!(first, b'_' | b'$')).then_some(cursor)
}

fn reference_code_mask(source: &str, language: Language) -> Vec<u8> {
    match language {
        Language::TypeScript | Language::JavaScript | Language::Json | Language::Json5 => {
            mask_ts_code(source)
        }
        Language::Rust | Language::C | Language::Cpp => mask_c_like_code(source),
        _ => source.as_bytes().to_vec(),
    }
}

fn mask_c_like_code(source: &str) -> Vec<u8> {
    let bytes = source.as_bytes();
    let mut masked = vec![b' '; bytes.len()];
    let mut index = 0_usize;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        if byte == b'\n' || byte == b'\r' {
            masked[index] = byte;
            index += 1;
        } else if byte == b'/' && next == Some(b'/') {
            index += 2;
            while index < bytes.len() && !matches!(bytes[index], b'\n' | b'\r') {
                index += 1;
            }
        } else if byte == b'/' && next == Some(b'*') {
            index += 2;
            while index + 1 < bytes.len() {
                if bytes[index] == b'*' && bytes[index + 1] == b'/' {
                    index += 2;
                    break;
                }
                if matches!(bytes[index], b'\n' | b'\r') {
                    masked[index] = bytes[index];
                }
                index += 1;
            }
        } else if byte == b'"' {
            index += 1;
            while index < bytes.len() {
                if bytes[index] == b'\\' {
                    index += 2;
                    continue;
                }
                if bytes[index] == b'"' {
                    index += 1;
                    break;
                }
                if matches!(bytes[index], b'\n' | b'\r') {
                    masked[index] = bytes[index];
                }
                index += 1;
            }
        } else {
            masked[index] = byte;
            index += 1;
        }
    }
    masked
}

fn line_column_at(source: &str, byte: usize) -> (usize, usize) {
    let prefix = &source[..byte.min(source.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let line_start = prefix.rfind('\n').map_or(0, |index| index + 1);
    let column = prefix[line_start..].chars().count() + 1;
    (line, column)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImportBinding {
    local: String,
    imported: String,
    imported_start: usize,
    imported_end: usize,
    local_start: usize,
    local_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ImportReference {
    module: String,
    module_start: usize,
    module_end: usize,
    bindings: Vec<ImportBinding>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportBinding {
    exported: String,
    imported: String,
    exported_start: usize,
    exported_end: usize,
    imported_start: usize,
    imported_end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ExportReference {
    module: Option<String>,
    module_span: Option<(usize, usize)>,
    bindings: Vec<ExportBinding>,
    star: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SpannedImportToken {
    kind: ImportTokenKind,
    start: usize,
    end: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ImportTokenKind {
    Identifier(String),
    Module(String),
    Punctuation(char),
}

fn imported_definition(
    analysis: &WorkspaceAnalysis,
    current_path: &Path,
    language: Language,
    source: &str,
    name: &str,
) -> Option<DefinitionTarget> {
    let imports = parse_import_references(source);
    let binding = imports
        .iter()
        .find_map(|reference| {
            reference
                .bindings
                .iter()
                .find(|binding| binding.local == name)
                .map(|binding| (reference, binding))
        })
        .or_else(|| {
            imports.iter().find_map(|reference| {
                reference
                    .bindings
                    .iter()
                    .find(|binding| binding.imported == name)
                    .map(|binding| (reference, binding))
            })
        })?;
    let target_path = resolve_module_path(current_path, &binding.0.module, analysis, language)?;
    let imported = binding.1.imported.as_str();
    if imported != "*"
        && let Some(target) = exported_definition(analysis, &target_path, imported, &HashSet::new())
    {
        return Some(target);
    }
    let mut candidates = analysis
        .symbols
        .iter()
        .filter(|symbol| symbol.path == target_path)
        .collect::<Vec<_>>();
    candidates.sort_by_key(|symbol| {
        (
            !symbol.exported,
            symbol.line,
            symbol.column,
            symbol.byte_start,
        )
    });
    let symbol = match imported {
        "default" => candidates
            .iter()
            .copied()
            .find(|symbol| symbol.is_default)
            .or_else(|| candidates.into_iter().find(|symbol| symbol.exported)),
        "*" => candidates.into_iter().find(|symbol| symbol.exported),
        imported => candidates
            .into_iter()
            .find(|symbol| symbol.name == imported),
    }?;
    Some(definition_target(symbol))
}

fn exported_definition(
    analysis: &WorkspaceAnalysis,
    module_path: &Path,
    exported_name: &str,
    visited: &HashSet<(PathBuf, String)>,
) -> Option<DefinitionTarget> {
    let key = (module_path.to_path_buf(), exported_name.to_owned());
    if visited.contains(&key) {
        return None;
    }
    let mut next_visited = visited.clone();
    next_visited.insert(key);
    let mut direct = analysis.symbols.iter().filter(|symbol| {
        symbol.path == module_path
            && symbol.exported
            && if exported_name == "default" {
                symbol.is_default
            } else {
                symbol.name == exported_name
            }
    });
    if let Some(symbol) = direct.next() {
        return Some(definition_target(symbol));
    }
    let file = analysis
        .files
        .iter()
        .find(|file| file.path == module_path)?;
    if exported_name == "default"
        && let Some(local_name) = file.default_export.as_deref()
    {
        let mut local = analysis
            .symbols
            .iter()
            .filter(|symbol| symbol.path == module_path && symbol.name == local_name)
            .collect::<Vec<_>>();
        local.sort_by_key(|symbol| {
            (
                !symbol.exported,
                symbol.byte_start,
                symbol.line,
                symbol.column,
            )
        });
        if let Some(symbol) = local.into_iter().next() {
            return Some(definition_target(symbol));
        }
    }
    for export in &file.exports {
        if export.star {
            continue;
        }
        for binding in &export.bindings {
            if binding.exported != exported_name {
                continue;
            }
            if let Some(specifier) = export.module.as_deref() {
                let Some(child_path) =
                    resolve_module_path(module_path, specifier, analysis, Language::TypeScript)
                else {
                    continue;
                };
                if binding.imported == "*" {
                    continue;
                }
                if let Some(target) =
                    exported_definition(analysis, &child_path, &binding.imported, &next_visited)
                {
                    return Some(target);
                }
            } else {
                let mut local = analysis
                    .symbols
                    .iter()
                    .filter(|symbol| symbol.path == module_path && symbol.name == binding.imported)
                    .collect::<Vec<_>>();
                local.sort_by_key(|symbol| {
                    (
                        !symbol.exported,
                        symbol.byte_start,
                        symbol.line,
                        symbol.column,
                    )
                });
                if let Some(symbol) = local.into_iter().next() {
                    return Some(definition_target(symbol));
                }
            }
        }
    }
    if exported_name == "default" {
        return None;
    }
    for export in &file.exports {
        if !export.star {
            continue;
        }
        let Some(specifier) = export.module.as_deref() else {
            continue;
        };
        let Some(child_path) =
            resolve_module_path(module_path, specifier, analysis, Language::TypeScript)
        else {
            continue;
        };
        if let Some(target) =
            exported_definition(analysis, &child_path, exported_name, &next_visited)
        {
            return Some(target);
        }
    }
    None
}

fn namespace_export_module(
    analysis: &WorkspaceAnalysis,
    module_path: &Path,
    exported_name: &str,
    visited: &HashSet<(PathBuf, String)>,
) -> Option<PathBuf> {
    let key = (module_path.to_path_buf(), exported_name.to_owned());
    if visited.contains(&key) {
        return None;
    }
    let mut next_visited = visited.clone();
    next_visited.insert(key);
    let file = analysis
        .files
        .iter()
        .find(|file| file.path == module_path)?;
    for export in &file.exports {
        if export.star {
            continue;
        }
        let Some(specifier) = export.module.as_deref() else {
            continue;
        };
        let Some(child_path) =
            resolve_module_path(module_path, specifier, analysis, Language::TypeScript)
        else {
            continue;
        };
        for binding in &export.bindings {
            if binding.exported != exported_name {
                continue;
            }
            if binding.imported == "*" {
                return Some(child_path);
            }
            if let Some(namespace) =
                namespace_export_module(analysis, &child_path, &binding.imported, &next_visited)
            {
                return Some(namespace);
            }
            return None;
        }
    }
    for export in &file.exports {
        if !export.star {
            continue;
        }
        let Some(specifier) = export.module.as_deref() else {
            continue;
        };
        let Some(child_path) =
            resolve_module_path(module_path, specifier, analysis, Language::TypeScript)
        else {
            continue;
        };
        if let Some(namespace) =
            namespace_export_module(analysis, &child_path, exported_name, &next_visited)
        {
            return Some(namespace);
        }
    }
    None
}

fn export_binding_definition(
    analysis: &WorkspaceAnalysis,
    current_path: &Path,
    language: Language,
    source: &str,
    cursor_byte: usize,
) -> Option<DefinitionTarget> {
    let (_, start, end) = identifier_at(source, cursor_byte)?;
    for export in parse_export_references(source) {
        for binding in export.bindings {
            let on_imported = start >= binding.imported_start && end <= binding.imported_end;
            let on_exported = start >= binding.exported_start && end <= binding.exported_end;
            if !on_imported && !on_exported {
                continue;
            }
            if let Some(specifier) = export.module.as_deref() {
                let child_path = resolve_module_path(current_path, specifier, analysis, language)?;
                if binding.imported == "*" {
                    continue;
                }
                if let Some(target) =
                    exported_definition(analysis, &child_path, &binding.imported, &HashSet::new())
                {
                    return Some(target);
                }
            } else if let Some(symbol) = analysis
                .symbols
                .iter()
                .filter(|symbol| symbol.path == current_path && symbol.name == binding.imported)
                .min_by_key(|symbol| (!symbol.exported, symbol.byte_start))
            {
                return Some(definition_target(symbol));
            }
        }
    }
    None
}

fn namespace_member_definition(
    analysis: &WorkspaceAnalysis,
    current_path: &Path,
    language: Language,
    source: &str,
    cursor_byte: usize,
) -> Option<DefinitionTarget> {
    let (member, member_start, _) = identifier_at(source, cursor_byte)?;
    let bytes = source.as_bytes();
    let mut before_member = member_start;
    while before_member > 0 && bytes[before_member - 1].is_ascii_whitespace() {
        before_member -= 1;
    }
    if before_member == 0 || bytes[before_member - 1] != b'.' {
        return None;
    }
    let mut object_end = before_member - 1;
    while object_end > 0 && bytes[object_end - 1].is_ascii_whitespace() {
        object_end -= 1;
    }
    let mut object_start = object_end;
    while object_start > 0 && is_import_identifier_byte(bytes[object_start - 1]) {
        object_start -= 1;
    }
    if object_start == object_end || !source.is_char_boundary(object_start) {
        return None;
    }
    let object = &source[object_start..object_end];
    for import in parse_import_references(source) {
        let Some(module_path) =
            resolve_module_path(current_path, &import.module, analysis, language)
        else {
            continue;
        };
        for binding in import.bindings {
            if binding.local != object {
                continue;
            }
            let namespace_module = if binding.imported == "*" {
                Some(module_path.clone())
            } else {
                namespace_export_module(analysis, &module_path, &binding.imported, &HashSet::new())
            };
            let Some(namespace_module) = namespace_module else {
                continue;
            };
            if let Some(target) =
                exported_definition(analysis, &namespace_module, &member, &HashSet::new())
            {
                return Some(target);
            }
        }
    }
    None
}

fn parse_import_references(source: &str) -> Vec<ImportReference> {
    let masked = mask_ts_code(source);
    let mut references = Vec::new();
    let mut cursor = 0_usize;
    while let Some(index) = find_import_keyword(&masked, cursor) {
        if !source[..index].ends_with('.')
            && let Some(reference) = parse_import_reference(source, index + "import".len())
        {
            references.push(reference);
        }
        cursor = index + "import".len();
    }
    references
}

fn find_import_keyword(masked: &[u8], from: usize) -> Option<usize> {
    let keyword = b"import";
    let mut cursor = from;
    while cursor + keyword.len() <= masked.len() {
        let relative = masked[cursor..]
            .windows(keyword.len())
            .position(|window| window == keyword)?;
        let index = cursor + relative;
        let before = index
            .checked_sub(1)
            .is_none_or(|position| !is_import_identifier_byte(masked[position]));
        let after = index + keyword.len();
        let after = after >= masked.len() || !is_import_identifier_byte(masked[after]);
        if before && after {
            return Some(index);
        }
        cursor = index + 1;
    }
    None
}

fn parse_export_references(source: &str) -> Vec<ExportReference> {
    let masked = mask_ts_code(source);
    let mut references = Vec::new();
    let mut cursor = 0_usize;
    while let Some(index) = find_export_keyword(&masked, cursor) {
        if !source[..index].ends_with('.')
            && let Some(reference) = parse_export_reference(source, index + "export".len())
        {
            references.push(reference);
        }
        cursor = index + "export".len();
    }
    references
}

fn parse_default_export_identifier(source: &str) -> Option<String> {
    let masked = mask_ts_code(source);
    let masked = std::str::from_utf8(&masked).ok()?;
    let bytes = masked.as_bytes();
    let mut cursor = 0_usize;
    while cursor + "export".len() <= masked.len() {
        let relative = masked[cursor..].find("export")?;
        let index = cursor + relative;
        cursor = index + "export".len();
        let before_is_identifier = index
            .checked_sub(1)
            .is_some_and(|position| is_import_identifier_byte(bytes[position]));
        let after_is_identifier = bytes
            .get(cursor)
            .is_some_and(|byte| is_import_identifier_byte(*byte));
        if before_is_identifier || after_is_identifier || source[..index].ends_with('.') {
            continue;
        }
        let after_export = masked[cursor..].trim_start();
        let Some(after_default) = after_export.strip_prefix("default") else {
            continue;
        };
        if after_default
            .chars()
            .next()
            .is_some_and(is_import_identifier_continue)
        {
            continue;
        }
        let rest = after_default.trim_start();
        let name_end = rest
            .char_indices()
            .find(|(_, character)| !is_import_identifier_continue(*character))
            .map_or(rest.len(), |(position, _)| position);
        if name_end == 0 {
            continue;
        }
        let name = &rest[..name_end];
        let Some(first) = name.chars().next() else {
            continue;
        };
        if !is_import_identifier_start(first)
            || matches!(
                name,
                "class" | "function" | "async" | "abstract" | "interface" | "enum"
            )
        {
            continue;
        }
        let remainder = rest[name_end..].trim_start_matches([' ', '\t']);
        if remainder.is_empty() || remainder.starts_with([';', '\n', '\r']) {
            return Some(name.to_owned());
        }
    }
    None
}

fn find_export_keyword(masked: &[u8], from: usize) -> Option<usize> {
    let keyword = b"export";
    let mut cursor = from;
    while cursor + keyword.len() <= masked.len() {
        let relative = masked[cursor..]
            .windows(keyword.len())
            .position(|window| window == keyword)?;
        let index = cursor + relative;
        let before = index
            .checked_sub(1)
            .is_none_or(|position| !is_import_identifier_byte(masked[position]));
        let after = index + keyword.len();
        let after = after >= masked.len() || !is_import_identifier_byte(masked[after]);
        if before && after {
            return Some(index);
        }
        cursor = index + 1;
    }
    None
}

fn parse_export_reference(source: &str, start: usize) -> Option<ExportReference> {
    let mut position = start;
    let limit = (start + 32 * 1024).min(source.len());
    let mut tokens: Vec<SpannedImportToken> = Vec::new();
    while position < limit && tokens.len() < 256 {
        let Some(token) = take_import_token(source, &mut position, limit) else {
            break;
        };
        let ends_statement = matches!(token.kind, ImportTokenKind::Punctuation(';'));
        let module_after_from = matches!(token.kind, ImportTokenKind::Module(_))
            && tokens
                .last()
                .is_some_and(|token| token.kind.is_identifier("from"));
        tokens.push(token);
        if ends_statement || module_after_from {
            break;
        }
    }
    let mut index = 0_usize;
    if tokens
        .first()
        .is_some_and(|token| token.kind.is_identifier("type"))
    {
        index = 1;
    }
    match &tokens.get(index)?.kind {
        ImportTokenKind::Punctuation('*') => {
            index += 1;
            if tokens
                .get(index)
                .is_some_and(|token| token.kind.is_identifier("as"))
            {
                index += 1;
                let (exported, exported_start, exported_end) =
                    expect_import_name(&tokens, &mut index)?;
                expect_import_identifier(&tokens, &mut index, "from")?;
                let Some(SpannedImportToken {
                    kind: ImportTokenKind::Module(module),
                    start,
                    end,
                }) = tokens.get(index)
                else {
                    return None;
                };
                return Some(ExportReference {
                    module: Some(module.clone()),
                    module_span: Some((*start, *end)),
                    bindings: vec![ExportBinding {
                        exported,
                        imported: "*".to_owned(),
                        exported_start,
                        exported_end,
                        imported_start: exported_start,
                        imported_end: exported_end,
                    }],
                    star: false,
                });
            }
            expect_import_identifier(&tokens, &mut index, "from")?;
            let Some(SpannedImportToken {
                kind: ImportTokenKind::Module(module),
                start,
                end,
            }) = tokens.get(index)
            else {
                return None;
            };
            Some(ExportReference {
                module: Some(module.clone()),
                module_span: Some((*start, *end)),
                bindings: Vec::new(),
                star: true,
            })
        }
        ImportTokenKind::Punctuation('{') => {
            index += 1;
            let mut import_bindings = Vec::new();
            parse_named_imports(&tokens, &mut index, &mut import_bindings)?;
            let (module, module_span) = if tokens
                .get(index)
                .is_some_and(|token| token.kind.is_identifier("from"))
            {
                index += 1;
                let Some(SpannedImportToken {
                    kind: ImportTokenKind::Module(module),
                    start,
                    end,
                }) = tokens.get(index)
                else {
                    return None;
                };
                (Some(module.clone()), Some((*start, *end)))
            } else {
                (None, None)
            };
            Some(ExportReference {
                module,
                module_span,
                bindings: import_bindings
                    .into_iter()
                    .map(|binding| ExportBinding {
                        exported: binding.local,
                        imported: binding.imported,
                        exported_start: binding.local_start,
                        exported_end: binding.local_end,
                        imported_start: binding.imported_start,
                        imported_end: binding.imported_end,
                    })
                    .collect(),
                star: false,
            })
        }
        _ => None,
    }
}

fn parse_import_reference(source: &str, start: usize) -> Option<ImportReference> {
    let mut position = start;
    let limit = (start + 32 * 1024).min(source.len());
    let mut tokens: Vec<SpannedImportToken> = Vec::new();
    while position < limit && tokens.len() < 256 {
        let Some(token) = take_import_token(source, &mut position, limit) else {
            break;
        };
        let ends_statement = matches!(token.kind, ImportTokenKind::Punctuation(';'));
        let follows_from = matches!(tokens.last(), Some(token) if token.kind.is_identifier("from"));
        let side_effect_only = matches!(token.kind, ImportTokenKind::Module(_))
            && (tokens.is_empty()
                || (tokens.len() == 1
                    && tokens
                        .first()
                        .is_some_and(|token| token.kind.is_identifier("type"))));
        tokens.push(token);
        if ends_statement || follows_from || side_effect_only {
            break;
        }
    }
    let mut index = 0_usize;
    if tokens
        .first()
        .is_some_and(|token| token.kind.is_identifier("type"))
    {
        index = 1;
    }
    if let Some(SpannedImportToken {
        kind: ImportTokenKind::Module(module),
        start,
        end,
    }) = tokens.get(index)
    {
        return Some(ImportReference {
            module: module.clone(),
            module_start: *start,
            module_end: *end,
            bindings: Vec::new(),
        });
    }
    let mut bindings = Vec::new();
    let mut expect_clause = true;
    while let Some(token) = tokens.get(index) {
        if expect_clause {
            match &token.kind {
                ImportTokenKind::Punctuation('{') => {
                    index += 1;
                    parse_named_imports(&tokens, &mut index, &mut bindings)?;
                }
                ImportTokenKind::Punctuation('*') => {
                    index += 1;
                    expect_import_identifier(&tokens, &mut index, "as")?;
                    let (local, local_start, local_end) = expect_import_name(&tokens, &mut index)?;
                    bindings.push(ImportBinding {
                        local,
                        imported: "*".to_owned(),
                        imported_start: local_start,
                        imported_end: local_end,
                        local_start,
                        local_end,
                    });
                }
                ImportTokenKind::Identifier(name) if name != "from" => {
                    bindings.push(ImportBinding {
                        local: name.clone(),
                        imported: "default".to_owned(),
                        imported_start: token.start,
                        imported_end: token.end,
                        local_start: token.start,
                        local_end: token.end,
                    });
                    index += 1;
                }
                _ => return None,
            }
            expect_clause = false;
        } else {
            match &token.kind {
                ImportTokenKind::Identifier(word) if word == "from" => {
                    index += 1;
                    let Some(SpannedImportToken {
                        kind: ImportTokenKind::Module(module),
                        start,
                        end,
                    }) = tokens.get(index)
                    else {
                        return None;
                    };
                    return Some(ImportReference {
                        module: module.clone(),
                        module_start: *start,
                        module_end: *end,
                        bindings,
                    });
                }
                ImportTokenKind::Punctuation(',') => {
                    index += 1;
                    expect_clause = true;
                }
                _ => return None,
            }
        }
    }
    None
}

fn parse_named_imports(
    tokens: &[SpannedImportToken],
    index: &mut usize,
    bindings: &mut Vec<ImportBinding>,
) -> Option<()> {
    while let Some(token) = tokens.get(*index) {
        match &token.kind {
            ImportTokenKind::Punctuation('}') => {
                *index += 1;
                return Some(());
            }
            ImportTokenKind::Identifier(word) if word == "type" => {
                *index += 1;
            }
            ImportTokenKind::Identifier(_) | ImportTokenKind::Module(_) => {
                let (imported, imported_start, imported_end) = expect_import_name(tokens, index)?;
                let (local, local_start, local_end) = if tokens
                    .get(*index)
                    .is_some_and(|token| token.kind.is_identifier("as"))
                {
                    *index += 1;
                    expect_import_name(tokens, index)?
                } else {
                    (imported.clone(), imported_start, imported_end)
                };
                bindings.push(ImportBinding {
                    local,
                    imported,
                    imported_start,
                    imported_end,
                    local_start,
                    local_end,
                });
                match tokens.get(*index) {
                    Some(SpannedImportToken {
                        kind: ImportTokenKind::Punctuation(','),
                        ..
                    }) => *index += 1,
                    Some(SpannedImportToken {
                        kind: ImportTokenKind::Punctuation('}'),
                        ..
                    }) => {
                        *index += 1;
                        return Some(());
                    }
                    _ => return None,
                }
            }
            _ => return None,
        }
    }
    None
}

fn expect_import_identifier(
    tokens: &[SpannedImportToken],
    index: &mut usize,
    expected: &str,
) -> Option<()> {
    if tokens
        .get(*index)
        .is_some_and(|token| token.kind.is_identifier(expected))
    {
        *index += 1;
        Some(())
    } else {
        None
    }
}

fn expect_import_name(
    tokens: &[SpannedImportToken],
    index: &mut usize,
) -> Option<(String, usize, usize)> {
    let token = tokens.get(*index)?;
    let name = match &token.kind {
        ImportTokenKind::Identifier(name) | ImportTokenKind::Module(name) => name.clone(),
        _ => return None,
    };
    *index += 1;
    Some((name, token.start, token.end))
}

fn take_import_token(source: &str, index: &mut usize, limit: usize) -> Option<SpannedImportToken> {
    let bytes = source.as_bytes();
    loop {
        while *index < limit && bytes[*index].is_ascii_whitespace() {
            *index += 1;
        }
        if *index + 1 < limit && bytes[*index] == b'/' && bytes[*index + 1] == b'/' {
            *index += 2;
            while *index < limit && !matches!(bytes[*index], b'\n' | b'\r') {
                *index += 1;
            }
            continue;
        }
        if *index + 1 < limit && bytes[*index] == b'/' && bytes[*index + 1] == b'*' {
            *index += 2;
            while *index + 1 < limit {
                if bytes[*index] == b'*' && bytes[*index + 1] == b'/' {
                    *index += 2;
                    break;
                }
                *index += 1;
            }
            continue;
        }
        break;
    }
    if *index >= limit {
        return None;
    }
    let token_start = *index;
    let character = source[*index..].chars().next()?;
    if matches!(character, '\'' | '"') {
        let quote = character;
        *index += quote.len_utf8();
        let mut value = String::new();
        while *index < limit {
            let character = source[*index..].chars().next()?;
            *index += character.len_utf8();
            if character == quote {
                return Some(SpannedImportToken {
                    kind: ImportTokenKind::Module(value),
                    start: token_start,
                    end: *index,
                });
            }
            if character == '\\' {
                let escaped = source[*index..].chars().next()?;
                *index += escaped.len_utf8();
                if !matches!(escaped, '\n' | '\r') {
                    value.push(escaped);
                }
            } else {
                value.push(character);
            }
        }
        return None;
    }
    if is_import_identifier_start(character) {
        let start = *index;
        *index += character.len_utf8();
        while *index < limit {
            let character = source[*index..].chars().next()?;
            if !is_import_identifier_continue(character) {
                break;
            }
            *index += character.len_utf8();
        }
        return Some(SpannedImportToken {
            kind: ImportTokenKind::Identifier(source[start..*index].to_owned()),
            start,
            end: *index,
        });
    }
    *index += character.len_utf8();
    Some(SpannedImportToken {
        kind: ImportTokenKind::Punctuation(character),
        start: token_start,
        end: *index,
    })
}

impl ImportTokenKind {
    fn is_identifier(&self, expected: &str) -> bool {
        matches!(self, Self::Identifier(value) if value == expected)
    }
}

fn is_import_identifier_start(character: char) -> bool {
    character.is_alphabetic() || matches!(character, '_' | '$')
}

fn is_import_identifier_continue(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

fn is_import_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$')
}

fn resolve_module_path(
    current_path: &Path,
    specifier: &str,
    analysis: &WorkspaceAnalysis,
    language: Language,
) -> Option<PathBuf> {
    if !specifier.starts_with("./") && !specifier.starts_with("../") {
        return None;
    }
    let mut parts = current_path
        .parent()
        .map(|parent| {
            parent
                .iter()
                .map(|component| component.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    for component in specifier.replace('\\', "/").split('/') {
        match component {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            component => parts.push(component.to_owned()),
        }
    }
    if parts.is_empty() {
        return None;
    }
    let base = parts.iter().collect::<PathBuf>();
    let current_extension = current_path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    let mut extensions = vec!["ts", "tsx", "js", "jsx"];
    if language == Language::JavaScript {
        extensions = vec!["js", "jsx", "ts", "tsx"];
    }
    let mut candidates = Vec::new();
    if let Some(extension) = base.extension().and_then(|value| value.to_str()) {
        let stem = base.with_extension("");
        let prefer_source_mapping =
            !matches!(current_extension, "js" | "jsx") && matches!(extension, "js" | "jsx");
        if prefer_source_mapping {
            for candidate_extension in &extensions {
                if !matches!(*candidate_extension, "js" | "jsx") {
                    candidates.push(stem.with_extension(candidate_extension));
                }
            }
            candidates.push(base.clone());
            for candidate_extension in &extensions {
                if matches!(*candidate_extension, "js" | "jsx") {
                    candidates.push(stem.with_extension(candidate_extension));
                }
            }
        } else {
            candidates.push(base.clone());
            for candidate_extension in &extensions {
                candidates.push(stem.with_extension(candidate_extension));
            }
        }
        if extension == "mjs" {
            candidates.push(base.with_extension("mts"));
        } else if extension == "cjs" {
            candidates.push(base.with_extension("cts"));
        }
    } else {
        candidates.push(base.clone());
        for extension in &extensions {
            candidates.push(base.with_extension(extension));
        }
        for extension in &extensions {
            candidates.push(base.join("index").with_extension(extension));
        }
    }
    candidates.dedup();
    candidates
        .into_iter()
        .find(|candidate| analysis.files.iter().any(|file| file.path == *candidate))
}

pub fn identifier_prefix(source: &str, cursor_byte: usize) -> String {
    let cursor = cursor_byte.min(source.len());
    let bytes = source.as_bytes();
    let mut start = cursor;
    while start > 0 && is_identifier_byte(bytes[start - 1]) {
        start -= 1;
    }
    source
        .get(start..cursor)
        .filter(|value| value.chars().all(is_identifier_char))
        .unwrap_or_default()
        .to_owned()
}

pub fn identifier_at(source: &str, cursor_byte: usize) -> Option<(String, usize, usize)> {
    if source.is_empty() {
        return None;
    }
    let bytes = source.as_bytes();
    let mut cursor = cursor_byte.min(source.len());
    if cursor == bytes.len() || !is_identifier_byte(bytes[cursor]) {
        if cursor == 0 || !is_identifier_byte(bytes[cursor - 1]) {
            return None;
        }
        cursor -= 1;
    }
    let mut start = cursor;
    while start > 0 && is_identifier_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = cursor + 1;
    while end < bytes.len() && is_identifier_byte(bytes[end]) {
        end += 1;
    }
    let text = source.get(start..end)?;
    text.chars()
        .next()
        .filter(|character| character.is_alphabetic() || *character == '_')
        .map(|_| (text.to_owned(), start, end))
}

pub fn is_valid_symbol_name(language: Language, name: &str) -> bool {
    let mut characters = name.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first.is_alphabetic() || matches!(first, '_' | '$'))
        && characters.all(|character| character.is_alphanumeric() || matches!(character, '_' | '$'))
        && !keywords(language).contains(&name)
}

#[allow(clippy::too_many_arguments)]
fn push_completion(
    items: &mut Vec<CompletionItem>,
    seen: &mut HashSet<String>,
    label: &str,
    kind: CompletionKind,
    detail: &str,
    prefix: &str,
    replacement_start: usize,
    replacement_end: usize,
) {
    if items.len() >= 200 || !label.starts_with(prefix) || !seen.insert(label.to_owned()) {
        return;
    }
    items.push(CompletionItem {
        label: label.to_owned(),
        kind,
        detail: detail.to_owned(),
        insert_text: label.to_owned(),
        replacement_start,
        replacement_end,
    });
}

fn keywords(language: Language) -> &'static [&'static str] {
    match language {
        Language::TypeScript | Language::JavaScript => &[
            "async",
            "await",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "continue",
            "default",
            "delete",
            "else",
            "enum",
            "export",
            "extends",
            "finally",
            "for",
            "from",
            "function",
            "if",
            "import",
            "in",
            "instanceof",
            "interface",
            "let",
            "new",
            "of",
            "return",
            "static",
            "switch",
            "this",
            "throw",
            "try",
            "type",
            "typeof",
            "var",
            "void",
            "while",
            "yield",
        ],
        Language::Rust => &[
            "as", "async", "await", "break", "const", "continue", "crate", "else", "enum",
            "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod",
            "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super",
            "trait", "true", "type", "unsafe", "use", "where", "while",
        ],
        Language::C | Language::Cpp => &[
            "auto",
            "bool",
            "break",
            "case",
            "catch",
            "class",
            "const",
            "constexpr",
            "continue",
            "default",
            "delete",
            "do",
            "else",
            "enum",
            "explicit",
            "extern",
            "false",
            "for",
            "if",
            "inline",
            "namespace",
            "new",
            "nullptr",
            "operator",
            "private",
            "protected",
            "public",
            "return",
            "sizeof",
            "static",
            "struct",
            "switch",
            "template",
            "this",
            "throw",
            "true",
            "try",
            "typedef",
            "typename",
            "union",
            "using",
            "virtual",
            "void",
            "while",
        ],
        Language::Json | Language::Json5 => &["true", "false", "null"],
        _ => &[],
    }
}

fn extract_symbols(path: &Path, language: Language, source: &str) -> Vec<SourceSymbol> {
    if language == Language::Markdown {
        return extract_markdown_symbols(path, source);
    }
    if matches!(language, Language::Json | Language::Json5) {
        return extract_json_symbols(path, source, language == Language::Json5);
    }
    if language == Language::Toml {
        return extract_toml_symbols(path, source);
    }
    if !matches!(
        language,
        Language::TypeScript | Language::JavaScript | Language::Rust | Language::C | Language::Cpp
    ) {
        return Vec::new();
    }
    let mut symbols = Vec::new();
    let mut offset = 0;
    for line in source.split_inclusive('\n') {
        let without_newline = line.trim_end_matches(['\r', '\n']);
        if let Some((name, column, kind, exported, is_default)) =
            declaration_on_line(language, without_newline)
        {
            let byte_start = offset + column - 1;
            symbols.push(SourceSymbol {
                name: name.to_owned(),
                kind,
                depth: 0,
                path: path.to_path_buf(),
                line: line_line_number(source, offset),
                column,
                byte_start,
                byte_end: byte_start + name.len(),
                exported,
                is_default,
            });
        }
        offset += line.len();
    }
    if matches!(language, Language::TypeScript | Language::JavaScript) {
        add_ts_member_symbols(path, source, &mut symbols);
        symbols.sort_by_key(|symbol| (symbol.byte_start, symbol.kind as u8));
        symbols.dedup_by_key(|symbol| symbol.byte_start);
    }
    symbols
}

const MAX_EXTRACTED_SYMBOLS: usize = 2_000;

fn extract_markdown_symbols(path: &Path, source: &str) -> Vec<SourceSymbol> {
    let mut symbols = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut offset = 0_usize;
    let mut line_number = 1_usize;
    for line in source.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        if let Some((character, count, after)) = markdown_fence(content) {
            if let Some((open_character, minimum)) = fence {
                if character == open_character
                    && count >= minimum
                    && content[after..].trim().is_empty()
                {
                    fence = None;
                }
            } else {
                fence = Some((character, count));
            }
            offset += line.len();
            line_number += 1;
            continue;
        }
        if fence.is_none()
            && let Some((depth, start, name)) = markdown_heading(content)
            && symbols.len() < MAX_EXTRACTED_SYMBOLS
        {
            let byte_start = offset + start;
            symbols.push(SourceSymbol {
                name: name.to_owned(),
                kind: SymbolKind::Heading,
                depth,
                path: path.to_path_buf(),
                line: line_number,
                column: start + 1,
                byte_start,
                byte_end: byte_start + name.len(),
                exported: false,
                is_default: false,
            });
        }
        offset += line.len();
        line_number += 1;
    }
    symbols
}

fn markdown_fence(line: &str) -> Option<(u8, usize, usize)> {
    let leading = line.bytes().take_while(|byte| *byte == b' ').count();
    if leading > 3 {
        return None;
    }
    let rest = &line[leading..];
    let character = *rest.as_bytes().first()?;
    if !matches!(character, b'`' | b'~') {
        return None;
    }
    let count = rest.bytes().take_while(|byte| *byte == character).count();
    if count < 3 {
        return None;
    }
    let after = leading + count;
    if character == b'`' && line[after..].contains('`') {
        return None;
    }
    Some((character, count, after))
}

fn markdown_heading(line: &str) -> Option<(usize, usize, &str)> {
    let leading = line.bytes().take_while(|byte| *byte == b' ').count();
    if leading > 3 {
        return None;
    }
    let rest = &line[leading..];
    let level = rest.bytes().take_while(|byte| *byte == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let after_marker = &rest[level..];
    if !after_marker.is_empty() && !matches!(after_marker.as_bytes().first(), Some(b' ' | b'\t')) {
        return None;
    }
    let gap = after_marker
        .bytes()
        .take_while(|byte| matches!(byte, b' ' | b'\t'))
        .count();
    let start = leading + level + gap;
    let content = line[start..].trim_end();
    let bytes = content.as_bytes();
    let mut end = bytes.len();
    let mut trailing_hashes = end;
    while trailing_hashes > 0 && bytes[trailing_hashes - 1] == b'#' {
        trailing_hashes -= 1;
    }
    if trailing_hashes < end
        && (trailing_hashes == 0 || matches!(bytes[trailing_hashes - 1], b' ' | b'\t'))
    {
        end = trailing_hashes;
        while end > 0 && matches!(bytes[end - 1], b' ' | b'\t') {
            end -= 1;
        }
    }
    let name = &content[..end];
    (!name.is_empty()).then_some((level - 1, start, name))
}

#[derive(Clone, Copy)]
enum JsonOutlineContainer {
    Object { expecting_key: bool },
    Array,
}

fn extract_json_symbols(path: &Path, source: &str, json5: bool) -> Vec<SourceSymbol> {
    let bytes = source.as_bytes();
    let line_starts = outline_line_starts(source);
    let mut symbols = Vec::new();
    let mut containers = Vec::<JsonOutlineContainer>::new();
    let mut index = 0_usize;
    while index < bytes.len() && symbols.len() < MAX_EXTRACTED_SYMBOLS {
        let trivia_end = skip_json_trivia(bytes, index, json5);
        if trivia_end > index {
            index = trivia_end;
            continue;
        }
        let byte = bytes[index];
        let expecting_key = matches!(
            containers.last(),
            Some(JsonOutlineContainer::Object {
                expecting_key: true
            })
        );
        if expecting_key && (byte == b'"' || (json5 && byte == b'\'')) {
            let Some(string_end) = json_string_end(bytes, index, byte) else {
                break;
            };
            let after_string = skip_json_trivia(bytes, string_end + 1, json5);
            if bytes.get(after_string) == Some(&b':') {
                let raw = &bytes[index + 1..string_end];
                if let Some(name) = outline_label(&decode_json_key(raw))
                    && let Some(symbol) = outline_symbol(
                        path,
                        &name,
                        SymbolKind::Property,
                        outline_container_depth(&containers),
                        index + 1..string_end,
                        &line_starts,
                    )
                {
                    symbols.push(symbol);
                }
                if let Some(JsonOutlineContainer::Object { expecting_key }) = containers.last_mut()
                {
                    *expecting_key = false;
                }
                index = after_string + 1;
            } else {
                index = string_end + 1;
            }
            continue;
        }
        if expecting_key && json5 && is_json5_identifier_start(byte) {
            let start = index;
            let mut end = index + 1;
            while end < bytes.len() && is_json5_identifier_continue(bytes[end]) {
                end += 1;
            }
            let after_key = skip_json_trivia(bytes, end, true);
            if bytes.get(after_key) == Some(&b':') {
                if let Ok(raw) = std::str::from_utf8(&bytes[start..end])
                    && let Some(name) = outline_label(raw)
                    && let Some(symbol) = outline_symbol(
                        path,
                        &name,
                        SymbolKind::Property,
                        outline_container_depth(&containers),
                        start..end,
                        &line_starts,
                    )
                {
                    symbols.push(symbol);
                }
                if let Some(JsonOutlineContainer::Object { expecting_key }) = containers.last_mut()
                {
                    *expecting_key = false;
                }
                index = after_key + 1;
            } else {
                index = end;
            }
            continue;
        }
        match byte {
            b'{' => {
                containers.push(JsonOutlineContainer::Object {
                    expecting_key: true,
                });
                index += 1;
            }
            b'[' => {
                containers.push(JsonOutlineContainer::Array);
                index += 1;
            }
            b'}' => {
                if matches!(containers.last(), Some(JsonOutlineContainer::Object { .. })) {
                    containers.pop();
                }
                index += 1;
            }
            b']' => {
                if matches!(containers.last(), Some(JsonOutlineContainer::Array)) {
                    containers.pop();
                }
                index += 1;
            }
            b',' => {
                if let Some(JsonOutlineContainer::Object { expecting_key }) = containers.last_mut()
                {
                    *expecting_key = true;
                }
                index += 1;
            }
            b'"' | b'\'' if byte == b'"' || json5 => {
                let Some(string_end) = json_string_end(bytes, index, byte) else {
                    break;
                };
                index = string_end + 1;
            }
            _ => index += 1,
        }
    }
    symbols
}

fn outline_line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0_usize];
    for (index, byte) in source.bytes().enumerate() {
        if byte == b'\n' && index + 1 < source.len() {
            starts.push(index + 1);
        }
    }
    starts
}

fn outline_symbol(
    path: &Path,
    name: &str,
    kind: SymbolKind,
    depth: usize,
    range: std::ops::Range<usize>,
    line_starts: &[usize],
) -> Option<SourceSymbol> {
    let line = line_starts.partition_point(|start| *start <= range.start);
    let line_start = *line_starts.get(line.saturating_sub(1))?;
    Some(SourceSymbol {
        name: name.to_owned(),
        kind,
        depth,
        path: path.to_path_buf(),
        line,
        column: range.start.saturating_sub(line_start) + 1,
        byte_start: range.start,
        byte_end: range.end,
        exported: false,
        is_default: false,
    })
}

fn outline_container_depth(containers: &[JsonOutlineContainer]) -> usize {
    containers
        .iter()
        .filter(|container| matches!(container, JsonOutlineContainer::Object { .. }))
        .count()
        .saturating_sub(1)
}

fn skip_json_trivia(bytes: &[u8], mut index: usize, json5: bool) -> usize {
    loop {
        let start = index;
        while bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_whitespace())
        {
            index += 1;
        }
        if json5 && bytes.get(index) == Some(&b'/') {
            match bytes.get(index + 1) {
                Some(b'/') => {
                    index += 2;
                    while index < bytes.len() && !matches!(bytes[index], b'\n' | b'\r') {
                        index += 1;
                    }
                    continue;
                }
                Some(b'*') => {
                    index += 2;
                    while index < bytes.len() {
                        if bytes[index] == b'*' && bytes.get(index + 1) == Some(&b'/') {
                            index += 2;
                            break;
                        }
                        index += 1;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if index == start {
            return index;
        }
    }
}

fn json_string_end(bytes: &[u8], start: usize, quote: u8) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        if bytes[index] == b'\\' {
            index = index.saturating_add(2);
        } else if bytes[index] == quote {
            return Some(index);
        } else {
            index += 1;
        }
    }
    None
}

fn is_json5_identifier_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || matches!(byte, b'_' | b'$')
}

fn is_json5_identifier_continue(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$' | b'-')
}

fn decode_json_key(raw: &[u8]) -> String {
    let Ok(raw) = std::str::from_utf8(raw) else {
        return String::new();
    };
    if raw.contains('\\') {
        let quoted = format!("\"{raw}\"");
        if let Ok(decoded) = serde_json::from_str::<String>(&quoted) {
            return decoded;
        }
    }
    let mut output = String::with_capacity(raw.len());
    let mut characters = raw.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            output.push(character);
            continue;
        }
        match characters.next() {
            Some('n') => output.push('\n'),
            Some('r') => output.push('\r'),
            Some('t') => output.push('\t'),
            Some('b') => output.push('\u{0008}'),
            Some('f') => output.push('\u{000c}'),
            Some('u') => {
                let mut digits = String::with_capacity(4);
                for _ in 0..4 {
                    let Some(character) = characters.next() else {
                        break;
                    };
                    digits.push(character);
                }
                if let Ok(code) = u32::from_str_radix(&digits, 16)
                    && let Some(decoded) = char::from_u32(code)
                {
                    output.push(decoded);
                } else {
                    output.push_str("\\u");
                    output.push_str(&digits);
                }
            }
            Some(escaped) => output.push(escaped),
            None => output.push('\\'),
        }
    }
    output
}

fn outline_label(value: &str) -> Option<String> {
    let compact = value.split_whitespace().collect::<Vec<_>>().join(" ");
    (!compact.is_empty()).then_some(compact)
}

fn extract_toml_symbols(path: &Path, source: &str) -> Vec<SourceSymbol> {
    let mut symbols = Vec::new();
    let mut section_depth = 0_usize;
    let mut multiline: Option<&'static str> = None;
    let mut offset = 0_usize;
    let mut line_number = 1_usize;
    for line in source.split_inclusive('\n') {
        let content = line.trim_end_matches(['\r', '\n']);
        let trimmed = content.trim_start();
        let leading = content.len() - trimmed.len();
        if let Some(delimiter) = multiline {
            if trimmed.matches(delimiter).count() % 2 == 1 {
                multiline = None;
            }
            offset += line.len();
            line_number += 1;
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            offset += line.len();
            line_number += 1;
            continue;
        }
        if trimmed.starts_with('[') {
            let array = trimmed.starts_with("[[");
            let prefix = if array { 2 } else { 1 };
            let body = &trimmed[prefix..];
            if let Some(close) = find_unquoted_byte(body, b']')
                && (!array || body.as_bytes().get(close + 1) == Some(&b']'))
            {
                let name = body[..close].trim_matches(['"', '\'']);
                if let Some(name) = outline_label(name) {
                    let byte_start = offset + leading + prefix;
                    symbols.push(SourceSymbol {
                        name,
                        kind: SymbolKind::Section,
                        depth: 0,
                        path: path.to_path_buf(),
                        line: line_number,
                        column: prefix + 1,
                        byte_start,
                        byte_end: byte_start + close,
                        exported: false,
                        is_default: false,
                    });
                }
                section_depth = 1;
            }
            offset += line.len();
            line_number += 1;
            continue;
        }
        if symbols.len() < MAX_EXTRACTED_SYMBOLS
            && let Some(equals) = find_unquoted_byte(trimmed, b'=')
        {
            let raw_key = trimmed[..equals].trim_end();
            let key = raw_key.trim_matches(['"', '\'']);
            if let Some(name) = outline_label(key) {
                symbols.push(SourceSymbol {
                    name,
                    kind: SymbolKind::Property,
                    depth: section_depth,
                    path: path.to_path_buf(),
                    line: line_number,
                    column: leading + 1,
                    byte_start: offset + leading,
                    byte_end: offset + leading + raw_key.len(),
                    exported: false,
                    is_default: false,
                });
            }
            let value = trimmed[equals + 1..].trim_start();
            for delimiter in ["\"\"\"", "'''"] {
                if value.starts_with(delimiter) && value.matches(delimiter).count() % 2 == 1 {
                    multiline = Some(delimiter);
                    break;
                }
            }
        }
        offset += line.len();
        line_number += 1;
    }
    symbols
}

fn find_unquoted_byte(text: &str, target: u8) -> Option<usize> {
    let mut quote = None;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == open {
                quote = None;
            }
        } else if matches!(byte, b'"' | b'\'') {
            quote = Some(byte);
        } else if byte == target {
            return Some(index);
        }
    }
    None
}

fn add_ts_member_symbols(path: &Path, source: &str, symbols: &mut Vec<SourceSymbol>) {
    let masked = mask_ts_code(source);
    let nested_bodies = symbols
        .iter()
        .filter(|symbol| {
            matches!(
                symbol.kind,
                SymbolKind::Class | SymbolKind::Interface | SymbolKind::Enum | SymbolKind::Function
            )
        })
        .filter_map(|symbol| ts_block_span(&masked, symbol.byte_end))
        .collect::<Vec<_>>();
    symbols.retain(|symbol| {
        !nested_bodies
            .iter()
            .any(|(open, close)| symbol.byte_start > *open && symbol.byte_start < *close)
    });
    let containers = symbols
        .iter()
        .filter(|symbol| {
            matches!(
                symbol.kind,
                SymbolKind::Class | SymbolKind::Interface | SymbolKind::Namespace
            )
        })
        .cloned()
        .collect::<Vec<_>>();
    for container in containers {
        let Some((open, close)) = ts_block_span(&masked, container.byte_end) else {
            continue;
        };
        let body_start = open + 1;
        let mut member_depth = 0_usize;
        let mut offset = 0_usize;
        for line in source[body_start..close].split_inclusive('\n') {
            let line_start = body_start + offset;
            let masked_start = line_start.min(masked.len());
            let masked_end = (line_start + line.len()).min(masked.len());
            let masked_line = &masked[masked_start..masked_end];
            if member_depth == 0
                && let Some((name, column)) =
                    ts_method_on_line(line.trim_end_matches(['\r', '\n']), masked_line)
            {
                let byte_start = line_start + column - 1;
                symbols.push(SourceSymbol {
                    name: name.to_owned(),
                    kind: SymbolKind::Function,
                    depth: 1,
                    path: path.to_path_buf(),
                    line: line_line_number(source, byte_start),
                    column,
                    byte_start,
                    byte_end: byte_start + name.len(),
                    exported: false,
                    is_default: false,
                });
            }
            member_depth += masked_line.iter().filter(|byte| **byte == b'{').count();
            member_depth = member_depth
                .saturating_sub(masked_line.iter().filter(|byte| **byte == b'}').count());
            offset += line.len();
        }
    }
}

fn ts_block_span(masked: &[u8], after: usize) -> Option<(usize, usize)> {
    let open_relative = masked.get(after..)?.iter().position(|byte| *byte == b'{')?;
    let open = after + open_relative;
    let mut depth = 0_usize;
    for (relative, byte) in masked[open..].iter().enumerate() {
        match byte {
            b'{' => depth += 1,
            b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let close = open + relative;
                    return (close > open).then_some((open, close));
                }
            }
            _ => {}
        }
    }
    None
}

fn ts_method_on_line<'a>(line: &'a str, masked_line: &[u8]) -> Option<(&'a str, usize)> {
    let trimmed = line.trim_start();
    let indentation = line.len() - trimmed.len();
    if trimmed.starts_with('@') {
        return None;
    }
    let mut remainder = trimmed;
    let mut removed_total = 0_usize;
    while let Some(rest) = [
        "public",
        "private",
        "protected",
        "static",
        "async",
        "override",
        "get",
        "set",
    ]
    .into_iter()
    .find_map(|modifier| {
        remainder
            .strip_prefix(modifier)
            .filter(|rest| rest.starts_with(char::is_whitespace))
    }) {
        let consumed = remainder.len() - rest.trim_start().len();
        remainder = rest.trim_start();
        removed_total += consumed;
    }
    let masked_start = indentation + removed_total;
    let masked_remainder = masked_line.get(masked_start..)?;
    let masked_remainder = std::str::from_utf8(masked_remainder).ok()?;
    let open = masked_remainder.find('(')?;
    let before = masked_remainder[..open].trim_end();
    let before = before
        .split_once('<')
        .map_or(before, |(before_generics, _)| before_generics)
        .trim_end();
    let name = before.split_whitespace().last()?;
    if matches!(
        name,
        "if" | "for" | "while" | "switch" | "catch" | "with" | "function" | "return"
    ) || name.contains('=')
        || name.contains('.')
        || !name.chars().all(is_identifier_char)
    {
        return None;
    }
    let after_close = masked_remainder[open + 1..]
        .find(')')
        .map(|close| &masked_remainder[open + 1 + close + 1..])?;
    let tail = after_close.trim_start();
    let brace = tail.find('{')?;
    if tail[..brace].contains(';') || tail[..brace].contains('=') {
        return None;
    }
    let column = indentation + removed_total + before.rfind(name)? + 1;
    Some((&line[column - 1..column - 1 + name.len()], column))
}

fn mask_ts_code(source: &str) -> Vec<u8> {
    #[derive(Clone, Copy)]
    enum State {
        Code,
        LineComment,
        BlockComment,
        Quote(u8),
    }

    let bytes = source.as_bytes();
    let mut masked = vec![b' '; bytes.len()];
    let mut state = State::Code;
    let mut index = 0_usize;
    while index < bytes.len() {
        let byte = bytes[index];
        let next = bytes.get(index + 1).copied();
        match state {
            State::Code => {
                if byte == b'\n' || byte == b'\r' {
                    masked[index] = byte;
                    index += 1;
                } else if byte == b'/' && next == Some(b'/') {
                    state = State::LineComment;
                    index += 2;
                } else if byte == b'/' && next == Some(b'*') {
                    state = State::BlockComment;
                    index += 2;
                } else if matches!(byte, b'\'' | b'"' | b'`') {
                    state = State::Quote(byte);
                    index += 1;
                } else {
                    masked[index] = byte;
                    index += 1;
                }
            }
            State::LineComment => {
                if byte == b'\n' || byte == b'\r' {
                    masked[index] = byte;
                    state = State::Code;
                }
                index += 1;
            }
            State::BlockComment => {
                if byte == b'*' && next == Some(b'/') {
                    state = State::Code;
                    index += 2;
                } else {
                    if byte == b'\n' || byte == b'\r' {
                        masked[index] = byte;
                    }
                    index += 1;
                }
            }
            State::Quote(quote) => {
                if byte == b'\\' {
                    if next == Some(b'\n') || next == Some(b'\r') {
                        masked[index + 1] = next.unwrap();
                    }
                    index += 2;
                } else if byte == quote {
                    state = State::Code;
                    index += 1;
                } else {
                    if byte == b'\n' || byte == b'\r' {
                        masked[index] = byte;
                    }
                    index += 1;
                }
            }
        }
    }
    masked
}

fn line_line_number(source: &str, offset: usize) -> usize {
    source.as_bytes()[..offset.min(source.len())]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

fn declaration_on_line(
    language: Language,
    line: &str,
) -> Option<(&str, usize, SymbolKind, bool, bool)> {
    let trimmed = line.trim_start();
    let indentation = line.len() - trimmed.len();
    let exported = matches!(language, Language::Rust) && starts_keyword(trimmed, "pub")
        || matches!(language, Language::TypeScript | Language::JavaScript)
            && starts_keyword(trimmed, "export");
    let is_default = matches!(language, Language::TypeScript | Language::JavaScript)
        && strip_keyword(trimmed, "export")
            .and_then(|after_export| strip_keyword(after_export, "default"))
            .is_some();
    let mut remainder = trimmed;
    loop {
        let removed = if language == Language::Rust {
            strip_modifier(remainder, &["pub", "async", "unsafe", "extern"])
        } else {
            strip_modifier(
                remainder,
                &[
                    "export",
                    "default",
                    "declare",
                    "abstract",
                    "async",
                    "public",
                    "private",
                    "protected",
                    "static",
                ],
            )
        };
        if let Some(next) = removed {
            remainder = next;
        } else {
            break;
        }
    }
    let mut leading = indentation + trimmed.len() - remainder.len();
    if language == Language::Rust && remainder.starts_with("const ") && remainder.contains(" fn ") {
        let function = remainder.find("fn ")?;
        remainder = &remainder[function..];
        leading += function;
    }
    let (keyword, kind) = match language {
        Language::Rust => [
            ("fn", SymbolKind::Function),
            ("struct", SymbolKind::Struct),
            ("enum", SymbolKind::Enum),
            ("trait", SymbolKind::Interface),
            ("type", SymbolKind::Type),
            ("const", SymbolKind::Constant),
            ("static", SymbolKind::Constant),
            ("mod", SymbolKind::Namespace),
        ]
        .into_iter()
        .find(|(keyword, _)| starts_keyword(remainder, keyword))?,
        Language::TypeScript | Language::JavaScript => {
            if let Some(after) = strip_keyword(remainder, "async") {
                let offset = remainder.len() - after.len();
                remainder = after;
                leading += offset;
            }
            [
                ("function", SymbolKind::Function),
                ("class", SymbolKind::Class),
                ("interface", SymbolKind::Interface),
                ("enum", SymbolKind::Enum),
                ("type", SymbolKind::Type),
                ("const", SymbolKind::Constant),
                ("let", SymbolKind::Variable),
                ("var", SymbolKind::Variable),
            ]
            .into_iter()
            .find(|(keyword, _)| starts_keyword(remainder, keyword))?
        }
        Language::C | Language::Cpp => {
            if let Some((kind, keyword)) = [
                (SymbolKind::Namespace, "namespace"),
                (SymbolKind::Class, "class"),
                (SymbolKind::Struct, "struct"),
                (SymbolKind::Enum, "enum"),
                (SymbolKind::Type, "using"),
            ]
            .into_iter()
            .find(|(_, keyword)| starts_optional_template(remainder, keyword))
            {
                (keyword, kind)
            } else {
                let (name, column, kind, exported) =
                    function_symbol_in_c_line(remainder, leading, exported)?;
                return Some((name, column, kind, exported, false));
            }
        }
        _ => return None,
    };
    let after = strip_keyword(remainder, keyword)?;
    let keyword_offset = remainder.len() - after.len();
    let after = strip_cpp_template(after);
    let after = after.trim_start();
    let whitespace = (remainder.len() - keyword_offset).saturating_sub(after.len());
    let name_offset = leading + keyword_offset + whitespace;
    let name = identifier_prefix_until(after)?;
    if matches!(
        name,
        "if" | "for" | "while" | "switch" | "match" | "return" | "new" | "typeof"
    ) {
        return None;
    }
    Some((name, name_offset + 1, kind, exported, is_default))
}

fn function_symbol_in_c_line(
    line: &str,
    leading: usize,
    exported: bool,
) -> Option<(&str, usize, SymbolKind, bool)> {
    let open = line.find('(')?;
    let before = line[..open].trim_end();
    let name = before.split_whitespace().last()?;
    if matches!(
        name,
        "if" | "for" | "while" | "switch" | "catch" | "sizeof" | "return"
    ) || !name.chars().all(is_identifier_char)
    {
        return None;
    }
    let column = leading + line[..open].rfind(name)? + 1;
    Some((name, column, SymbolKind::Function, exported))
}

fn starts_optional_template(text: &str, keyword: &str) -> bool {
    strip_cpp_template(text)
        .trim_start()
        .strip_prefix(keyword)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn strip_cpp_template(text: &str) -> &str {
    let mut text = text.trim_start();
    if let Some(rest) = text.strip_prefix("template") {
        let rest = rest.trim_start();
        if let Some(rest) = rest.strip_prefix('<') {
            let mut depth = 1_usize;
            for (index, character) in rest.char_indices() {
                match character {
                    '<' => depth += 1,
                    '>' => {
                        depth -= 1;
                        if depth == 0 {
                            text = rest[index + 1..].trim_start();
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    text
}

fn strip_modifier<'a>(text: &'a str, modifiers: &[&str]) -> Option<&'a str> {
    for modifier in modifiers {
        if let Some(rest) = strip_keyword(text, modifier) {
            return Some(rest);
        }
    }
    None
}

fn starts_keyword(text: &str, keyword: &str) -> bool {
    text.strip_prefix(keyword)
        .is_some_and(|rest| rest.starts_with(char::is_whitespace))
}

fn strip_keyword<'a>(text: &'a str, keyword: &str) -> Option<&'a str> {
    text.strip_prefix(keyword)
        .filter(|rest| rest.starts_with(char::is_whitespace))
        .map(str::trim_start)
}

fn identifier_prefix_until(text: &str) -> Option<&str> {
    let end = text
        .char_indices()
        .find(|(_, character)| !is_identifier_char(*character))
        .map_or(text.len(), |(index, _)| index);
    let identifier = &text[..end];
    identifier
        .chars()
        .next()
        .filter(|character| character.is_alphabetic() || *character == '_')
        .map(|_| identifier)
}

fn delimiter_diagnostics(path: &Path, language: Language, source: &str) -> Vec<SourceDiagnostic> {
    if !matches!(
        language,
        Language::TypeScript
            | Language::JavaScript
            | Language::Rust
            | Language::C
            | Language::Cpp
            | Language::Json
            | Language::Json5
    ) {
        return Vec::new();
    }
    let rust = language == Language::Rust;
    let c_like = matches!(language, Language::C | Language::Cpp);
    let template_literals = matches!(language, Language::TypeScript | Language::JavaScript);
    let mut diagnostics = Vec::new();
    let mut stack = Vec::<(char, usize, usize)>::new();
    let mut line = 1_usize;
    let mut column = 1_usize;
    let mut index = 0_usize;
    let bytes = source.as_bytes();
    while index < bytes.len() {
        let character = source[index..].chars().next().unwrap();
        let next = source[index + character.len_utf8()..].chars().next();
        if character == '/' && next == Some('/') {
            index += 2;
            column += 2;
            while index < bytes.len() {
                let comment = source[index..].chars().next().unwrap();
                index += comment.len_utf8();
                if comment == '\n' {
                    line += 1;
                    column = 1;
                    break;
                }
                column += 1;
            }
            continue;
        }
        if character == '/' && next == Some('*') {
            let start_line = line;
            let start_column = column;
            let mut depth = 1_usize;
            index += 2;
            column += 2;
            while index < bytes.len() && depth > 0 {
                let comment = source[index..].chars().next().unwrap();
                if rust && comment == '/' && source[index + 1..].starts_with('*') {
                    depth += 1;
                    index += 2;
                    column += 2;
                    continue;
                }
                if comment == '*' && source[index + 1..].starts_with('/') {
                    depth -= 1;
                    index += 2;
                    column += 2;
                    continue;
                }
                index += comment.len_utf8();
                if comment == '\n' {
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
            }
            if depth > 0 {
                diagnostics.push(diagnostic_at(
                    path,
                    start_line,
                    start_column,
                    "syntax.comment.unclosed",
                    "块注释未闭合",
                ));
                break;
            }
            continue;
        }
        if rust
            && matches!(character, 'r' | 'b' | 'c')
            && let Some((end, closed)) = rust_raw_string_span(bytes, index)
        {
            let start_line = line;
            let start_column = column;
            advance_position(source, index, end, &mut line, &mut column);
            index = end;
            if !closed {
                diagnostics.push(diagnostic_at(
                    path,
                    start_line,
                    start_column,
                    "syntax.string.unclosed",
                    "字符串未闭合",
                ));
            }
            continue;
        }
        if c_like
            && character == 'R'
            && next == Some('"')
            && let Some(end) = c_raw_string_end(bytes, index)
        {
            advance_position(source, index, end, &mut line, &mut column);
            index = end;
            continue;
        }
        if rust && character == '\'' {
            if let Some(length) = rust_char_literal_len(bytes, index) {
                advance_position(source, index, index + length, &mut line, &mut column);
                index += length;
            } else {
                index += character.len_utf8();
                column += 1;
            }
            continue;
        }
        if c_like
            && character == '\''
            && index > 0
            && bytes[index - 1].is_ascii_digit()
            && next.is_some_and(|value| value.is_ascii_digit())
        {
            index += 1;
            column += 1;
            continue;
        }
        if character == '"' || character == '\'' || (character == '`' && template_literals) {
            let quote = character;
            let start_line = line;
            let start_column = column;
            let multiline = quote == '`' || rust;
            index += 1;
            column += 1;
            let mut closed = false;
            while index < bytes.len() {
                let value = source[index..].chars().next().unwrap();
                if value == '\\' {
                    index += 1;
                    column += 1;
                    if index < bytes.len() {
                        let escaped = source[index..].chars().next().unwrap();
                        index += escaped.len_utf8();
                        if escaped == '\n' {
                            line += 1;
                            column = 1;
                        } else {
                            column += 1;
                        }
                    }
                    continue;
                }
                index += value.len_utf8();
                if value == quote {
                    column += 1;
                    closed = true;
                    break;
                }
                if value == '\n' {
                    if !multiline {
                        break;
                    }
                    line += 1;
                    column = 1;
                } else {
                    column += 1;
                }
            }
            if !closed && quote != '\'' {
                diagnostics.push(diagnostic_at(
                    path,
                    start_line,
                    start_column,
                    "syntax.string.unclosed",
                    "字符串未闭合",
                ));
            }
            continue;
        }
        match character {
            '(' | '[' | '{' => stack.push((character, line, column)),
            ')' | ']' | '}' => {
                let expected = match character {
                    ')' => '(',
                    ']' => '[',
                    _ => '{',
                };
                if stack.last().is_some_and(|(open, _, _)| *open == expected) {
                    stack.pop();
                } else if let Some((open, open_line, open_column)) = stack.pop() {
                    diagnostics.push(diagnostic_at(
                        path,
                        open_line,
                        open_column,
                        "syntax.delimiter.mismatch",
                        format!("分隔符 `{open}` 与 `{character}` 不匹配"),
                    ));
                } else {
                    diagnostics.push(diagnostic_at(
                        path,
                        line,
                        column,
                        "syntax.delimiter.unmatched",
                        format!("多余的闭合分隔符 `{character}`"),
                    ));
                }
            }
            _ => {}
        }
        index += character.len_utf8();
        if character == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    for (open, open_line, open_column) in stack.into_iter().rev() {
        diagnostics.push(diagnostic_at(
            path,
            open_line,
            open_column,
            "syntax.delimiter.unclosed",
            format!("分隔符 `{open}` 未闭合"),
        ));
    }
    diagnostics
}

fn advance_position(
    source: &str,
    mut index: usize,
    end: usize,
    line: &mut usize,
    column: &mut usize,
) {
    let end = end.min(source.len());
    while index < end {
        let character = source[index..].chars().next().unwrap();
        index += character.len_utf8();
        if character == '\n' {
            *line += 1;
            *column = 1;
        } else {
            *column += 1;
        }
    }
}

fn rust_raw_string_span(bytes: &[u8], position: usize) -> Option<(usize, bool)> {
    if position > 0 && is_ident_byte(bytes[position - 1]) {
        return None;
    }
    let after_prefix = match bytes[position] {
        b'r' => position + 1,
        b'b' | b'c' if bytes.get(position + 1) == Some(&b'r') => position + 2,
        _ => return None,
    };
    let mut hashes = 0_usize;
    let mut cursor = after_prefix;
    while bytes.get(cursor) == Some(&b'#') {
        hashes += 1;
        cursor += 1;
    }
    if bytes.get(cursor) != Some(&b'"') {
        return None;
    }
    let mut scan = cursor + 1;
    while scan < bytes.len() {
        if bytes[scan] == b'"'
            && bytes
                .get(scan + 1..scan + 1 + hashes)
                .is_some_and(|suffix| suffix.iter().all(|byte| *byte == b'#'))
        {
            return Some((scan + 1 + hashes, true));
        }
        scan += 1;
    }
    Some((bytes.len(), false))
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

fn diagnostic_at(
    path: &Path,
    line: usize,
    column: usize,
    code: &str,
    message: impl Into<String>,
) -> SourceDiagnostic {
    SourceDiagnostic {
        path: path.to_path_buf(),
        line,
        column,
        end_line: line,
        end_column: column + 1,
        severity: DiagnosticSeverity::Error,
        code: code.to_owned(),
        message: message.into(),
    }
}

fn is_identifier_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn is_identifier_char(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

#[cfg(test)]
mod tests {
    use super::*;

    fn analysis_with_files(files: &[(&str, &str)]) -> WorkspaceAnalysis {
        let files = files
            .iter()
            .map(|(path, source)| analyze_source(Path::new(path), Language::TypeScript, source))
            .collect::<Vec<_>>();
        WorkspaceAnalysis {
            diagnostics: files
                .iter()
                .flat_map(|file| file.diagnostics.iter().cloned())
                .collect(),
            symbols: files
                .iter()
                .flat_map(|file| file.symbols.iter().cloned())
                .collect(),
            files,
        }
    }

    fn source_entries(files: &[(&str, &str)]) -> Vec<(PathBuf, Language, String)> {
        files
            .iter()
            .map(|(path, source)| {
                (
                    PathBuf::from(path),
                    Language::TypeScript,
                    (*source).to_owned(),
                )
            })
            .collect()
    }

    fn apply_move_edits(path: &str, source: &str, edits: &[ModulePathEdit]) -> String {
        let file_edits = edits
            .iter()
            .filter(|edit| edit.path == Path::new(path))
            .cloned()
            .collect::<Vec<_>>();
        apply_module_path_edits(source, &file_edits).expect("generated module path edits are valid")
    }

    #[test]
    fn resolves_aliased_multiline_typescript_imports_to_the_declaring_file() {
        let index = Path::new("src/pages/Index.ts");
        let counter = "src/components/Counter.ts";
        let decoy = "src/pages/Counter.ts";
        let source = "\
import {
  Counter as CounterService,
} from '../components/Counter';

const service = new CounterService();
";
        let analysis = analysis_with_files(&[
            (counter, "export class Counter {}\n"),
            (decoy, "export class Counter {}\n"),
            (index.to_str().unwrap(), source),
        ]);
        let cursor = source.find("CounterService();").unwrap() + 3;

        let target = definition_for_path(&analysis, Language::TypeScript, index, source, cursor)
            .expect("import alias should resolve");

        assert_eq!(target.path, PathBuf::from(counter));
        assert_eq!(target.name, "Counter");
        assert_eq!((target.line, target.column), (1, 14));
    }

    #[test]
    fn resolves_default_imports_and_typescript_js_extension_imports() {
        let index = Path::new("src/index.ts");
        let logger = "src/lib/logger.ts";
        let source = "\
import Logger from './lib/logger.js';

const logger = new Logger();
";
        let analysis = analysis_with_files(&[
            (
                logger,
                "export const version = 1;\nexport default class Logger {}\n",
            ),
            (
                "src/lib/logger.js",
                "export const version = 2;\nexport default class Logger {}\n",
            ),
            (index.to_str().unwrap(), source),
        ]);
        assert_eq!(
            parse_import_references(source).first().map(|reference| (
                reference.module.as_str(),
                reference
                    .bindings
                    .first()
                    .map(|binding| (binding.local.as_str(), binding.imported.as_str()))
            )),
            Some(("./lib/logger.js", Some(("Logger", "default"))))
        );
        assert_eq!(
            resolve_module_path(index, "./lib/logger.js", &analysis, Language::TypeScript),
            Some(PathBuf::from(logger))
        );
        assert!(analysis.symbols.iter().any(|symbol| {
            symbol.path == Path::new(logger)
                && symbol.name == "Logger"
                && symbol.exported
                && symbol.is_default
        }));
        let cursor = source.rfind("Logger()").unwrap();

        let target = definition_for_path(&analysis, Language::TypeScript, index, source, cursor)
            .expect("default import should resolve through the .js to .ts mapping");

        assert_eq!(target.path, PathBuf::from(logger));
        assert_eq!(target.name, "Logger");
    }

    #[test]
    fn resolves_default_identifier_exports_and_lists_their_references() {
        let logger_path = Path::new("src/logger.ts");
        let app_path = Path::new("src/app.ts");
        let logger = "// export default Fake;\nclass Logger {}\n\nexport default Logger;\n";
        let app = "import Logger from './logger';\nconst instance = new Logger();\n";
        let analysis = analysis_with_files(&[
            (logger_path.to_str().unwrap(), logger),
            (app_path.to_str().unwrap(), app),
        ]);
        let files = source_entries(&[
            (logger_path.to_str().unwrap(), logger),
            (app_path.to_str().unwrap(), app),
        ]);
        let usage = app.rfind("Logger").unwrap();

        let target = definition_for_path(&analysis, Language::TypeScript, app_path, app, usage)
            .expect("export default Identifier should resolve to its local declaration");
        assert_eq!(target.path, logger_path);
        assert_eq!(target.name, "Logger");
        assert_eq!(target.line, 2);

        let references = references_for_path(
            &analysis,
            Language::TypeScript,
            app_path,
            app,
            usage,
            &files,
        );
        assert_eq!(
            references
                .iter()
                .filter(|reference| reference.path == logger_path)
                .count(),
            2
        );
        assert_eq!(
            references
                .iter()
                .filter(|reference| reference.path == app_path)
                .count(),
            2
        );
        assert_eq!(
            apply_reference_renames(logger, logger_path, &references, "Client").unwrap(),
            "// export default Fake;\nclass Client {}\n\nexport default Client;\n"
        );
        assert_eq!(
            apply_reference_renames(app, app_path, &references, "Client").unwrap(),
            "import Client from './logger';\nconst instance = new Client();\n"
        );
    }

    #[test]
    fn resolves_extensionless_typescript_imports_to_typescript_sources() {
        let index = Path::new("src/pages/Index.ts");
        let model = "src/model/User.ts";
        let source = "import { User } from '../model/User';\nconst user: User = new User();\n";
        let analysis = analysis_with_files(&[
            ("src/model/User.js", "export class User {}\n"),
            (model, "export class User {}\n"),
            (index.to_str().unwrap(), source),
        ]);
        let cursor = source.rfind("User();").unwrap();

        let target = definition_for_path(&analysis, Language::TypeScript, index, source, cursor)
            .expect("extensionless TypeScript import should resolve");

        assert_eq!(target.path, PathBuf::from(model));
    }

    #[test]
    fn resolves_star_barrels_and_named_reexports_across_multiple_levels() {
        let counter_path = Path::new("src/components/Counter.ts");
        let components_path = Path::new("src/components/index.ts");
        let root_path = Path::new("src/index.ts");
        let app_path = Path::new("src/pages/App.ts");
        let counter = "export class Counter {}\n";
        let components =
            "export { Counter as CounterPublic } from './Counter';\nexport * from './extras';\n";
        let extras = "export const extra = 1;\n";
        let root = "export * from './components';\n";
        let app = "\
import { CounterPublic as Service } from '../index';

const service = new Service();
";
        let analysis = analysis_with_files(&[
            (counter_path.to_str().unwrap(), counter),
            (components_path.to_str().unwrap(), components),
            ("src/components/extras.ts", extras),
            (root_path.to_str().unwrap(), root),
            (app_path.to_str().unwrap(), app),
        ]);

        let usage = app.find("Service();").unwrap() + 2;
        let target = definition_for_path(&analysis, Language::TypeScript, app_path, app, usage)
            .expect("aliased barrel import should resolve to the declaring symbol");
        assert_eq!(target.path, PathBuf::from(counter_path));
        assert_eq!(target.name, "Counter");

        let alias = components.find("CounterPublic").unwrap() + 3;
        let from_reexport = definition_for_path(
            &analysis,
            Language::TypeScript,
            components_path,
            components,
            alias,
        )
        .expect("a cursor on a re-export binding should jump to its source");
        assert_eq!(from_reexport.path, PathBuf::from(counter_path));
        assert_eq!(from_reexport.name, "Counter");
    }

    #[test]
    fn renames_underlying_symbols_through_barrels_without_breaking_public_aliases() {
        let counter_path = Path::new("src/components/Counter.ts");
        let components_path = Path::new("src/components/index.ts");
        let root_path = Path::new("src/index.ts");
        let app_path = Path::new("src/pages/App.ts");
        let counter = "export class Counter {}\n";
        let components = "export { Counter as CounterPublic } from './Counter';\n";
        let root = "export * from './components';\n";
        let app = "\
import { CounterPublic as Service } from '../index';

const service = new Service();
// CounterPublic and Service in comments are not references.
const text = 'CounterCounterPublicService';
";
        let files = vec![
            (counter_path.to_str().unwrap(), counter),
            (components_path.to_str().unwrap(), components),
            (root_path.to_str().unwrap(), root),
            (app_path.to_str().unwrap(), app),
        ];
        let analysis = analysis_with_files(&files);
        let entries = source_entries(&files);
        let cursor = counter.find("Counter").unwrap() + 2;
        let references = references_for_path(
            &analysis,
            Language::TypeScript,
            counter_path,
            counter,
            cursor,
            &entries,
        );

        assert!(references.iter().any(|reference| {
            reference.path == components_path
                && reference.name == "Counter"
                && reference.replace_on_rename
        }));
        assert!(references.iter().any(|reference| {
            reference.path == components_path
                && reference.name == "CounterPublic"
                && !reference.replace_on_rename
        }));
        assert!(references.iter().any(|reference| {
            reference.path == app_path
                && reference.name == "CounterPublic"
                && !reference.replace_on_rename
        }));
        assert!(references.iter().all(|reference| {
            reference.path != app_path
                || reference.name != "Service"
                || !reference.replace_on_rename
        }));

        let renamed =
            apply_reference_renames(components, components_path, &references, "CounterState")
                .unwrap();
        assert_eq!(
            renamed,
            "export { CounterState as CounterPublic } from './Counter';\n"
        );
        assert_eq!(
            apply_reference_renames(app, app_path, &references, "CounterState").unwrap(),
            app
        );
    }

    #[test]
    fn unaliased_reexport_chains_rename_every_copied_name_and_consumer_reference() {
        let counter_path = Path::new("src/Counter.ts");
        let middle_path = Path::new("src/middle.ts");
        let root_path = Path::new("src/index.ts");
        let app_path = Path::new("src/App.ts");
        let counter = "export class Counter {}\n";
        let middle = "export { Counter } from './Counter';\n";
        let root = "export { Counter } from './middle';\n";
        let app = "\
import { Counter } from './index';

const value = new Counter();
";
        let files = vec![
            (counter_path.to_str().unwrap(), counter),
            (middle_path.to_str().unwrap(), middle),
            (root_path.to_str().unwrap(), root),
            (app_path.to_str().unwrap(), app),
        ];
        let analysis = analysis_with_files(&files);
        let entries = source_entries(&files);
        let references = references_for_path(
            &analysis,
            Language::TypeScript,
            counter_path,
            counter,
            counter.find("Counter").unwrap(),
            &entries,
        );
        let renamed_middle =
            apply_reference_renames(middle, middle_path, &references, "CounterState").unwrap();
        let renamed_root =
            apply_reference_renames(root, root_path, &references, "CounterState").unwrap();
        let renamed_app =
            apply_reference_renames(app, app_path, &references, "CounterState").unwrap();
        assert_eq!(
            renamed_middle,
            "export { CounterState } from './Counter';\n"
        );
        assert_eq!(renamed_root, "export { CounterState } from './middle';\n");
        assert_eq!(
            renamed_app,
            "import { CounterState } from './index';\n\nconst value = new CounterState();\n"
        );
    }

    #[test]
    fn circular_reexports_terminate_and_still_find_reachable_symbols() {
        let a_path = Path::new("src/a.ts");
        let b_path = Path::new("src/b.ts");
        let real_path = Path::new("src/real.ts");
        let app_path = Path::new("src/App.ts");
        let a = "\
// export * from './missing-in-comment';
export * from './b';
export * from './real';
const text = \"export * from './missing-in-string'\";
";
        let b = "export * from './a';\n";
        let real = "export class Counter {}\n";
        let app = "\
import { Counter, Missing } from './a';

const value = new Counter();
Missing();
";
        let analysis = analysis_with_files(&[
            (a_path.to_str().unwrap(), a),
            (b_path.to_str().unwrap(), b),
            (real_path.to_str().unwrap(), real),
            (app_path.to_str().unwrap(), app),
        ]);
        let target = definition_for_path(
            &analysis,
            Language::TypeScript,
            app_path,
            app,
            app.find("Counter();").unwrap(),
        )
        .expect("reachable export after a cycle should resolve");
        assert_eq!(target.path, PathBuf::from(real_path));
        assert!(
            definition_for_path(
                &analysis,
                Language::TypeScript,
                app_path,
                app,
                app.find("Missing();").unwrap(),
            )
            .is_none()
        );
    }

    #[test]
    fn reexports_ignore_non_relative_paths_and_workspace_escapes() {
        let barrel_path = Path::new("src/barrel.ts");
        let app_path = Path::new("src/App.ts");
        let barrel = "\
export * from '@scope/package';
export * from '../../outside';
export { Hidden as Remote } from '../outside';
";
        let app = "\
import { Remote } from './barrel';
Remote();
";
        let analysis = analysis_with_files(&[
            (barrel_path.to_str().unwrap(), barrel),
            (app_path.to_str().unwrap(), app),
        ]);
        assert!(parse_export_references(barrel).len() == 3);
        assert!(
            definition_for_path(
                &analysis,
                Language::TypeScript,
                app_path,
                app,
                app.find("Remote();").unwrap(),
            )
            .is_none()
        );
    }

    #[test]
    fn namespace_imports_resolve_members_through_barrels_and_namespace_exports() {
        let counter_path = Path::new("src/components/Counter.ts");
        let components_path = Path::new("src/components/index.ts");
        let app_path = Path::new("src/App.ts");
        let counter = "export class Counter {}\n";
        let components = "\
export * from './Counter';
export * as CounterNS from './Counter';
";
        let app = "\
import * as Components from './components';
import { CounterNS } from './components';

const first = new Components.Counter();
const second = new CounterNS.Counter();
";
        let files = vec![
            (counter_path.to_str().unwrap(), counter),
            (components_path.to_str().unwrap(), components),
            (app_path.to_str().unwrap(), app),
        ];
        let analysis = analysis_with_files(&files);
        let entries = source_entries(&files);
        let first = app.find("Components.Counter").unwrap() + "Components.".len();
        let target = definition_for_path(&analysis, Language::TypeScript, app_path, app, first)
            .expect("namespace member through a star barrel should resolve");
        assert_eq!(target.path, PathBuf::from(counter_path));
        let second = app.find("CounterNS.Counter").unwrap() + "CounterNS.".len();
        let target = definition_for_path(&analysis, Language::TypeScript, app_path, app, second)
            .expect("member of an exported namespace should resolve");
        assert_eq!(target.path, PathBuf::from(counter_path));

        let references = references_for_path(
            &analysis,
            Language::TypeScript,
            counter_path,
            counter,
            counter.find("Counter").unwrap(),
            &entries,
        );
        let renamed = apply_reference_renames(app, app_path, &references, "CounterState").unwrap();
        assert_eq!(
            renamed,
            "\
import * as Components from './components';
import { CounterNS } from './components';

const first = new Components.CounterState();
const second = new CounterNS.CounterState();
"
        );
    }

    #[test]
    fn imported_definition_ignores_non_relative_packages_and_path_escapes() {
        let index = Path::new("src/pages/index.ts");
        let source = "import { Remote } from '@scope/remote';\nRemote();\n";
        let analysis = analysis_with_files(&[(index.to_str().unwrap(), source)]);

        assert!(
            resolve_module_path(index, "@scope/remote", &analysis, Language::TypeScript).is_none()
        );
        assert!(
            resolve_module_path(index, "../../outside", &analysis, Language::TypeScript).is_none()
        );
        assert!(
            definition_for_path(
                &analysis,
                Language::TypeScript,
                index,
                source,
                source.find("Remote();").unwrap(),
            )
            .is_none()
        );
    }

    #[test]
    fn same_file_definitions_take_priority_over_ambiguous_workspace_names() {
        let index = Path::new("src/index.ts");
        let source = "class Widget {}\nconst widget = new Widget();\n";
        let analysis = analysis_with_files(&[
            ("src/other.ts", "export class Widget {}\n"),
            (index.to_str().unwrap(), source),
        ]);
        let cursor = source.rfind("Widget").unwrap();

        let target =
            definition_for_path(&analysis, Language::TypeScript, index, source, cursor).unwrap();

        assert_eq!(target.path, PathBuf::from(index));
    }

    #[test]
    fn typescript_local_names_do_not_fall_back_to_unrelated_workspace_symbols() {
        let index = Path::new("src/index.ts");
        let source = "export function greet(name: string) {\n  return name;\n}\n";
        let analysis = analysis_with_files(&[
            ("src/workspace.rs", "pub fn name() {}\n"),
            (index.to_str().unwrap(), source),
        ]);
        let cursor = source.rfind("name").unwrap();

        assert!(
            definition_for_path(&analysis, Language::TypeScript, index, source, cursor).is_none()
        );
        assert!(
            definition_for_path(&analysis, Language::JavaScript, index, source, cursor).is_none()
        );
    }

    #[test]
    fn module_specifiers_resolve_to_target_files_from_imports_and_reexports() {
        let index = Path::new("src/pages/index.ts");
        let logger = "src/lib/logger.ts";
        let source = "\
import Logger from '../lib/logger.js';
import '../lib/logger';
export { Logger as PublicLogger } from '../lib/logger';
const text = '../lib/logger';
";
        let analysis = analysis_with_files(&[
            (logger, "export default class Logger {}\n"),
            (index.to_str().unwrap(), source),
        ]);

        for needle in ["'../lib/logger.js'", "'../lib/logger'"] {
            let cursor = source.find(needle).unwrap() + 3;
            let target =
                definition_for_path(&analysis, Language::TypeScript, index, source, cursor)
                    .expect("import specifier should resolve to its module file");
            assert_eq!(target.path, PathBuf::from(logger));
            assert_eq!(target.name, "logger");
            assert_eq!((target.line, target.column), (1, 1));
        }

        let reexport = source.find("from '../lib/logger'").unwrap() + "from ".len() + 2;
        let target = definition_for_path(&analysis, Language::TypeScript, index, source, reexport)
            .expect("re-export specifier should resolve to its module file");
        assert_eq!(target.path, PathBuf::from(logger));
        assert_eq!(
            definition_for_path(
                &analysis,
                Language::JavaScript,
                index,
                source,
                source.find("'../lib/logger.js'").unwrap() + 3,
            )
            .map(|target| target.path),
            Some(PathBuf::from(logger))
        );
        let string_literal = source.find("const text = '../lib/logger';").unwrap() + 20;
        assert!(
            definition_for_path(
                &analysis,
                Language::TypeScript,
                index,
                source,
                string_literal
            )
            .is_none()
        );
    }

    #[test]
    fn module_references_cover_imports_reexports_and_target_definition() {
        let logger = Path::new("src/lib/logger.ts");
        let barrel = Path::new("src/lib/index.ts");
        let app = Path::new("src/pages/App.ts");
        let other = Path::new("src/other.ts");
        let helper = Path::new("src/pages/helper.ts");
        let notes = Path::new("docs/notes.md");
        let logger_source = "export default class Logger {}\n";
        let barrel_source = "export { default as Logger } from './logger';\n";
        let app_source = "\
import Logger from '../lib/logger.js';
import '../lib/logger';
import { default as Log } from '../lib';
export { Logger as PublicLogger } from '../lib/logger';
// import '../lib/logger';
const text = '../lib/logger';
import fs from 'node:fs';
import helper from './helper';
";
        let other_source = "import Logger from './lib/logger';\n";
        let helper_source = "export const value = 1;\n";
        let notes_source = "import '../lib/logger';\n";
        let analysis = analysis_with_files(&[
            (logger.to_str().unwrap(), logger_source),
            (barrel.to_str().unwrap(), barrel_source),
            (app.to_str().unwrap(), app_source),
            (other.to_str().unwrap(), other_source),
            (helper.to_str().unwrap(), helper_source),
        ]);
        let files = vec![
            (
                logger.to_path_buf(),
                Language::TypeScript,
                logger_source.to_owned(),
            ),
            (
                barrel.to_path_buf(),
                Language::TypeScript,
                barrel_source.to_owned(),
            ),
            (
                app.to_path_buf(),
                Language::TypeScript,
                app_source.to_owned(),
            ),
            (
                other.to_path_buf(),
                Language::TypeScript,
                other_source.to_owned(),
            ),
            (
                helper.to_path_buf(),
                Language::TypeScript,
                helper_source.to_owned(),
            ),
            (
                notes.to_path_buf(),
                Language::Markdown,
                notes_source.to_owned(),
            ),
        ];
        let cursor = app_source.find("../lib/logger.js").unwrap() + 3;

        assert_eq!(
            import_specifier_text(app_source, cursor).as_deref(),
            Some("../lib/logger.js")
        );
        let references = module_references_for_path(
            &analysis,
            Language::TypeScript,
            app,
            app_source,
            cursor,
            &files,
        )
        .expect("cursor inside an import specifier should find module references");

        assert_eq!(references.len(), 6);
        assert!(references.iter().all(|reference| {
            reference.is_module_path && !reference.replace_on_rename && reference.name == "logger"
        }));
        let definition = references
            .iter()
            .find(|reference| reference.is_definition)
            .expect("the target module should be listed as the definition");
        assert_eq!(definition.path, logger);
        assert_eq!(
            (
                definition.line,
                definition.column,
                definition.byte_start,
                definition.byte_end
            ),
            (1, 1, 0, 0)
        );
        let app_references = references
            .iter()
            .filter(|reference| reference.path == app && !reference.is_definition)
            .collect::<Vec<_>>();
        assert_eq!(
            app_references
                .iter()
                .map(|reference| &app_source[reference.byte_start..reference.byte_end])
                .collect::<Vec<_>>(),
            vec!["'../lib/logger.js'", "'../lib/logger'", "'../lib/logger'"]
        );
        assert!(references.iter().any(|reference| reference.path == barrel));
        assert!(references.iter().any(|reference| reference.path == other));
        assert!(
            references
                .iter()
                .all(|reference| reference.path != helper && reference.path != notes)
        );
        assert!(references.windows(2).all(|pair| {
            (&pair[0].path, pair[0].byte_start, pair[0].byte_end)
                <= (&pair[1].path, pair[1].byte_start, pair[1].byte_end)
        }));
    }

    #[test]
    fn module_references_ignore_escaped_package_and_plain_string_specifiers() {
        let app = Path::new("src/App.ts");
        let source = "\
import 'node:fs';
import '../../../outside';
const text = './helper';
";
        let analysis = analysis_with_files(&[
            ("src/App.ts", source),
            ("src/helper.ts", "export const helper = 1;\n"),
        ]);
        let files = source_entries(&[
            ("src/App.ts", source),
            ("src/helper.ts", "export const helper = 1;\n"),
        ]);
        let find = |language: Language, needle: &str| {
            module_references_for_path(
                &analysis,
                language,
                app,
                source,
                source.find(needle).unwrap() + 2,
                &files,
            )
        };

        assert_eq!(find(Language::TypeScript, "node:fs"), Some(Vec::new()));
        assert_eq!(
            find(Language::TypeScript, "../../../outside"),
            Some(Vec::new())
        );
        assert_eq!(find(Language::TypeScript, "./helper"), None);
        assert_eq!(find(Language::Rust, "./helper"), None);
    }

    #[test]
    fn module_references_prefer_unsaved_buffers_over_disk_snapshots() {
        let app = Path::new("src/App.ts");
        let target = Path::new("src/target.ts");
        let unrelated = Path::new("src/unrelated.ts");
        let disk_app = "import './target';\n";
        let disk_target = "export const target = 1;\n";
        let disk_unrelated = "export const unrelated = 1;\n";
        let analysis = analysis_with_files(&[
            (app.to_str().unwrap(), disk_app),
            (target.to_str().unwrap(), disk_target),
            (unrelated.to_str().unwrap(), disk_unrelated),
        ]);
        let files = source_entries(&[
            (app.to_str().unwrap(), disk_app),
            (target.to_str().unwrap(), disk_target),
            (unrelated.to_str().unwrap(), disk_unrelated),
        ]);
        let unsaved_app = "import './unrelated';\n";
        let cursor = unsaved_app.find("./unrelated").unwrap() + 3;

        let references = module_references_for_path(
            &analysis,
            Language::TypeScript,
            app,
            unsaved_app,
            cursor,
            &files,
        )
        .unwrap();

        assert_eq!(references.len(), 2);
        assert!(references.iter().all(|reference| reference.path != target));
        assert!(
            references
                .iter()
                .any(|reference| reference.path == unrelated && reference.is_definition)
        );
        assert!(
            references
                .iter()
                .any(|reference| reference.path == app && !reference.is_definition)
        );
    }

    #[test]
    fn module_references_resolve_javascript_and_directory_index_files() {
        let main = Path::new("src/main.js");
        let index = Path::new("src/lib/index.js");
        let widget = Path::new("src/lib/widget.js");
        let main_source = "import { widget } from './lib';\n";
        let index_source = "export { widget } from './widget.js';\n";
        let widget_source = "export const widget = 1;\n";
        let files = vec![
            (
                main.to_path_buf(),
                Language::JavaScript,
                main_source.to_owned(),
            ),
            (
                index.to_path_buf(),
                Language::JavaScript,
                index_source.to_owned(),
            ),
            (
                widget.to_path_buf(),
                Language::JavaScript,
                widget_source.to_owned(),
            ),
        ];
        let analysis = WorkspaceAnalysis {
            diagnostics: Vec::new(),
            symbols: Vec::new(),
            files: files
                .iter()
                .map(|(path, language, source)| analyze_source(path, *language, source))
                .collect(),
        };

        let barrel_references = module_references_for_path(
            &analysis,
            Language::JavaScript,
            main,
            main_source,
            main_source.find("./lib").unwrap() + 2,
            &files,
        )
        .unwrap();
        assert_eq!(barrel_references.len(), 2);
        assert!(
            barrel_references
                .iter()
                .any(|reference| reference.path == index && reference.is_definition)
        );
        assert!(
            barrel_references
                .iter()
                .any(|reference| reference.path == main)
        );

        let widget_references = module_references_for_path(
            &analysis,
            Language::JavaScript,
            index,
            index_source,
            index_source.find("./widget.js").unwrap() + 3,
            &files,
        )
        .unwrap();
        assert_eq!(widget_references.len(), 2);
        assert!(
            widget_references
                .iter()
                .any(|reference| reference.path == widget && reference.is_definition)
        );
        assert!(
            widget_references
                .iter()
                .any(|reference| reference.path == index)
        );
    }

    #[test]
    fn module_move_edits_rewrite_imports_reexports_and_preserve_literal_styles() {
        let logger = Path::new("src/lib/logger.ts");
        let barrel = Path::new("src/lib/index.ts");
        let app = Path::new("src/pages/App.ts");
        let notes = Path::new("docs/notes.md");
        let logger_source = "export class Logger {}\n";
        let barrel_source = "\
export { Logger } from './logger';
export { Logger as Legacy } from './logger.js';
";
        let app_source = "\
import Logger from '../lib/logger';
import Legacy from '../lib/logger.js';
import { Logger as FromBarrel } from '../lib';
import Explicit from '../lib/index';
import Package from 'lib/logger';
// import '../lib/logger';
const sample = '../lib/logger';
";
        let notes_source = "import '../lib/logger';\n";
        let analysis = analysis_with_files(&[
            (logger.to_str().unwrap(), logger_source),
            (barrel.to_str().unwrap(), barrel_source),
            (app.to_str().unwrap(), app_source),
        ]);
        let files = vec![
            (
                logger.to_path_buf(),
                Language::TypeScript,
                logger_source.to_owned(),
            ),
            (
                barrel.to_path_buf(),
                Language::TypeScript,
                barrel_source.to_owned(),
            ),
            (
                app.to_path_buf(),
                Language::TypeScript,
                app_source.to_owned(),
            ),
            (
                notes.to_path_buf(),
                Language::Markdown,
                notes_source.to_owned(),
            ),
        ];
        let destination = Path::new("src/lib/client.ts");

        let edits = module_path_edits_for_move(&analysis, logger, destination, false, &files);

        assert_eq!(edits.len(), 4);
        assert!(edits.iter().all(|edit| edit.path != notes));
        assert_eq!(
            apply_move_edits(app.to_str().unwrap(), app_source, &edits),
            "\
import Logger from '../lib/client';
import Legacy from '../lib/client.js';
import { Logger as FromBarrel } from '../lib';
import Explicit from '../lib/index';
import Package from 'lib/logger';
// import '../lib/logger';
const sample = '../lib/logger';
"
        );
        assert_eq!(
            apply_move_edits(barrel.to_str().unwrap(), barrel_source, &edits),
            "\
export { Logger } from './client';
export { Logger as Legacy } from './client.js';
"
        );
        assert!(edits.windows(2).all(|pair| {
            (&pair[0].path, pair[0].byte_start) <= (&pair[1].path, pair[1].byte_start)
        }));
    }

    #[test]
    fn module_move_edits_relocate_importers_inside_a_moved_directory() {
        let auth = Path::new("src/features/auth");
        let index = Path::new("src/features/auth/index.ts");
        let session = Path::new("src/features/auth/session.ts");
        let view = Path::new("src/features/auth/view.ts");
        let util = Path::new("src/features/shared/util.ts");
        let app = Path::new("src/pages/App.ts");
        let index_source = "export * from './session';\n";
        let session_source = "export const session = 1;\n";
        let view_source = "\
import { session } from './session';
import { util } from '../shared/util';
export const preview = [session, util];
";
        let util_source = "export const util = 1;\n";
        let app_source = "\
import { session } from '../features/auth/session';
import { session as current } from '../features/auth';
";
        let analysis = analysis_with_files(&[
            (index.to_str().unwrap(), index_source),
            (session.to_str().unwrap(), session_source),
            (view.to_str().unwrap(), view_source),
            (util.to_str().unwrap(), util_source),
            (app.to_str().unwrap(), app_source),
        ]);
        let files = source_entries(&[
            (index.to_str().unwrap(), index_source),
            (session.to_str().unwrap(), session_source),
            (view.to_str().unwrap(), view_source),
            (util.to_str().unwrap(), util_source),
            (app.to_str().unwrap(), app_source),
        ]);
        let destination = Path::new("src/features/account");

        let edits = module_path_edits_for_move(&analysis, auth, destination, true, &files);

        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit.path == app));
        assert_eq!(
            apply_move_edits(app.to_str().unwrap(), app_source, &edits),
            "\
import { session } from '../features/account/session';
import { session as current } from '../features/account';
"
        );
        assert!(apply_move_edits(index.to_str().unwrap(), index_source, &edits) == index_source);
        assert!(apply_move_edits(view.to_str().unwrap(), view_source, &edits) == view_source);
    }

    #[test]
    fn module_move_edits_rewrite_imports_and_reexports_inside_a_moved_file() {
        let app = Path::new("src/pages/App.ts");
        let logger = Path::new("src/lib/logger.ts");
        let app_source = "\
import { log } from '../lib/logger';
export { Logger } from '../lib/logger';
const text = '../lib/logger';
";
        let logger_source = "export const log = 1;\nexport class Logger {}\n";
        let analysis = analysis_with_files(&[
            (app.to_str().unwrap(), app_source),
            (logger.to_str().unwrap(), logger_source),
        ]);
        let files = source_entries(&[
            (app.to_str().unwrap(), app_source),
            (logger.to_str().unwrap(), logger_source),
        ]);
        let destination = Path::new("src/features/auth/App.ts");

        let edits = module_path_edits_for_move(&analysis, app, destination, false, &files);

        assert_eq!(edits.len(), 2);
        assert!(edits.iter().all(|edit| edit.path == destination));
        assert_eq!(
            apply_move_edits(destination.to_str().unwrap(), app_source, &edits),
            "\
import { log } from '../../lib/logger';
export { Logger } from '../../lib/logger';
const text = '../lib/logger';
"
        );
    }

    #[test]
    fn module_move_edits_track_index_shorthand_and_module_extensions() {
        let index = Path::new("src/lib/index.ts");
        let entry = Path::new("src/lib/entry.ts");
        let logger = Path::new("src/lib/logger.ts");
        let app = Path::new("src/app.ts");
        let index_source = "export const value = 1;\n";
        let entry_source = "export const entry = 1;\n";
        let logger_source = "export const logger = 1;\n";

        let shorthand_import = "import { value } from './lib';\n";
        let analysis = analysis_with_files(&[
            (index.to_str().unwrap(), index_source),
            (app.to_str().unwrap(), shorthand_import),
        ]);
        let files = source_entries(&[
            (index.to_str().unwrap(), index_source),
            (app.to_str().unwrap(), shorthand_import),
        ]);
        let edits = module_path_edits_for_move(
            &analysis,
            index,
            Path::new("src/lib/entry.ts"),
            false,
            &files,
        );
        assert_eq!(
            apply_move_edits(app.to_str().unwrap(), shorthand_import, &edits),
            "import { value } from './lib/entry';\n"
        );

        let explicit_import = "import { entry } from './lib/entry';\n";
        let analysis = analysis_with_files(&[
            (entry.to_str().unwrap(), entry_source),
            (app.to_str().unwrap(), explicit_import),
        ]);
        let files = source_entries(&[
            (entry.to_str().unwrap(), entry_source),
            (app.to_str().unwrap(), explicit_import),
        ]);
        let edits = module_path_edits_for_move(
            &analysis,
            entry,
            Path::new("src/lib/index.ts"),
            false,
            &files,
        );
        assert_eq!(
            apply_move_edits(app.to_str().unwrap(), explicit_import, &edits),
            "import { entry } from './lib/index';\n"
        );

        let extension_imports = "\
import { logger } from './lib/logger.js';
import { logger as plain } from './lib/logger';
";
        let analysis = analysis_with_files(&[
            (logger.to_str().unwrap(), logger_source),
            (app.to_str().unwrap(), extension_imports),
        ]);
        let files = source_entries(&[
            (logger.to_str().unwrap(), logger_source),
            (app.to_str().unwrap(), extension_imports),
        ]);
        let edits = module_path_edits_for_move(
            &analysis,
            logger,
            Path::new("src/lib/client.mts"),
            false,
            &files,
        );
        assert_eq!(
            apply_move_edits(app.to_str().unwrap(), extension_imports, &edits),
            "\
import { logger } from './lib/client.mts';
import { logger as plain } from './lib/client.mts';
"
        );
    }

    #[test]
    fn apply_module_path_edits_rejects_invalid_or_overlapping_ranges() {
        let path = PathBuf::from("src/app.ts");
        let source = "import './a';\n";
        let valid = ModulePathEdit {
            path: path.clone(),
            byte_start: 8,
            byte_end: 11,
            replacement: "./b".to_owned(),
        };
        assert_eq!(
            apply_module_path_edits(source, std::slice::from_ref(&valid)),
            Some("import './b';\n".to_owned())
        );
        let overlapping = ModulePathEdit {
            path: path.clone(),
            byte_start: 9,
            byte_end: 11,
            replacement: "./c".to_owned(),
        };
        assert_eq!(
            apply_module_path_edits(source, &[valid.clone(), overlapping]),
            None
        );
        let out_of_bounds = ModulePathEdit {
            path,
            byte_start: 9,
            byte_end: 100,
            replacement: "./c".to_owned(),
        };
        assert_eq!(apply_module_path_edits(source, &[out_of_bounds]), None);
    }

    #[test]
    fn import_path_completion_offers_relative_files_and_directories() {
        let index = Path::new("src/pages/App.ts");
        let source = "import { } from './";
        let analysis = analysis_with_files(&[
            ("src/pages/widget.ts", "export const widget = 1;\n"),
            (
                "src/pages/components/Counter.ts",
                "export class Counter {}\n",
            ),
            (
                "src/pages/components/index.ts",
                "export * from './Counter';\n",
            ),
            ("src/lib/logger.ts", "export const logger = 1;\n"),
            ("src/pages/notes.md", "# notes\n"),
            (index.to_str().unwrap(), source),
        ]);
        assert!(in_import_specifier(source, source.len()));
        let items = complete_import_specifiers(
            &analysis,
            Language::TypeScript,
            index,
            source,
            source.len(),
        )
        .expect("cursor inside an import string should use path completions");
        let labels = items
            .iter()
            .map(|item| {
                (
                    item.label.as_str(),
                    item.insert_text.as_str(),
                    item.detail.as_str(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            labels,
            vec![
                ("components/", "./components/", "目录"),
                ("widget", "./widget", "widget.ts"),
            ]
        );
        assert!(items.iter().all(|item| {
            item.kind == CompletionKind::ModulePath
                && item.replacement_start == "import { } from '".len()
                && item.replacement_end == source.len()
        }));
    }

    #[test]
    fn import_path_completion_recognizes_only_module_string_contexts() {
        let index = Path::new("src/pages/App.ts");
        let analysis = analysis_with_files(&[
            ("src/pages/widget.ts", "export const widget = 1;\n"),
            (
                "src/pages/components/Counter.ts",
                "export class Counter {}\n",
            ),
            ("src/lib/logger.ts", "export const logger = 1;\n"),
            (index.to_str().unwrap(), ""),
        ]);
        let complete = |source: &str, cursor: usize| {
            complete_import_specifiers(&analysis, Language::TypeScript, index, source, cursor)
        };

        let source = "export { x } from './wid";
        assert!(in_import_specifier(source, source.len()));
        assert_eq!(
            complete(source, source.len())
                .unwrap()
                .into_iter()
                .map(|item| item.insert_text)
                .collect::<Vec<_>>(),
            vec!["./widget"]
        );

        let source = "import './";
        assert_eq!(
            complete(source, source.len())
                .unwrap()
                .into_iter()
                .map(|item| item.insert_text)
                .collect::<Vec<_>>(),
            vec!["./components/", "./widget"]
        );

        let source = "import x from '../";
        assert!(in_import_specifier(source, source.len()));
        assert_eq!(
            complete(source, source.len())
                .unwrap()
                .into_iter()
                .map(|item| item.insert_text)
                .collect::<Vec<_>>(),
            vec!["../lib/", "../pages/"]
        );

        let source = "const label = './";
        assert!(!in_import_specifier(source, source.len()));
        assert!(complete(source, source.len()).is_none());
        assert!(!in_import_specifier("// import './", "// import './".len()));
        assert!(!in_import_specifier(
            "const x = \"import './",
            "const x = \"import './".len()
        ));

        let source = "import x from './widget';\nconst y = 1;";
        assert!(!in_import_specifier(source, source.len()));
        let inside = source.find("./widget").unwrap() + 3;
        let items = complete(source, inside).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|item| item.insert_text.as_str())
                .collect::<Vec<_>>(),
            vec!["./widget"]
        );
        assert_eq!(items[0].replacement_start, "import x from '".len());
        assert_eq!(items[0].replacement_end, "import x from './widget".len());
    }

    #[test]
    fn references_preserve_named_import_aliases_during_workspace_rename() {
        let counter_path = Path::new("src/components/Counter.ts");
        let index_path = Path::new("src/pages/Index.ts");
        let unrelated_path = Path::new("src/pages/Unrelated.ts");
        let counter = "export class Counter {\n  value = 0;\n}\n";
        let index = "\
import { Counter as CounterService } from '../components/Counter';

const service = new CounterService();
// CounterService in a comment is not a reference.
const label = 'CounterService';
";
        let unrelated = "const Counter = 1;\n";
        let analysis = analysis_with_files(&[
            (counter_path.to_str().unwrap(), counter),
            (unrelated_path.to_str().unwrap(), unrelated),
            (index_path.to_str().unwrap(), index),
        ]);
        let files = vec![
            (
                counter_path.to_path_buf(),
                Language::TypeScript,
                counter.to_owned(),
            ),
            (
                index_path.to_path_buf(),
                Language::TypeScript,
                index.to_owned(),
            ),
            (
                unrelated_path.to_path_buf(),
                Language::TypeScript,
                unrelated.to_owned(),
            ),
        ];
        let cursor = index.find("CounterService();").unwrap() + 3;
        let references = references_for_path(
            &analysis,
            Language::TypeScript,
            index_path,
            index,
            cursor,
            &files,
        );

        assert!(references.iter().any(|reference| {
            reference.path == counter_path && reference.is_definition && reference.replace_on_rename
        }));
        assert!(references.iter().any(|reference| {
            reference.path == index_path
                && reference.name == "Counter"
                && reference.replace_on_rename
        }));
        assert_eq!(
            references
                .iter()
                .filter(|reference| {
                    reference.path == index_path && reference.name == "CounterService"
                })
                .count(),
            2
        );
        assert!(
            references
                .iter()
                .all(|reference| reference.path != unrelated_path)
        );
        let renamed_counter =
            apply_reference_renames(counter, counter_path, &references, "CounterState").unwrap();
        let renamed_index =
            apply_reference_renames(index, index_path, &references, "CounterState").unwrap();
        assert_eq!(
            renamed_counter,
            "export class CounterState {\n  value = 0;\n}\n"
        );
        assert!(
            renamed_index.contains(
                "import { CounterState as CounterService } from '../components/Counter';"
            )
        );
        assert_eq!(renamed_index.matches("CounterService").count(), 4);

        let alias = local_import_alias_at(Language::TypeScript, index, cursor)
            .expect("an aliased import binding should be recognized");
        assert_eq!(alias.0, "CounterService");
        let alias_refs =
            identifier_references_for_path(Language::TypeScript, index_path, index, &alias.0);
        let renamed_alias =
            apply_reference_renames(index, index_path, &alias_refs, "Service").unwrap();
        assert!(
            renamed_alias.contains("import { Counter as Service } from '../components/Counter';")
        );
        assert!(renamed_alias.contains("const service = new Service();"));
        assert!(
            local_import_alias_at(
                Language::TypeScript,
                index,
                index.find("Counter as").unwrap()
            )
            .is_none()
        );
    }

    #[test]
    fn references_follow_namespace_member_access_and_default_aliases() {
        let counter_path = Path::new("src/counter.ts");
        let namespace_path = Path::new("src/view.ts");
        let logger_path = Path::new("src/logger.ts");
        let alias_path = Path::new("src/index.ts");
        let counter = "export class Counter {}\n";
        let namespace = "import * as UI from './counter';\nconst first = new UI.Counter();\nconst second = UI . Counter;\n";
        let logger = "export default class Logger {}\n";
        let alias = "import L from './logger';\nconst value = new L();\n";
        let analysis = analysis_with_files(&[
            (counter_path.to_str().unwrap(), counter),
            (namespace_path.to_str().unwrap(), namespace),
            (logger_path.to_str().unwrap(), logger),
            (alias_path.to_str().unwrap(), alias),
        ]);
        let files = vec![
            (
                counter_path.to_path_buf(),
                Language::TypeScript,
                counter.to_owned(),
            ),
            (
                namespace_path.to_path_buf(),
                Language::TypeScript,
                namespace.to_owned(),
            ),
            (
                logger_path.to_path_buf(),
                Language::TypeScript,
                logger.to_owned(),
            ),
            (
                alias_path.to_path_buf(),
                Language::TypeScript,
                alias.to_owned(),
            ),
        ];

        let counter_refs = references_for_path(
            &analysis,
            Language::TypeScript,
            namespace_path,
            namespace,
            namespace.find("Counter();").unwrap(),
            &files,
        );
        let renamed =
            apply_reference_renames(namespace, namespace_path, &counter_refs, "List").unwrap();
        assert_eq!(
            renamed,
            "import * as UI from './counter';\nconst first = new UI.List();\nconst second = UI . List;\n"
        );

        let logger_refs = references_for_path(
            &analysis,
            Language::TypeScript,
            alias_path,
            alias,
            alias.find("L();").unwrap(),
            &files,
        );
        assert!(
            logger_refs
                .iter()
                .any(|reference| reference.path == logger_path && reference.replace_on_rename)
        );
        assert!(
            logger_refs
                .iter()
                .all(|reference| reference.path != alias_path || !reference.replace_on_rename)
        );
        let renamed_logger =
            apply_reference_renames(logger, logger_path, &logger_refs, "Client").unwrap();
        assert_eq!(renamed_logger, "export default class Client {}\n");
        assert_eq!(
            apply_reference_renames(alias, alias_path, &logger_refs, "Client").unwrap(),
            alias
        );

        let plain = "import { Counter } from './counter';\nconst item = new Counter();\n";
        assert!(
            local_import_alias_at(Language::TypeScript, plain, plain.rfind("Counter").unwrap())
                .is_none()
        );
        assert_eq!(
            local_import_alias_at(
                Language::TypeScript,
                alias,
                alias.find("new L").unwrap() + 4
            )
            .map(|(name, _, _)| name),
            Some("L".to_owned())
        );
    }

    #[test]
    fn references_for_non_script_languages_stay_in_the_current_file() {
        let main_path = Path::new("src/main.rs");
        let other_path = Path::new("src/other.rs");
        let main_source = "\
struct Thing;
fn build() {
    let _ = Thing;
    // Thing is not a reference.
    let _text = \"Thing\";
}
";
        let other_source = "pub struct Thing;\n";
        let analysis = WorkspaceAnalysis {
            files: Vec::new(),
            diagnostics: Vec::new(),
            symbols: vec![
                SourceSymbol {
                    name: "Thing".to_owned(),
                    kind: SymbolKind::Struct,
                    depth: 0,
                    path: main_path.to_path_buf(),
                    line: 1,
                    column: 8,
                    byte_start: 7,
                    byte_end: 12,
                    exported: false,
                    is_default: false,
                },
                SourceSymbol {
                    name: "Thing".to_owned(),
                    kind: SymbolKind::Struct,
                    depth: 0,
                    path: other_path.to_path_buf(),
                    line: 1,
                    column: 12,
                    byte_start: 11,
                    byte_end: 16,
                    exported: true,
                    is_default: false,
                },
            ],
        };
        let files = vec![
            (
                main_path.to_path_buf(),
                Language::Rust,
                main_source.to_owned(),
            ),
            (
                other_path.to_path_buf(),
                Language::Rust,
                other_source.to_owned(),
            ),
        ];
        let references = references_for_path(
            &analysis,
            Language::Rust,
            main_path,
            main_source,
            main_source.find("Thing;").unwrap(),
            &files,
        );

        assert_eq!(references.len(), 2);
        assert!(
            references
                .iter()
                .all(|reference| reference.path == main_path)
        );
    }

    #[test]
    fn extracts_symbols_for_generic_languages() {
        let typescript = analyze_source(
            Path::new("src/app.ts"),
            Language::TypeScript,
            "export interface User { id: string }\nexport async function loadUser() {}\nconst cache = new Map();\n",
        );
        assert!(typescript.symbols.iter().any(|symbol| {
            symbol.name == "User" && symbol.kind == SymbolKind::Interface && symbol.exported
        }));
        assert!(typescript.symbols.iter().any(|symbol| {
            symbol.name == "loadUser" && symbol.kind == SymbolKind::Function && symbol.exported
        }));
        assert!(
            typescript
                .symbols
                .iter()
                .any(|symbol| { symbol.name == "cache" && symbol.kind == SymbolKind::Constant })
        );

        let rust = analyze_source(
            Path::new("src/lib.rs"),
            Language::Rust,
            "pub struct Client;\npub fn connect() {}\nimpl Client {\n    fn read(&self) {}\n}\n",
        );
        assert!(rust.symbols.iter().any(|symbol| {
            symbol.name == "Client" && symbol.kind == SymbolKind::Struct && symbol.exported
        }));
        assert!(
            rust.symbols
                .iter()
                .any(|symbol| { symbol.name == "connect" && symbol.kind == SymbolKind::Function })
        );
        assert!(
            rust.symbols
                .iter()
                .any(|symbol| { symbol.name == "read" && symbol.kind == SymbolKind::Function })
        );
    }

    #[test]
    fn extracts_nested_outlines_for_markdown_json5_and_toml() {
        let markdown = analyze_source(
            Path::new("README.md"),
            Language::Markdown,
            "# Title #\n## Quick start\n```ts\n# Not a heading\n```\n### C#\n",
        );
        let headings = markdown
            .symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.depth, symbol.line))
            .collect::<Vec<_>>();
        assert_eq!(
            headings,
            vec![("Title", 0, 1), ("Quick start", 1, 2), ("C#", 2, 6)]
        );
        assert!(
            markdown
                .symbols
                .iter()
                .all(|symbol| symbol.kind == SymbolKind::Heading)
        );

        let json5 = analyze_source(
            Path::new("config.json5"),
            Language::Json5,
            "{\n  // comment\n  name: \"demo\",\n  nested: {\n    'child-key': [{ deep: true }],\n  },\n}\n",
        );
        let properties = json5
            .symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.depth, symbol.line))
            .collect::<Vec<_>>();
        assert_eq!(
            properties,
            vec![
                ("name", 0, 3),
                ("nested", 0, 4),
                ("child-key", 1, 5),
                ("deep", 2, 5),
            ]
        );
        assert!(
            json5
                .symbols
                .iter()
                .all(|symbol| symbol.kind == SymbolKind::Property)
        );

        let toml = analyze_source(
            Path::new("Cargo.toml"),
            Language::Toml,
            "title = \"Demo\"\n[package]\nname = \"demo\"\ndescription = \"\"\"\n[not.a.section]\nkey = \"ignored\"\n\"\"\"\n[target.'cfg(unix)'.dependencies]\nlibc = \"0.2\"\n",
        );
        let outline = toml
            .symbols
            .iter()
            .map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.depth))
            .collect::<Vec<_>>();
        assert_eq!(
            outline,
            vec![
                ("title", SymbolKind::Property, 0),
                ("package", SymbolKind::Section, 0),
                ("name", SymbolKind::Property, 1),
                ("description", SymbolKind::Property, 1),
                ("target.'cfg(unix)'.dependencies", SymbolKind::Section, 0),
                ("libc", SymbolKind::Property, 1),
            ]
        );
    }

    #[test]
    fn extracts_typescript_class_methods_without_nested_calls() {
        let source = r#"class Index {
    count: number = 0

    load(): void {
        const label = "ignored() {";
        // ignoredToo() {
    }

    render() {
        container() {
            label(label)
        }
    }
}
"#;
        let analysis = analyze_source(Path::new("src/Index.ts"), Language::TypeScript, source);
        let names = analysis
            .symbols
            .iter()
            .map(|symbol| symbol.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, vec!["Index", "load", "render"]);
        assert_eq!(analysis.symbols[0].kind, SymbolKind::Class);
        assert_eq!(analysis.symbols[0].line, 1);
        assert_eq!(analysis.symbols[2].kind, SymbolKind::Function);
        assert_eq!(analysis.symbols[2].line, 9);
    }

    #[test]
    fn skips_comments_and_strings_while_checking_delimiters() {
        let clean = analyze_source(
            Path::new("app.ts"),
            Language::TypeScript,
            "const text = \"{{['\"; // ]\n/* ( */\nfunction run() { return [1, 2]; }\n",
        );
        assert!(clean.diagnostics.is_empty(), "{:#?}", clean.diagnostics);

        let broken = analyze_source(
            Path::new("app.ts"),
            Language::TypeScript,
            "function run() {\n  return [1, 2);\n}\n",
        );
        assert!(
            broken
                .diagnostics
                .iter()
                .any(|diagnostic| { diagnostic.code == "syntax.delimiter.mismatch" })
        );
    }

    #[test]
    fn rust_delimiters_skip_lifetimes_char_literals_raw_strings_and_nested_comments() {
        let source = r####"
fn borrow<'a>(value: &'a str) -> &'a str { value }
const CHARS: [char; 7] = ['_', '-', '}', '\'', '"', '\\', '\u{1b}'];
const BYTES: [u8; 4] = [b'_', b'}', b'\'', b'#'];
const RAW: &str = r#" { "quoted" } "#;
const HASHED: &str = br##" } "# { "##;
const RAW_NONE: &str = r"}}}";
fn nested() {
    /* outer /* inner { */ still } comment */
    let multiline = "\
{ braces in a continued string
}";
}
"####;
        let clean = analyze_source(Path::new("src/lib.rs"), Language::Rust, source);
        assert!(clean.diagnostics.is_empty(), "{:#?}", clean.diagnostics);

        let broken = analyze_source(
            Path::new("src/lib.rs"),
            Language::Rust,
            "fn run() {\n    let value = [1, 2);\n}\n",
        );
        assert!(
            broken
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "syntax.delimiter.mismatch")
        );

        let unclosed_raw = analyze_source(
            Path::new("src/lib.rs"),
            Language::Rust,
            "const VALUE: &str = r#\"{ never closed\";\n",
        );
        assert!(
            unclosed_raw
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "syntax.string.unclosed")
        );

        let unclosed_comment = analyze_source(
            Path::new("src/lib.rs"),
            Language::Rust,
            "fn run() { /* outer /* inner */ }\n",
        );
        assert!(
            unclosed_comment
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "syntax.comment.unclosed")
        );
    }

    #[test]
    fn cpp_delimiters_skip_raw_strings_and_digit_separators() {
        let clean = analyze_source(
            Path::new("main.cpp"),
            Language::Cpp,
            "int value = 1'000'000;\nconst char *raw = R\"tag( { raw } )tag\";\nint run() { return 0; }\n",
        );
        assert!(clean.diagnostics.is_empty(), "{:#?}", clean.diagnostics);
    }

    #[test]
    fn completes_keywords_symbols_and_identifiers() {
        let source = "export function renderPanel() { const rendered = renderPanel; ret }";
        let cursor = source.rfind("ret").unwrap() + 3;
        let items = complete(Language::TypeScript, source, cursor);
        assert!(
            items
                .iter()
                .any(|item| { item.label == "return" && item.kind == CompletionKind::Keyword })
        );
        let cursor = source.rfind("renderPanel").unwrap() + "render".len();
        let items = complete(Language::TypeScript, source, cursor);
        assert!(
            items
                .iter()
                .any(|item| { item.label == "renderPanel" && item.kind == CompletionKind::Symbol })
        );
    }

    #[test]
    fn completion_prefix_tracks_identifiers() {
        assert_eq!(completion_prefix("Col", 3), "Col");
        assert_eq!(completion_prefix("Text.", 5), "");
        assert_eq!(completion_prefix("foo bar", 7), "bar");
    }
}
