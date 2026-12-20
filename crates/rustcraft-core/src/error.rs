//! Error type shared by core services.

use crate::permissions::Capability;

/// Errors produced by core RustCraft services.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("path is outside the project root: {0}")]
    OutsideProject(std::path::PathBuf),

    #[error("permission denied for {capability}")]
    PermissionDenied { capability: Capability },

    #[error("approval required for {capability}")]
    ApprovalRequired { capability: Capability },

    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error(transparent)]
    Io(#[from] std::io::Error),

    #[error(transparent)]
    Json(#[from] serde_json::Error),

    #[error(transparent)]
    TomlDeserialize(#[from] toml::de::Error),

    #[error(transparent)]
    TomlSerialize(#[from] toml::ser::Error),
}
