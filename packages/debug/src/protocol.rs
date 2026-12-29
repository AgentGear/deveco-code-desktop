use std::io::{BufRead, Write};

use serde_json::Value;

pub const MAX_DAP_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_DAP_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// Encodes one Debug Adapter Protocol frame.
pub fn encode_message(message: &Value) -> Result<Vec<u8>, String> {
    let body =
        serde_json::to_vec(message).map_err(|error| format!("无法编码 DAP 消息：{error}"))?;
    if body.len() > MAX_DAP_MESSAGE_BYTES {
        return Err(format!(
            "DAP 消息超过 {} MiB 上限",
            MAX_DAP_MESSAGE_BYTES / 1024 / 1024
        ));
    }
    let header = format!("Content-Length: {}\r\n\r\n", body.len());
    let mut frame = Vec::with_capacity(header.len() + body.len());
    frame.extend_from_slice(header.as_bytes());
    frame.extend_from_slice(&body);
    Ok(frame)
}

pub fn write_message<W: Write>(writer: &mut W, message: &Value) -> Result<(), String> {
    let frame = encode_message(message)?;
    writer
        .write_all(&frame)
        .and_then(|()| writer.flush())
        .map_err(|error| format!("无法写入 DAP 消息：{error}"))
}

/// Reads one framed DAP message. Returns `None` on a clean end of stream.
pub fn read_message<R: BufRead>(reader: &mut R) -> Result<Option<Value>, String> {
    let mut content_length = None;
    let mut header_bytes = 0usize;
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| format!("无法读取 DAP 响应头：{error}"))?;
        if read == 0 {
            if content_length.is_none() {
                return Ok(None);
            }
            return Err("DAP 响应在消息体之前意外结束".to_owned());
        }
        header_bytes = header_bytes.saturating_add(read);
        if header_bytes > MAX_DAP_HEADER_BYTES {
            return Err(format!(
                "DAP 响应头超过 {} KiB 上限",
                MAX_DAP_HEADER_BYTES / 1024
            ));
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        let Some((name, value)) = trimmed.split_once(':') else {
            return Err(format!("无效的 DAP 响应头：{trimmed}"));
        };
        if name.trim().eq_ignore_ascii_case("Content-Length") {
            let parsed = value
                .trim()
                .parse::<usize>()
                .map_err(|_| format!("无效的 Content-Length：{}", value.trim()))?;
            if parsed > MAX_DAP_MESSAGE_BYTES {
                return Err(format!(
                    "DAP 消息超过 {} MiB 上限",
                    MAX_DAP_MESSAGE_BYTES / 1024 / 1024
                ));
            }
            content_length = Some(parsed);
        }
    }
    let length = content_length.ok_or_else(|| "DAP 响应缺少 Content-Length".to_owned())?;
    let mut body = vec![0u8; length];
    reader
        .read_exact(&mut body)
        .map_err(|error| format!("无法读取 DAP 消息体：{error}"))?;
    let value = serde_json::from_slice::<Value>(&body)
        .map_err(|error| format!("无法解析 DAP JSON：{error}"))?;
    if !value.is_object() {
        return Err("DAP 消息必须是 JSON 对象".to_owned());
    }
    Ok(Some(value))
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor};

    use serde_json::json;

    use super::*;

    #[test]
    fn frames_messages_with_content_length() {
        let message = json!({"seq": 1, "type": "request", "command": "initialize"});
        let bytes = encode_message(&message).expect("encode");
        let text = std::str::from_utf8(&bytes).expect("utf8");
        let (headers, body) = text.split_once("\r\n\r\n").expect("header separator");
        assert_eq!(headers, format!("Content-Length: {}", body.len()));
        assert_eq!(serde_json::from_str::<Value>(body).expect("json"), message);
    }

    #[test]
    fn reads_multiple_frames_and_ignores_other_headers() {
        let one = encode_message(&json!({"seq": 1})).expect("one");
        let two = encode_message(&json!({"seq": 2})).expect("two");
        let mut bytes = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n".to_vec();
        bytes.extend_from_slice(&one);
        bytes.extend_from_slice(&two);
        let mut reader = BufReader::new(Cursor::new(bytes));
        assert_eq!(
            read_message(&mut reader).expect("first"),
            Some(json!({"seq": 1}))
        );
        assert_eq!(
            read_message(&mut reader).expect("second"),
            Some(json!({"seq": 2}))
        );
        assert_eq!(read_message(&mut reader).expect("eof"), None);
    }

    #[test]
    fn rejects_truncated_and_oversized_messages() {
        let mut truncated = Cursor::new(b"Content-Length: 10\r\n\r\n{}".to_vec());
        assert!(read_message(&mut truncated).is_err());

        let oversized = format!("Content-Length: {}\r\n\r\n", MAX_DAP_MESSAGE_BYTES + 1);
        let mut oversized = Cursor::new(oversized.into_bytes());
        let error = read_message(&mut oversized).expect_err("oversized");
        assert!(error.contains("上限"));
    }

    #[test]
    fn accepts_header_names_case_insensitively() {
        let body = br#"{"ok":true}"#;
        let frame = format!("content-length: {}\r\n\r\n", body.len())
            .into_bytes()
            .into_iter()
            .chain(body.iter().copied())
            .collect::<Vec<_>>();
        let mut reader = Cursor::new(frame);
        assert_eq!(
            read_message(&mut reader).expect("message"),
            Some(json!({"ok": true}))
        );
    }
}
