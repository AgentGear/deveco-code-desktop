use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct AiPromptImage {
    pub path: PathBuf,
    pub filename: String,
    pub mime: String,
}

impl Default for AiPromptImage {
    fn default() -> Self {
        Self {
            path: PathBuf::new(),
            filename: String::new(),
            mime: String::new(),
        }
    }
}

impl AiPromptImage {
    pub(super) fn normalized(mut self) -> Option<Self> {
        if self.path.as_os_str().is_empty() {
            return None;
        }
        self.filename = self.filename.trim().to_owned();
        if self.filename.is_empty() {
            self.filename = self.path.file_name().map_or_else(
                || "图片".to_owned(),
                |name| name.to_string_lossy().into_owned(),
            );
        }
        self.mime = self.mime.trim().to_owned();
        if self.mime.is_empty() {
            self.mime = "application/octet-stream".to_owned();
        }
        Some(self)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct AiImageViewer {
    pub message_index: usize,
    pub image_index: usize,
}

impl AiImageViewer {
    pub(super) fn new(message_index: usize, image_index: usize, count: usize) -> Option<Self> {
        (count > 0 && image_index < count).then_some(Self {
            message_index,
            image_index,
        })
    }

    pub(super) fn next(&mut self, count: usize) -> bool {
        if self.image_index + 1 >= count {
            return false;
        }
        self.image_index += 1;
        true
    }

    pub(super) fn previous(&mut self) -> bool {
        if self.image_index == 0 {
            return false;
        }
        self.image_index -= 1;
        true
    }

    pub(super) fn normalized(mut self, count: usize) -> Option<Self> {
        (count > 0).then(|| {
            self.image_index = self.image_index.min(count - 1);
            self
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_metadata_normalizes_without_losing_the_local_file() {
        let image = AiPromptImage {
            path: PathBuf::from("/tmp/screenshot.png"),
            filename: "  ".to_owned(),
            mime: " image/png ".to_owned(),
        }
        .normalized()
        .unwrap();
        assert_eq!(image.path, PathBuf::from("/tmp/screenshot.png"));
        assert_eq!(image.filename, "screenshot.png");
        assert_eq!(image.mime, "image/png");
        assert!(
            AiPromptImage {
                path: PathBuf::new(),
                ..AiPromptImage::default()
            }
            .normalized()
            .is_none()
        );
    }

    #[test]
    fn viewer_steps_stop_at_gallery_edges_and_clamp_restored_indices() {
        let mut viewer = AiImageViewer::new(2, 1, 3).unwrap();
        assert!(viewer.next(3));
        assert_eq!(viewer.image_index, 2);
        assert!(!viewer.next(3));
        assert!(viewer.previous());
        assert!(viewer.previous());
        assert!(!viewer.previous());
        assert_eq!(viewer.image_index, 0);
        assert_eq!(AiImageViewer::new(0, 3, 3), None);
        assert_eq!(
            AiImageViewer {
                message_index: 4,
                image_index: 99,
            }
            .normalized(3)
            .unwrap()
            .image_index,
            2
        );
    }
}
