use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static COUNTER: AtomicU64 = AtomicU64::new(1);

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or_default()
}

/// Ascending identifier: fixed-width hex keeps time ordering stable under string
/// comparison (the desktop client compares message ids for revert boundaries).
pub fn next_id(prefix: &str) -> String {
    let millis = now_ms() & 0xffff_ffff_ffff;
    let sequence = COUNTER.fetch_add(1, Ordering::Relaxed) & 0x00ff_ffff;
    format!("{prefix}_{millis:012x}{sequence:06x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_ordered_by_time() {
        let first = next_id("msg");
        let second = next_id("msg");
        assert!(first.starts_with("msg_"));
        assert_eq!(first.len(), 4 + 18);
        assert_ne!(first, second);
        assert!(second > first);
    }
}
