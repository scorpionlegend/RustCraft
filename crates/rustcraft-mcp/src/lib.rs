//! Model Context Protocol (MCP) server for RustCraft.
//!
//! External agents talk JSON-RPC 2.0 to this server over stdio and see the
//! same tool registry the built-in agent uses: file read/search/edit, Cargo,
//! diagnostics and documentation. File edits stay behind the permission
//! policy and the [`rustcraft_core::edits::ProposalBroker`].

pub mod http;
pub mod protocol;
pub mod server;

pub use http::serve_http;
pub use protocol::PROTOCOL_VERSION;
pub use server::McpServer;
