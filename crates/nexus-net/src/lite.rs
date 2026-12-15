//! Lite mode: fewer bytes, fewer requests.

use nexus_core::{BlockReason, ResourceKind};

use crate::request::RequestMeta;

/// What lite mode does with a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiteVerdict {
    /// Send it.
    Allow,
    /// Refuse it.
    Block(BlockReason),
}

/// Lite mode rules, evaluated on the request path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiteModePolicy {
    /// Master switch.
    pub enabled: bool,
    /// No images, media, fonts or third-party scripts.
    pub text_only: bool,
    /// Drop third-party fonts even when not text-only.
    pub block_third_party_fonts: bool,
}

impl Default for LiteModePolicy {
    fn default() -> Self {
        Self {
            enabled: false,
            text_only: false,
            block_third_party_fonts: true,
        }
    }
}

impl LiteModePolicy {
    /// Classifies one request.
    #[must_use]
    pub fn classify(&self, request: &RequestMeta) -> LiteVerdict {
        if !self.enabled {
            return LiteVerdict::Allow;
        }
        if self.text_only {
            match request.kind {
                ResourceKind::Document | ResourceKind::Stylesheet | ResourceKind::Xhr => {
                    return LiteVerdict::Allow;
                }
                ResourceKind::Script if !request.is_third_party() => return LiteVerdict::Allow,
                _ => return LiteVerdict::Block(BlockReason::LiteMode),
            }
        }
        if self.block_third_party_fonts
            && request.kind == ResourceKind::Font
            && request.is_third_party()
        {
            return LiteVerdict::Block(BlockReason::LiteMode);
        }
        LiteVerdict::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use url::Url;

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    fn request(kind: ResourceKind, target: &str, page: Option<&str>) -> RequestMeta {
        let mut request = RequestMeta::document(url(target));
        request.kind = kind;
        request.initiator = page.map(url);
        request
    }

    #[test]
    fn disabled_allows_everything() {
        let policy = LiteModePolicy::default();
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Media,
                "https://a.example/v.mp4",
                None
            )),
            LiteVerdict::Allow
        );
    }

    #[test]
    fn text_only_blocks_images_media_and_fonts() {
        let policy = LiteModePolicy {
            enabled: true,
            text_only: true,
            block_third_party_fonts: true,
        };
        for kind in [ResourceKind::Image, ResourceKind::Media, ResourceKind::Font] {
            assert_eq!(
                policy.classify(&request(kind, "https://a.example/x", None)),
                LiteVerdict::Block(BlockReason::LiteMode),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn text_only_keeps_documents_stylesheets_and_first_party_scripts() {
        let policy = LiteModePolicy {
            enabled: true,
            text_only: true,
            block_third_party_fonts: true,
        };
        assert_eq!(
            policy.classify(&request(ResourceKind::Document, "https://a.example/", None)),
            LiteVerdict::Allow
        );
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Stylesheet,
                "https://a.example/s.css",
                None
            )),
            LiteVerdict::Allow
        );
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Script,
                "https://a.example/app.js",
                Some("https://a.example/")
            )),
            LiteVerdict::Allow
        );
    }

    #[test]
    fn text_only_blocks_third_party_scripts() {
        let policy = LiteModePolicy {
            enabled: true,
            text_only: true,
            block_third_party_fonts: true,
        };
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Script,
                "https://cdn.other.example/app.js",
                Some("https://a.example/")
            )),
            LiteVerdict::Block(BlockReason::LiteMode)
        );
    }

    #[test]
    fn third_party_fonts_are_dropped_without_text_only() {
        let policy = LiteModePolicy {
            enabled: true,
            text_only: false,
            block_third_party_fonts: true,
        };
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Font,
                "https://fonts.other.example/x.woff2",
                Some("https://a.example/")
            )),
            LiteVerdict::Block(BlockReason::LiteMode)
        );
        assert_eq!(
            policy.classify(&request(
                ResourceKind::Font,
                "https://a.example/x.woff2",
                Some("https://a.example/")
            )),
            LiteVerdict::Allow
        );
    }
}
