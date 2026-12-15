//! Shared vocabulary for why a request or resource was blocked.

use serde::{Deserialize, Serialize};

/// Why the browser refused a request or a resource.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BlockReason {
    /// Matched an ad filter list.
    Ad,
    /// Matched a tracker filter list.
    Tracker,
    /// Plain HTTP on an HTTPS-only profile.
    HttpsUpgrade,
    /// A scheme the browser refuses to navigate to, such as `javascript:`.
    UnsafeScheme,
    /// Dropped by the resource limiter (RAM, CPU or bandwidth).
    ResourceLimit,
    /// Dropped by lite mode (text-only or media-blocking).
    LiteMode,
    /// Refused by a plugin or an extension.
    Extension(String),
}

/// Coarse request category, enough to filter and to count without parsing the
/// response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ResourceKind {
    /// The page itself.
    Document,
    /// JavaScript.
    Script,
    /// CSS.
    Stylesheet,
    /// Images.
    Image,
    /// Web fonts.
    Font,
    /// Audio or video.
    Media,
    /// Fetch/XHR/WebSocket traffic.
    Xhr,
    /// Anything else.
    Other,
}
