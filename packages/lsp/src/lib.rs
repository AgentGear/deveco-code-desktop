//! Language Server Protocol support for the native DevEco Code Desktop workbench.
//!
//! The crate stays independent of the UI. It discovers JSON-configured or
//! locally installed language servers, speaks JSON-RPC over stdio, and exposes
//! document diagnostics, completion and definition results as a small event
//! stream.

pub mod config;
pub mod protocol;
pub mod session;
pub mod uri;

pub use config::{LspServerConfig, LspServerSpec, discover_server_config, parse_server_config};
pub use protocol::{
    MAX_LSP_HEADER_BYTES, MAX_LSP_MESSAGE_BYTES, encode_message, read_message, write_message,
};
pub use session::{
    LspCodeAction, LspCommand, LspCompletionItem, LspDiagnostic, LspDiagnosticSeverity, LspEvent,
    LspFileEdit, LspFormattingOptions, LspHover, LspLocation, LspPosition, LspRange, LspRuntime,
    LspSignature, LspSignatureHelp, LspSignatureParameter, LspSignatureTrigger, LspTextEdit,
    LspWorkspaceEdit,
};
pub use uri::{path_to_uri, uri_to_path};
