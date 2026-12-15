//! Engine failures.
//!
//! A backend that cannot honour an operation reports it: there is no silent
//! fallback to a no-op, because a no-op would look like success to the UI.

use nexus_core::TabId;

/// Failure from a rendering backend or an engine service.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EngineError {
    /// No view exists for this tab.
    #[error("web view not found: {0}")]
    ViewNotFound(TabId),
    /// The backend cannot do this on this platform; the UI must hide the
    /// affordance instead of pretending it worked.
    #[error("backend does not support {feature}")]
    Unsupported {
        /// The unsupported operation, for example `"suspend"`.
        feature: &'static str,
    },
    /// The platform engine returned an error.
    #[error("backend error: {0}")]
    Backend(String),
    /// A caller-supplied value is outside its accepted range.
    #[error("invalid {field}: {value}")]
    Invalid {
        /// Field that was rejected.
        field: &'static str,
        /// Rejected value, rendered as text.
        value: String,
    },
    /// The URL cannot be navigated to.
    #[error("cannot navigate: {0}")]
    Navigation(String),
    /// Script or stylesheet injection failed.
    #[error("injection failed: {0}")]
    Injection(String),
    /// Reader extraction failed: the page has no article body.
    #[error("reader extraction failed: {0}")]
    Extraction(String),
    /// An IPC message was malformed or no handler claimed it.
    #[error("ipc error: {0}")]
    Ipc(String),
    /// Screenshot capture failed.
    #[error("screenshot failed: {0}")]
    Screenshot(String),
}
