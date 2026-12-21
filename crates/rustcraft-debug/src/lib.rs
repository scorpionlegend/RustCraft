//! Debug Adapter Protocol client for RustCraft.
//!
//! The IDE never talks to LLDB directly: it speaks DAP (JSON messages with
//! `Content-Length` framing) to an adapter such as `lldb-dap`, which drives
//! the debugger. This crate provides the transport, request correlation and
//! event stream; the UI layer decides what to render.

pub mod client;
pub mod protocol;
pub mod transport;

pub use client::{DebugClient, DebugError};
pub use protocol::{Event, Response};
pub use transport::{MessageReader, MessageWriter};
