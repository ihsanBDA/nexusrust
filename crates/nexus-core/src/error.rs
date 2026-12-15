//! Error types of `nexus-core`.
//!
//! Errors carry the failing value and never a bare `String` with no context.
//! No function in this crate panics on user input; callers get `Err`.

use crate::ids::TabId;

/// Failure to parse an identifier written by a user or read from storage.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind} identifier: {input:?}")]
pub struct IdParseError {
    /// The identifier family, for example `"tab"`.
    pub kind: &'static str,
    /// The rejected input, echoed so the caller can show it.
    pub input: String,
}

impl IdParseError {
    pub(crate) fn new(kind: &'static str, input: &str) -> Self {
        Self {
            kind,
            input: input.to_owned(),
        }
    }
}

/// Identifier allocation failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    /// The `u64` space is used up.
    #[error("identifier space exhausted")]
    Exhausted,
}

/// Configuration read, parse or validation failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigError {
    /// The file could not be read.
    #[error("cannot read config: {0}")]
    Read(String),
    /// The file could not be written.
    #[error("cannot write config: {0}")]
    Write(String),
    /// The file is not valid TOML or does not match the schema.
    #[error("cannot parse config: {0}")]
    Parse(String),
    /// A value parsed but is outside its allowed range.
    #[error("invalid config: {0}")]
    Invalid(String),
}

/// Profile creation or lookup failure.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    /// The profile name is empty or too long.
    #[error("invalid profile name: {0}")]
    InvalidName(String),
    /// No profile has this id.
    #[error("profile not found: {0}")]
    NotFound(String),
}

/// Tab state machine failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum TabError {
    /// No tab has this id.
    #[error("tab not found: {0}")]
    Unknown(TabId),
    /// The configured tab cap is reached; opening would exceed the RAM budget.
    #[error("tab limit reached: {0}")]
    Limit(usize),
    /// A tab manager cannot be built with zero capacity.
    #[error("tab capacity must be at least 1")]
    ZeroCapacity,
}
