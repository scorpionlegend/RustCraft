//! Core domain types shared by every RustCraft component.
//!
//! This crate deliberately contains no UI code and no process execution. It
//! defines the vocabulary that the IDE, the built-in agent, the MCP server and
//! the CLI all speak: capabilities and permissions, agent activity events,
//! tool interfaces and user configuration.

pub mod config;
pub mod edits;
pub mod error;
pub mod events;
pub mod permissions;
pub mod recents;
pub mod secrets;
pub mod theme;
pub mod tools;

pub use error::CoreError;
pub use permissions::{Capability, PermissionLevel, PermissionManager, PermissionRules};
pub use recents::{MAX_RECENT_PROJECTS, RecentProject, RecentProjects};
