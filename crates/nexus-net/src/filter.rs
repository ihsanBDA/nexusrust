//! Native filter engine contract, backed by `adblock-rust` in Phase 2.

use nexus_core::BlockReason;
use url::Url;

use crate::error::NetError;
use crate::request::RequestMeta;

/// Result of matching one request against the filter lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterVerdict {
    /// No rule matched.
    Allow,
    /// A rule blocked it.
    Block(BlockReason),
    /// A rule rewrote it (`||example.com^$redirect=noop.js`).
    Redirect(Url),
}

/// Counters for the privacy panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FilterStats {
    /// Requests blocked since start.
    pub blocked: u64,
    /// Rules currently loaded.
    pub rules: u64,
    /// Filter lists loaded.
    pub lists: u32,
}

/// Matches requests against ad, tracker and malware lists.
///
/// Implementations must be fast enough to run on the request path: a linear
/// scan of EasyList per request is not acceptable.
pub trait FilterEngine: Send + Sync {
    /// Loads or replaces a named list, returning the number of rules added.
    fn load_list(&mut self, name: &str, text: &str) -> Result<usize, NetError>;
    /// Removes a list. Unknown names are not an error: startup may run twice.
    fn remove_list(&mut self, name: &str);
    /// Matches a request.
    fn check(&self, request: &RequestMeta) -> FilterVerdict;
    /// Counters for the UI.
    fn stats(&self) -> FilterStats;
}
