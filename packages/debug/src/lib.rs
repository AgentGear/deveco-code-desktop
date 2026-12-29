//! Debug Adapter Protocol support for the native DevEco Code Desktop workbench.
//!
//! The crate intentionally stays independent of the UI and the platform SDK. It
//! discovers VS Code-style launch configurations, expands workspace variables,
//! manages an adapter process and turns DAP traffic into a small event stream,
//! including request-correlated evaluation results for console and watch views.

pub mod config;
pub mod protocol;
pub mod session;

pub use config::{
    AdapterSpec, DebugConfiguration, DebugLaunch, DiscoveredConfigurations,
    discover_configurations, parse_configurations,
};
pub use protocol::{MAX_DAP_HEADER_BYTES, MAX_DAP_MESSAGE_BYTES, encode_message, read_message};
pub use session::{
    Breakpoint, DebugCommand, DebugEvent, DebugRuntime, DebugState, Scope, SourceBreakpoint,
    StackFrame, Variable,
};
