use std::fmt;
use std::io;
use std::time::Duration;

#[derive(Debug)]
pub enum AgentError {
    Io(io::Error),
    Timeout(Duration),
    Protocol(String),
    HttpStatus { status: u16, body: String },
    Unavailable(String),
    ServiceExited(String),
}

impl fmt::Display for AgentError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "I/O error: {error}"),
            Self::Timeout(timeout) => write!(
                formatter,
                "请求超时（{:.0} 秒内未收到 DevEco Code 服务响应）",
                timeout.as_secs_f64().max(1.0)
            ),
            Self::Protocol(message) => write!(formatter, "protocol error: {message}"),
            Self::HttpStatus { status, body } if !body.is_empty() => {
                write!(formatter, "HTTP {status}: {body}")
            }
            Self::HttpStatus { status, .. } => write!(formatter, "HTTP {status}"),
            Self::Unavailable(message) => write!(formatter, "{message}"),
            Self::ServiceExited(message) => write!(formatter, "DevEco service: {message}"),
        }
    }
}

impl std::error::Error for AgentError {}

impl From<io::Error> for AgentError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for AgentError {
    fn from(error: serde_json::Error) -> Self {
        Self::Protocol(error.to_string())
    }
}
