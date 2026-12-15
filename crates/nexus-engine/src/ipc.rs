//! Message bridge between the browser chrome and page scripts.

use nexus_core::TabId;
use serde::{Deserialize, Serialize};

use crate::error::EngineError;

/// A message from a page script to the browser.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcMessage {
    /// Tab that sent it.
    pub tab: TabId,
    /// Channel name, for example `"reader"` or `"media"`.
    pub channel: String,
    /// Opaque payload, JSON by convention.
    pub payload: Vec<u8>,
}

/// A reply to an [`IpcMessage`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcReply {
    /// Reply payload, JSON by convention.
    pub payload: Vec<u8>,
}

/// Routes page messages to browser services.
///
/// A message nobody claims is an error: dropping it silently would hide a
/// broken injection from the user.
pub trait IpcBridge: Send + Sync {
    /// Handles one message.
    fn dispatch(&self, message: IpcMessage) -> Result<Option<IpcReply>, EngineError>;
}
