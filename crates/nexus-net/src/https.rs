//! HTTPS-only policy: upgrade plain HTTP, refuse unsafe schemes.

use nexus_core::BlockReason;
use url::Url;

/// What to do with a URL under HTTPS-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HttpsDecision {
    /// Navigate as is: already HTTPS, or an internal scheme.
    Allow,
    /// Navigate to the returned HTTPS/WSS URL instead.
    Upgrade(Url),
    /// Refuse the navigation.
    Block(BlockReason),
}

/// HTTPS-only policy, applied to top-level navigation and subresources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpsOnly;

impl HttpsOnly {
    /// Decides what happens to `url`.
    #[must_use]
    pub fn decide(&self, url: &Url) -> HttpsDecision {
        match url.scheme() {
            "https" | "wss" => HttpsDecision::Allow,
            "about" | "file" | "data" | "blob" | "chrome" | "view-source" => HttpsDecision::Allow,
            "http" | "ws" => match upgrade(url) {
                Some(upgraded) => HttpsDecision::Upgrade(upgraded),
                None => HttpsDecision::Block(BlockReason::UnsafeScheme),
            },
            _ => HttpsDecision::Block(BlockReason::UnsafeScheme),
        }
    }
}

fn upgrade(url: &Url) -> Option<Url> {
    let mut upgraded = url.clone();
    let scheme = match url.scheme() {
        "http" => "https",
        "ws" => "wss",
        _ => return None,
    };
    upgraded.set_scheme(scheme).ok()?;
    if url.port() == Some(80) {
        upgraded.set_port(None).ok()?;
    }
    Some(upgraded)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    #[test]
    fn https_is_allowed_untouched() {
        let target = url("https://example.com/a?b=c");
        assert_eq!(HttpsOnly.decide(&target), HttpsDecision::Allow);
    }

    #[test]
    fn http_is_upgraded_and_default_port_dropped() {
        assert_eq!(
            HttpsOnly.decide(&url("http://example.com/a")),
            HttpsDecision::Upgrade(url("https://example.com/a"))
        );
        assert_eq!(
            HttpsOnly.decide(&url("http://example.com:80/a")),
            HttpsDecision::Upgrade(url("https://example.com/a"))
        );
    }

    #[test]
    fn non_default_port_is_preserved() {
        assert_eq!(
            HttpsOnly.decide(&url("http://example.com:8080/a")),
            HttpsDecision::Upgrade(url("https://example.com:8080/a"))
        );
    }

    #[test]
    fn websocket_is_upgraded() {
        assert_eq!(
            HttpsOnly.decide(&url("ws://example.com/socket")),
            HttpsDecision::Upgrade(url("wss://example.com/socket"))
        );
    }

    #[test]
    fn javascript_scheme_is_blocked() {
        assert_eq!(
            HttpsOnly.decide(&url("javascript:alert(1)")),
            HttpsDecision::Block(BlockReason::UnsafeScheme)
        );
    }

    #[test]
    fn internal_schemes_are_allowed() {
        for raw in ["about:blank", "file:///tmp/a.html", "data:text/plain,hi"] {
            assert_eq!(HttpsOnly.decide(&url(raw)), HttpsDecision::Allow, "{raw}");
        }
    }
}
