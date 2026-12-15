//! Request metadata and the interception verdict.

use nexus_core::{BlockReason, ContainerId, ResourceKind, TabId};
use url::Url;

/// Everything the interceptor may look at before a request is sent.
///
/// Deliberately no headers and no body: a decision is made from the URL, the
/// initiator and the container, so filtering cannot leak page secrets into
/// logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestMeta {
    /// Requested URL.
    pub url: Url,
    /// HTTP method.
    pub method: String,
    /// Resource category.
    pub kind: ResourceKind,
    /// The page that initiated the request, `None` for top-level navigation.
    pub initiator: Option<Url>,
    /// Tab that made the request.
    pub tab: Option<TabId>,
    /// Container of that tab.
    pub container: Option<ContainerId>,
    /// Private browsing: nothing may be written to disk.
    pub private: bool,
}

impl RequestMeta {
    /// A top-level document request.
    #[must_use]
    pub fn document(url: Url) -> Self {
        Self {
            url,
            method: "GET".to_owned(),
            kind: ResourceKind::Document,
            initiator: None,
            tab: None,
            container: None,
            private: false,
        }
    }

    /// Host of the requesting page, lowercased.
    #[must_use]
    pub fn initiator_host(&self) -> Option<String> {
        self.initiator
            .as_ref()
            .and_then(Url::host_str)
            .map(str::to_ascii_lowercase)
    }

    /// Host of the requested URL, lowercased.
    #[must_use]
    pub fn request_host(&self) -> Option<String> {
        self.url.host_str().map(str::to_ascii_lowercase)
    }

    /// Whether the request goes to a different host than the page.
    #[must_use]
    pub fn is_third_party(&self) -> bool {
        match (self.initiator_host(), self.request_host()) {
            (Some(page), Some(target)) => page != target,
            _ => false,
        }
    }
}

/// What the browser does with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Send it.
    Allow,
    /// Refuse it before any byte leaves the machine.
    Block(BlockReason),
    /// Send it to another URL, for example an HTTPS upgrade.
    Redirect(Url),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    #[test]
    fn same_host_is_first_party() {
        let mut request = RequestMeta::document(url("https://cdn.example.com/a.js"));
        request.initiator = Some(url("https://cdn.example.com/page"));
        assert!(!request.is_third_party());
    }

    #[test]
    fn different_host_is_third_party() {
        let mut request = RequestMeta::document(url("https://tracker.example.net/p.gif"));
        request.initiator = Some(url("https://shop.example.com/"));
        assert!(request.is_third_party());
    }

    #[test]
    fn no_initiator_is_never_third_party() {
        assert!(!RequestMeta::document(url("https://example.com/")).is_third_party());
    }
}
