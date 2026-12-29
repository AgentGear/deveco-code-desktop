use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde_json::Value;

use crate::{AgentError, base64_encode};

const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Clone, Debug)]
pub(crate) struct LoopbackHttp {
    port: u16,
    authorization: String,
}

impl LoopbackHttp {
    pub(crate) fn new(port: u16, username: &str, password: &str) -> Self {
        Self {
            port,
            authorization: format!("Basic {}", base64_encode(format!("{username}:{password}"))),
        }
    }

    pub(crate) fn json(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        let encoded = body.map(serde_json::to_vec).transpose()?;
        let mut response = match self.open(
            method,
            path,
            encoded.as_deref(),
            "application/json",
            "application/json",
            "close",
            Some(timeout),
        ) {
            Ok(response) => response,
            Err(AgentError::Io(error)) if is_timeout(&error) => {
                return Err(AgentError::Timeout(timeout));
            }
            Err(error) => return Err(error),
        };
        let status = response.status;
        let mut bytes = Vec::new();
        if let Err(error) = response
            .body
            .by_ref()
            .take(MAX_RESPONSE_BYTES)
            .read_to_end(&mut bytes)
        {
            return Err(if is_timeout(&error) {
                AgentError::Timeout(timeout)
            } else {
                AgentError::Io(error)
            });
        }
        if !(200..300).contains(&status) {
            return Err(AgentError::HttpStatus {
                status,
                body: String::from_utf8_lossy(&bytes).into_owned(),
            });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub(crate) fn open_sse(&self, path: &str) -> Result<HttpBody<TcpStream>, AgentError> {
        let response = self.open(
            "GET",
            path,
            None,
            "text/event-stream",
            "identity",
            "keep-alive",
            None,
        )?;
        if response.status != 200 {
            return Err(AgentError::HttpStatus {
                status: response.status,
                body: String::new(),
            });
        }
        Ok(response.body)
    }

    #[allow(clippy::too_many_arguments)]
    fn open(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
        accept: &str,
        accept_encoding: &str,
        connection: &str,
        timeout: Option<Duration>,
    ) -> Result<HttpResponse, AgentError> {
        let address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port);
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(2))?;
        stream.set_nodelay(true)?;
        stream.set_read_timeout(timeout)?;
        stream.set_write_timeout(Some(Duration::from_secs(2)))?;

        let mut request = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: {}\r\nAccept: {accept}\r\nAccept-Encoding: {accept_encoding}\r\nConnection: {connection}\r\n",
            self.port, self.authorization
        );
        if let Some(body) = body {
            request.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                body.len()
            ));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes())?;
        if let Some(body) = body {
            stream.write_all(body)?;
        }
        stream.flush()?;

        let mut reader = BufReader::new(stream);
        let status_line = read_http_line(&mut reader)?;
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|value| value.parse::<u16>().ok())
            .ok_or_else(|| {
                AgentError::Protocol(format!("invalid HTTP status line: {status_line}"))
            })?;

        let mut headers = HashMap::new();
        loop {
            let line = read_http_line(&mut reader)?;
            if line.is_empty() {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
            }
        }

        let mode = if headers
            .get("transfer-encoding")
            .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"))
        {
            BodyMode::Chunked
        } else if let Some(length) = headers
            .get("content-length")
            .and_then(|value| value.parse::<usize>().ok())
        {
            BodyMode::Length(length)
        } else {
            BodyMode::Close
        };

        Ok(HttpResponse {
            status,
            body: HttpBody::new(reader, mode),
        })
    }
}

struct HttpResponse {
    status: u16,
    body: HttpBody<TcpStream>,
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn read_http_line(reader: &mut impl BufRead) -> Result<String, AgentError> {
    let mut bytes = Vec::new();
    if reader.read_until(b'\n', &mut bytes)? == 0 {
        return Err(AgentError::Protocol(
            "connection closed before response headers completed".to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&bytes)
        .trim_end_matches(['\r', '\n'])
        .to_owned())
}

pub(crate) struct HttpBody<R: Read> {
    reader: BufReader<R>,
    mode: BodyMode,
    chunk_left: usize,
    chunk_crlf: bool,
    done: bool,
}

enum BodyMode {
    Length(usize),
    Chunked,
    Close,
}

impl<R: Read> HttpBody<R> {
    fn new(reader: BufReader<R>, mode: BodyMode) -> Self {
        Self {
            reader,
            mode,
            chunk_left: 0,
            chunk_crlf: false,
            done: false,
        }
    }
}

impl HttpBody<TcpStream> {
    pub(crate) fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.reader.get_ref().set_read_timeout(timeout)
    }
}

impl<R: Read> Read for HttpBody<R> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() || self.done {
            return Ok(0);
        }
        match &mut self.mode {
            BodyMode::Length(remaining) => {
                if *remaining == 0 {
                    self.done = true;
                    return Ok(0);
                }
                let limit = output.len().min(*remaining);
                let count = self.reader.read(&mut output[..limit])?;
                if count == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "HTTP body ended before Content-Length",
                    ));
                }
                *remaining -= count;
                if *remaining == 0 {
                    self.done = true;
                }
                Ok(count)
            }
            BodyMode::Close => {
                let count = self.reader.read(output)?;
                if count == 0 {
                    self.done = true;
                }
                Ok(count)
            }
            BodyMode::Chunked => self.read_chunked(output),
        }
    }
}

impl<R: Read> HttpBody<R> {
    fn read_chunked(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.chunk_left == 0 {
            if self.chunk_crlf {
                let mut line = Vec::new();
                self.reader.read_until(b'\n', &mut line)?;
                if !line.iter().all(|byte| matches!(byte, b'\r' | b'\n')) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "missing CRLF after HTTP chunk",
                    ));
                }
                self.chunk_crlf = false;
            }

            let mut line = Vec::new();
            if self.reader.read_until(b'\n', &mut line)? == 0 {
                self.done = true;
                return Ok(0);
            }
            let size_text = String::from_utf8_lossy(&line);
            let size_text = size_text.trim().split(';').next().unwrap_or_default();
            let size = usize::from_str_radix(size_text, 16).map_err(|_| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("invalid HTTP chunk size: {size_text}"),
                )
            })?;
            if size == 0 {
                loop {
                    let mut trailer = Vec::new();
                    if self.reader.read_until(b'\n', &mut trailer)? == 0
                        || trailer.iter().all(|byte| matches!(byte, b'\r' | b'\n'))
                    {
                        break;
                    }
                }
                self.done = true;
                return Ok(0);
            }
            self.chunk_left = size;
        }

        let limit = output.len().min(self.chunk_left);
        let count = self.reader.read(&mut output[..limit])?;
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "HTTP chunk ended before its declared size",
            ));
        }
        self.chunk_left -= count;
        if self.chunk_left == 0 {
            self.chunk_crlf = true;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn decodes_chunked_json_with_basic_auth() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let request = String::from_utf8_lossy(&request);
            assert!(request.starts_with("GET /api/health HTTP/1.1\r\n"));
            assert!(request.contains("Authorization: Basic dXNlcjpwYXNz\r\n"));
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"he\r\nC\r\nalthy\":true}\r\n0\r\n\r\n",
                )
                .unwrap();
        });

        let client = LoopbackHttp::new(port, "user", "pass");
        let value = client
            .json("GET", "/api/health", None, Duration::from_secs(2))
            .unwrap();
        assert_eq!(value["healthy"], true);
        server.join().unwrap();
    }

    #[test]
    fn reports_http_error_status_and_body() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0_u8; 1];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 12\r\nConnection: close\r\n\r\nunauthorized",
                )
                .unwrap();
        });

        let client = LoopbackHttp::new(port, "user", "wrong");
        let error = client
            .json("GET", "/api/health", None, Duration::from_secs(2))
            .unwrap_err();
        assert!(matches!(error, AgentError::HttpStatus { status: 401, .. }));
        server.join().unwrap();
    }

    #[test]
    fn reports_read_timeout_as_a_readable_timeout_error() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut byte = [0_u8; 1];
            while stream.read(&mut byte).unwrap_or(0) == 1 {}
            thread::sleep(Duration::from_millis(300));
        });

        let client = LoopbackHttp::new(port, "user", "pass");
        let error = client
            .json("GET", "/api/health", None, Duration::from_millis(60))
            .unwrap_err();
        assert!(
            matches!(error, AgentError::Timeout(_)),
            "unexpected: {error}"
        );
        assert!(error.to_string().contains("请求超时"));
        server.join().unwrap();
    }
}
