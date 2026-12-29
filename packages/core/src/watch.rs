use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use crate::{EntryKind, Workspace, WorkspaceEntry};

const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);
const STOP_SLICE: Duration = Duration::from_millis(25);

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    length: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct WorkspaceSignature {
    entries: Vec<WorkspaceEntry>,
    stamps: Vec<Option<FileStamp>>,
}

impl WorkspaceSignature {
    fn capture(root: &Path) -> Option<Self> {
        let workspace = Workspace::open(root).ok()?;
        let entries = workspace.snapshot().entries.clone();
        let stamps = entries
            .iter()
            .map(|entry| match entry.kind {
                EntryKind::Directory => None,
                EntryKind::File => fs::metadata(workspace.root().join(&entry.relative_path))
                    .ok()
                    .map(|metadata| FileStamp {
                        length: metadata.len(),
                        modified: metadata.modified().ok(),
                    }),
            })
            .collect();
        Some(Self { entries, stamps })
    }
}

/// Polling workspace watcher with no platform-specific event-loop dependency.
///
/// The signature includes the same visible entries shown by the project tree
/// and metadata for every visible file. Callers receive a coalesced wake-up
/// when files are created, removed, renamed, or modified by another process.
pub struct WorkspaceWatcher {
    stop: Arc<AtomicBool>,
    events: Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl WorkspaceWatcher {
    pub fn spawn(root: PathBuf, notify: Arc<dyn Fn() + Send + Sync>) -> Self {
        Self::spawn_with_interval(root, DEFAULT_POLL_INTERVAL, notify)
    }

    fn spawn_with_interval(
        root: PathBuf,
        interval: Duration,
        notify: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);
        let (sender, events) = mpsc::channel();
        let initial = WorkspaceSignature::capture(&root);
        let worker = thread::Builder::new()
            .name("deveco-workspace-watcher".to_owned())
            .spawn(move || {
                let mut previous = initial;
                while !worker_stop.load(Ordering::SeqCst) {
                    wait_interruptibly(interval, &worker_stop);
                    if worker_stop.load(Ordering::SeqCst) {
                        break;
                    }
                    let current = WorkspaceSignature::capture(&root);
                    if current != previous {
                        previous = current;
                        let _ = sender.send(());
                        notify();
                    }
                }
            })
            .ok();
        Self {
            stop,
            events,
            worker,
        }
    }

    pub fn try_event(&self) -> Option<()> {
        self.events.try_recv().ok()
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn wait_interruptibly(interval: Duration, stop: &AtomicBool) {
    let mut remaining = interval;
    while !remaining.is_zero() && !stop.load(Ordering::SeqCst) {
        let slice = remaining.min(STOP_SLICE);
        thread::sleep(slice);
        remaining = remaining.saturating_sub(slice);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signature_detects_content_size_and_tree_changes() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deveco-watch-signature-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        let page = root.join("page.ts");
        fs::write(&page, "const value = 1;\n").unwrap();

        let first = WorkspaceSignature::capture(&root).unwrap();
        assert_eq!(
            WorkspaceSignature::capture(&root).unwrap(),
            first,
            "unchanged workspace must produce a stable signature"
        );

        fs::write(&page, "const value = 100;\n").unwrap();
        let changed = WorkspaceSignature::capture(&root).unwrap();
        assert_ne!(changed, first);
        assert_eq!(changed.stamps[0].as_ref().unwrap().length, 19);

        fs::write(root.join("added.ts"), "export const added = true;\n").unwrap();
        let added = WorkspaceSignature::capture(&root).unwrap();
        assert_eq!(added.entries.len(), 2);
        assert_ne!(added, changed);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn watcher_coalesces_external_writes_into_a_wakeup() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "deveco-watch-wakeup-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("page.ts"), "const first = true;\n").unwrap();
        let wakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&wakes);
        let mut watcher = WorkspaceWatcher::spawn_with_interval(
            root.clone(),
            Duration::from_millis(30),
            Arc::new(move || {
                count.fetch_add(1, Ordering::SeqCst);
            }),
        );
        fs::write(root.join("page.ts"), "const second = true;\n").unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while watcher.try_event().is_none() && std::time::Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert!(wakes.load(Ordering::SeqCst) >= 1);
        watcher.stop();
        fs::remove_dir_all(root).unwrap();
    }
}
