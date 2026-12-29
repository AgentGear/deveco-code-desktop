use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::line_column;

pub(super) const MAX_AI_LINE_COMMENTS: usize = 8;
pub(super) const MAX_AI_LINE_COMMENT_BYTES: usize = 12 * 1024;
pub(super) const MAX_AI_LINE_COMMENT_CHARS: usize = 4_000;
const MAX_AI_LINE_COMMENTS_TOTAL_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct AiLineComment {
    pub id: u64,
    pub relative_path: PathBuf,
    pub start_line: u32,
    pub end_line: u32,
    pub preview: String,
    pub comment: String,
}

impl AiLineComment {
    pub fn line_label(&self) -> String {
        if self.start_line == self.end_line {
            format!("L{}", self.start_line)
        } else {
            format!("L{}–L{}", self.start_line, self.end_line)
        }
    }

    pub fn path_and_lines(&self) -> String {
        format!("{}:{}", self.relative_path.display(), self.line_label())
    }

    fn normalized(mut self) -> Option<Self> {
        self.relative_path = normalize_relative_path(&self.relative_path)?;
        if self.start_line == 0 || self.end_line < self.start_line {
            return None;
        }
        self.preview = normalize_preview(&self.preview, MAX_AI_LINE_COMMENT_BYTES);
        if self.preview.trim().is_empty() {
            return None;
        }
        self.comment = normalize_comment(&self.comment);
        if self.comment.is_empty() {
            return None;
        }
        Some(self)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct AiLineComments {
    items: Vec<AiLineComment>,
}

impl AiLineComments {
    pub fn from_comments(comments: Vec<AiLineComment>) -> Self {
        Self {
            items: normalize_comments(comments),
        }
    }

    pub fn items(&self) -> &[AiLineComment] {
        &self.items
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn get(&self, id: u64) -> Option<&AiLineComment> {
        self.items.iter().find(|comment| comment.id == id)
    }

    pub fn replace(&mut self, comments: Vec<AiLineComment>) {
        self.items = normalize_comments(comments);
    }

    pub fn clear(&mut self) {
        self.items.clear();
    }

    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        relative_path: PathBuf,
        start_line: u32,
        end_line: u32,
        preview: String,
        comment: String,
    ) -> Result<u64, String> {
        if self.items.len() >= MAX_AI_LINE_COMMENTS {
            return Err(format!(
                "最多添加 {MAX_AI_LINE_COMMENTS} 条代码批注，请先移除一条"
            ));
        }
        let comment = normalize_comment(&comment);
        if comment.is_empty() {
            return Err("请填写代码批注".to_owned());
        }
        let id = self
            .items
            .iter()
            .map(|comment| comment.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let comment = AiLineComment {
            id,
            relative_path,
            start_line,
            end_line,
            preview,
            comment,
        }
        .normalized()
        .ok_or_else(|| "代码批注引用的文件或行范围无效".to_owned())?;
        self.items.push(comment);
        Ok(id)
    }

    pub fn update_comment(&mut self, id: u64, comment: &str) -> Result<(), String> {
        let comment = normalize_comment(comment);
        if comment.is_empty() {
            return Err("请填写代码批注".to_owned());
        }
        let Some(existing) = self.items.iter_mut().find(|entry| entry.id == id) else {
            return Err("这条代码批注已不存在".to_owned());
        };
        existing.comment = comment;
        Ok(())
    }

    pub fn take(&mut self, id: u64) -> Option<(usize, AiLineComment)> {
        let index = self.items.iter().position(|comment| comment.id == id)?;
        Some((index, self.items.remove(index)))
    }

    pub fn restore(&mut self, index: usize, mut comment: AiLineComment) -> Result<(), String> {
        if self.items.len() >= MAX_AI_LINE_COMMENTS {
            return Err(format!(
                "最多保留 {MAX_AI_LINE_COMMENTS} 条代码批注，无法撤销；请先移除一条"
            ));
        }
        if self.items.iter().any(|existing| existing.id == comment.id) {
            comment.id = self
                .items
                .iter()
                .map(|existing| existing.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1);
        }
        let index = index.min(self.items.len());
        self.items.insert(index, comment);
        Ok(())
    }
}

pub(super) fn selected_line_range(text: &str, anchor: usize, focus: usize) -> Option<(u32, u32)> {
    if text.is_empty() {
        return None;
    }
    let anchor = floor_char_boundary(text, anchor.min(text.len()));
    let focus = floor_char_boundary(text, focus.min(text.len()));
    let (start, end) = (anchor.min(focus), anchor.max(focus));
    let (start_line, _) = line_column(text, start);
    let (end_line, _) = if end > start {
        let last = previous_char_boundary(text, end.saturating_sub(1));
        line_column(text, last)
    } else {
        (start_line, 1)
    };
    Some((
        u32::try_from(start_line).ok()?,
        u32::try_from(end_line.max(start_line)).ok()?,
    ))
}

pub(super) fn excerpt_for_lines(text: &str, start_line: u32, end_line: u32) -> Option<String> {
    if start_line == 0 || end_line < start_line {
        return None;
    }
    let start = usize::try_from(start_line).ok()?;
    let end = usize::try_from(end_line).ok()?;
    let mut lines = text.split('\n').enumerate().filter_map(|(index, line)| {
        let line_number = index + 1;
        (line_number >= start && line_number <= end).then(|| line.trim_end_matches('\r'))
    });
    let first = lines.next()?;
    let mut excerpt = first.to_owned();
    let mut seen = 1usize;
    for line in lines {
        excerpt.push('\n');
        excerpt.push_str(line);
        seen += 1;
    }
    (seen == end - start + 1).then_some(excerpt)
}

pub(super) fn line_comment_preview(
    text: &str,
    start_line: u32,
    end_line: u32,
) -> Result<String, String> {
    let excerpt = excerpt_for_lines(text, start_line, end_line)
        .ok_or_else(|| "所选行不在当前文件范围内".to_owned())?;
    if excerpt.trim().is_empty() {
        return Err("所选行没有可批注的代码".to_owned());
    }
    if excerpt.len() > MAX_AI_LINE_COMMENT_BYTES {
        return Err(format!(
            "所选代码超过 {} KB，请缩小到需要讨论的行",
            MAX_AI_LINE_COMMENT_BYTES / 1024
        ));
    }
    Ok(excerpt)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ResolvedAiLineComment {
    pub comment: AiLineComment,
    pub current_excerpt: String,
    pub changed: bool,
}

pub(super) fn render_line_comments_block(
    entries: &[ResolvedAiLineComment],
) -> Result<String, String> {
    if entries.is_empty() {
        return Ok(String::new());
    }
    let mut block = String::from(
        "<line_comments hint=\"用户对具体代码行的批注。请结合当前代码理解意图，并优先处理这些批注。\">\n",
    );
    let mut total_bytes = 0usize;
    for entry in entries {
        let excerpt_bytes = entry.current_excerpt.len();
        if excerpt_bytes > MAX_AI_LINE_COMMENT_BYTES {
            return Err(format!(
                "代码批注 {} 引用的内容超过 {} KB，请编辑或移除",
                entry.comment.path_and_lines(),
                MAX_AI_LINE_COMMENT_BYTES / 1024
            ));
        }
        total_bytes = total_bytes
            .saturating_add(excerpt_bytes)
            .saturating_add(entry.comment.comment.len());
        if total_bytes > MAX_AI_LINE_COMMENTS_TOTAL_BYTES {
            return Err(format!(
                "代码批注合计超过 {} KB，请移除部分批注",
                MAX_AI_LINE_COMMENTS_TOTAL_BYTES / 1024
            ));
        }
        block.push_str(&format!(
            "<line_comment id=\"{}\" path=\"{}\" lines=\"{}-{}\" changed=\"{}\">\n<code>\n",
            entry.comment.id,
            escape_xml(&entry.comment.relative_path.to_string_lossy()),
            entry.comment.start_line,
            entry.comment.end_line,
            if entry.changed { "true" } else { "false" },
        ));
        block.push_str(&escape_xml(&entry.current_excerpt));
        block.push_str("\n</code>\n<note>\n");
        block.push_str(&escape_xml(&entry.comment.comment));
        block.push_str("\n</note>\n</line_comment>\n");
    }
    block.push_str("</line_comments>");
    Ok(block)
}

fn normalize_comments(comments: impl IntoIterator<Item = AiLineComment>) -> Vec<AiLineComment> {
    let comments = comments.into_iter().collect::<Vec<_>>();
    let mut normalized = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut next_id = comments
        .iter()
        .max_by_key(|comment| comment.id)
        .map_or(1, |comment| comment.id.saturating_add(1))
        .max(1);
    for comment in comments {
        let Some(mut comment) = comment.normalized() else {
            continue;
        };
        if comment.id == 0 || !seen_ids.insert(comment.id) {
            comment.id = next_id;
            next_id = next_id.saturating_add(1);
            seen_ids.insert(comment.id);
        }
        normalized.push(comment);
        if normalized.len() == MAX_AI_LINE_COMMENTS {
            break;
        }
    }
    normalized
}

fn normalize_relative_path(path: &Path) -> Option<PathBuf> {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return None;
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!normalized.as_os_str().is_empty()).then_some(normalized)
}

fn normalize_comment(comment: &str) -> String {
    comment
        .trim()
        .chars()
        .take(MAX_AI_LINE_COMMENT_CHARS)
        .collect::<String>()
}

fn normalize_preview(preview: &str, limit: usize) -> String {
    let preview = preview.replace("\r\n", "\n").replace('\r', "\n");
    let preview = preview.trim_end_matches('\n');
    if preview.len() <= limit {
        return preview.to_owned();
    }
    let mut end = limit;
    while end > 0 && !preview.is_char_boundary(end) {
        end -= 1;
    }
    preview[..end].to_owned()
}

fn floor_char_boundary(text: &str, byte: usize) -> usize {
    let mut byte = byte.min(text.len());
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

fn previous_char_boundary(text: &str, byte: usize) -> usize {
    let mut byte = floor_char_boundary(text, byte);
    if byte > 0 {
        byte -= 1;
        while byte > 0 && !text.is_char_boundary(byte) {
            byte -= 1;
        }
    }
    byte
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_range_uses_whole_lines_and_drops_trailing_line_start() {
        let text = "first\nsecond\nthird\nfourth";
        assert_eq!(selected_line_range(text, 0, 0), Some((1, 1)));
        assert_eq!(selected_line_range(text, 6, 13), Some((2, 2)));
        let third_start = text.find("third").unwrap();
        let fourth_start = text.find("fourth").unwrap();
        assert_eq!(
            selected_line_range(text, third_start, fourth_start),
            Some((3, 3))
        );
        assert_eq!(
            selected_line_range(text, third_start, text.len()),
            Some((3, 4))
        );
    }

    #[test]
    fn comments_normalize_bounds_and_keep_unique_ids() {
        let comments = AiLineComments::from_comments(vec![
            AiLineComment {
                id: 4,
                relative_path: PathBuf::from("./src/./main.rs"),
                start_line: 2,
                end_line: 3,
                preview: "let value = 1;\nuse(value);".to_owned(),
                comment: "  请检查边界  ".to_owned(),
            },
            AiLineComment {
                id: 4,
                relative_path: PathBuf::from("../outside.rs"),
                start_line: 1,
                end_line: 1,
                preview: "secret".to_owned(),
                comment: "不应保留".to_owned(),
            },
            AiLineComment {
                id: 4,
                relative_path: PathBuf::from("src/lib.rs"),
                start_line: 5,
                end_line: 4,
                preview: "invalid".to_owned(),
                comment: "无效范围".to_owned(),
            },
        ]);
        assert_eq!(comments.len(), 1);
        let comment = &comments.items()[0];
        assert_eq!(comment.id, 4);
        assert_eq!(comment.relative_path, PathBuf::from("src/main.rs"));
        assert_eq!(comment.comment, "请检查边界");
        assert_eq!(
            comment.path_and_lines(),
            format!("{}:L2–L3", Path::new("src").join("main.rs").display())
        );
    }

    #[test]
    fn render_marks_changed_code_and_escapes_markup() {
        let comment = AiLineComment {
            id: 9,
            relative_path: PathBuf::from("src/view.rs"),
            start_line: 10,
            end_line: 12,
            preview: "old".to_owned(),
            comment: "保持 <标签> 与 R&D 不变".to_owned(),
        };
        let block = render_line_comments_block(&[ResolvedAiLineComment {
            comment,
            current_excerpt: "let view = <View />;".to_owned(),
            changed: true,
        }])
        .unwrap();
        assert!(block.contains("lines=\"10-12\" changed=\"true\""));
        assert!(block.contains("let view = &lt;View /&gt;;"));
        assert!(block.contains("保持 &lt;标签&gt; 与 R&amp;D 不变"));
    }

    #[test]
    fn add_enforces_comment_count_and_empty_notes() {
        let mut comments = AiLineComments::default();
        assert!(
            comments
                .add(
                    PathBuf::from("src/main.rs"),
                    1,
                    1,
                    "fn main() {}".to_owned(),
                    " ".to_owned(),
                )
                .is_err()
        );
        for index in 0..MAX_AI_LINE_COMMENTS {
            comments
                .add(
                    PathBuf::from("src/main.rs"),
                    index as u32 + 1,
                    index as u32 + 1,
                    "let value = 1;".to_owned(),
                    format!("批注 {index}"),
                )
                .unwrap();
        }
        assert!(
            comments
                .add(
                    PathBuf::from("src/main.rs"),
                    20,
                    20,
                    "let value = 2;".to_owned(),
                    "多余批注".to_owned(),
                )
                .is_err()
        );
    }

    #[test]
    fn removed_comment_restores_in_place_and_repairs_a_reused_id() {
        let mut comments = AiLineComments::default();
        for index in 0..3 {
            comments
                .add(
                    PathBuf::from("src/main.rs"),
                    index + 1,
                    index + 1,
                    format!("line {index}"),
                    format!("note {index}"),
                )
                .unwrap();
        }
        let (index, removed) = comments.take(3).unwrap();
        assert_eq!(index, 2);
        assert_eq!(comments.len(), 2);
        let replacement = comments
            .add(
                PathBuf::from("src/other.rs"),
                1,
                1,
                "other".to_owned(),
                "replacement".to_owned(),
            )
            .unwrap();
        assert_eq!(replacement, removed.id);
        comments.restore(index, removed).unwrap();
        assert_eq!(comments.len(), 4);
        let restored = &comments.items()[index];
        assert_ne!(restored.id, replacement);
        assert_eq!(restored.comment, "note 2");
    }

    #[test]
    fn comment_restore_rejects_capacity_overflow() {
        let mut comments = AiLineComments::default();
        for index in 0..MAX_AI_LINE_COMMENTS {
            comments
                .add(
                    PathBuf::from("src/main.rs"),
                    index as u32 + 1,
                    index as u32 + 1,
                    "line".to_owned(),
                    format!("note {index}"),
                )
                .unwrap();
        }
        let (index, removed) = comments.take(1).unwrap();
        comments
            .add(
                PathBuf::from("src/main.rs"),
                20,
                20,
                "new".to_owned(),
                "new note".to_owned(),
            )
            .unwrap();
        assert!(comments.restore(index, removed).is_err());
        assert_eq!(comments.len(), MAX_AI_LINE_COMMENTS);
    }
}
