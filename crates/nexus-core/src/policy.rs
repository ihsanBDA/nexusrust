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

/// Whether a host is on the local machine or a private network.
///
/// Loopback, RFC 1918, link-local, CGNAT (Tailscale uses 100.64.0.0/10), IPv6
/// ULA and link-local, `localhost`, `*.localhost`, `*.local` and `*.home.arpa`.
/// Used by two policies: plain HTTP is not upgraded on such hosts (they usually
/// have no TLS), and the omnibox defaults to `http://` for them.
#[must_use]
pub fn is_local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".home.arpa")
    {
        return true;
    }
    let bare = lower.trim_matches(|c| c == '[' || c == ']');
    if let Ok(v4) = bare.parse::<std::net::Ipv4Addr>() {
        let octets = v4.octets();
        return v4.is_loopback()
            || v4.is_private()
            || v4.is_link_local()
            || v4.is_unspecified()
            || (octets[0] == 100 && (64..=127).contains(&octets[1]));
    }
    if let Ok(v6) = bare.parse::<std::net::Ipv6Addr>() {
        return v6.is_loopback()
            || v6.is_unique_local()
            || v6.is_unicast_link_local()
            || v6.is_unspecified();
    }
    false
}

#[cfg(test)]
mod local_host_tests {
    use super::is_local_host;

    #[test]
    fn local_and_private_hosts_are_recognised() {
        for host in [
            "localhost",
            "dev.localhost",
            "printer.local",
            "127.0.0.1",
            "127.9.9.9",
            "10.0.0.5",
            "192.168.18.100",
            "172.16.4.4",
            "169.254.1.1",
            "100.67.24.122",
            "[::1]",
            "fe80::1",
            "fd00::1",
        ] {
            assert!(is_local_host(host), "{host}");
        }
    }

    #[test]
    fn public_hosts_are_not_local() {
        for host in [
            "example.com",
            "8.8.8.8",
            "1.1.1.1",
            "172.32.0.1",
            "100.128.0.1",
            "notlocalhost.test",
            "localhost.example.com",
        ] {
            assert!(!is_local_host(host), "{host}");
        }
    }
}
