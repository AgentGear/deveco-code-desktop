use std::path::Path;
use std::sync::OnceLock;
use std::time::SystemTime;

const BUILD_INFO_FILE: &str = "build-info.txt";

pub fn build_stamp() -> Option<String> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE.get_or_init(resolve_build_stamp).clone()
}

fn resolve_build_stamp() -> Option<String> {
    let executable = std::env::current_exe().ok()?;
    bundled_build_stamp(&executable).or_else(|| executable_modified_stamp(&executable))
}

fn bundled_build_stamp(executable: &Path) -> Option<String> {
    let resources = crate::bundle::resource_directory_for(executable)?;
    let raw = std::fs::read_to_string(resources.join(BUILD_INFO_FILE)).ok()?;
    parse_build_stamp(&raw)
}

fn parse_build_stamp(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn executable_modified_stamp(executable: &Path) -> Option<String> {
    let modified = std::fs::metadata(executable).ok()?.modified().ok()?;
    format_local_stamp(modified)
}

#[cfg(unix)]
fn format_local_stamp(time: SystemTime) -> Option<String> {
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let seconds = libc::time_t::try_from(seconds).ok()?;
    let mut local: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&seconds, &mut local) }.is_null() {
        return None;
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        local.tm_year + 1900,
        local.tm_mon + 1,
        local.tm_mday,
        local.tm_hour,
        local.tm_min
    ))
}

#[cfg(not(unix))]
fn format_local_stamp(time: SystemTime) -> Option<String> {
    // Windows has no libc::localtime_r here; a UTC stamp with the same
    // minute-precision shape still distinguishes builds without new deps.
    let seconds = time.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs();
    let days = (seconds / 86_400) as i64;
    let remainder = seconds % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    };
    let year = if month <= 2 { year + 1 } else { year };
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        year,
        month,
        day,
        remainder / 3_600,
        (remainder % 3_600) / 60
    ))
}

pub fn version_title() -> String {
    format!("DevEco Code Desktop {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_build_stamp_trims_surrounding_whitespace_and_rejects_blank() {
        assert_eq!(
            parse_build_stamp("\n2026-12-25 00:59\n").as_deref(),
            Some("2026-12-25 00:59")
        );
        assert_eq!(parse_build_stamp("   \n"), None);
        assert_eq!(parse_build_stamp(""), None);
    }

    #[test]
    fn format_local_stamp_renders_minute_precision() {
        let stamp = format_local_stamp(SystemTime::UNIX_EPOCH).expect("unix timestamp formats");
        assert_eq!(stamp.len(), 16);
        assert_eq!(&stamp[4..5], "-");
        assert_eq!(&stamp[10..11], " ");
        assert_eq!(&stamp[13..14], ":");
    }

    #[test]
    fn bundled_build_stamp_reads_portable_resources_directory() {
        let root =
            std::env::temp_dir().join(format!("deveco-build-info-test-{}", std::process::id()));
        let executable = root.join("deveco-code-desktop.exe");
        let resources = root.join("resources");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::write(resources.join(BUILD_INFO_FILE), "2026-12-26 10:00\n").unwrap();
        assert_eq!(
            bundled_build_stamp(&executable).as_deref(),
            Some("2026-12-26 10:00")
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn version_title_keeps_the_desktop_product_name() {
        assert!(version_title().starts_with("DevEco Code Desktop "));
        assert!(!version_title().contains("Rune"));
    }
}
