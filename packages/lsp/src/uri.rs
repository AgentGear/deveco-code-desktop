use std::path::{Path, PathBuf};

/// Converts a local path to a `file://` URI accepted by language servers.
pub fn path_to_uri(path: &Path) -> String {
    let absolute = std::fs::canonicalize(path).unwrap_or_else(|_| {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        }
    });
    let absolute = strip_verbatim_prefix(absolute);
    let slash_path = absolute.to_string_lossy().replace('\\', "/");
    let mut encoded = String::with_capacity(slash_path.len() + 8);
    for byte in slash_path.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~' | b'/' | b':') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&format!("{byte:02X}"));
        }
    }
    if encoded.starts_with('/') {
        format!("file://{encoded}")
    } else {
        format!("file:///{encoded}")
    }
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(text) = path.to_str() {
            if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
                return PathBuf::from(format!(r"\\{rest}"));
            }
            if let Some(rest) = text.strip_prefix(r"\\?\") {
                return PathBuf::from(rest);
            }
        }
    }
    path
}

/// Converts a local `file://` URI into a filesystem path.
pub fn uri_to_path(uri: &str) -> Option<PathBuf> {
    let remainder = uri.strip_prefix("file://")?;
    let path_part = if remainder.starts_with('/') {
        remainder
    } else if let Some(local) = remainder.strip_prefix("localhost/") {
        return decode_path(&format!("/{local}"));
    } else {
        return decode_path(&format!("//{remainder}"));
    };
    let path_part = path_part.split(['?', '#']).next().unwrap_or(path_part);
    decode_path(path_part)
}

fn decode_path(encoded: &str) -> Option<PathBuf> {
    let bytes = encoded.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0usize;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = *bytes.get(index + 1)?;
            let low = *bytes.get(index + 2)?;
            decoded.push((hex_value(high)? << 4) | hex_value(low)?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    #[cfg(windows)]
    {
        let text = String::from_utf8(decoded).ok()?;
        let text = text
            .strip_prefix('/')
            .filter(|value| value.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(&text);
        Some(PathBuf::from(text.replace('/', "\\")))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStringExt;

        Some(PathBuf::from(std::ffi::OsString::from_vec(decoded)))
    }
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_paths_with_spaces_and_unicode() {
        let path = std::env::temp_dir()
            .join("DevEco Code Desktop 语言服务")
            .join("main 文件.ts");
        let uri = path_to_uri(&path);
        assert!(uri.starts_with("file:///"));
        assert!(uri.contains("%20"));
        assert!(uri.contains("%E8"));
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path.as_path()));
    }

    #[test]
    fn rejects_non_file_and_malformed_uris() {
        assert_eq!(uri_to_path("https://example.com/main.ts"), None);
        assert_eq!(uri_to_path("file:///tmp/bad%2"), None);
        assert_eq!(uri_to_path("file:///tmp/bad%GG"), None);
    }
}
