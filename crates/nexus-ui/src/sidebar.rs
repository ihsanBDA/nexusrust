//! Sidebar panels.

use url::Url;

/// A panel shown in the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarPanel {
    /// Scratch notes, stored with the profile.
    Notes,
    /// Calculator, the same evaluator as the omnibox.
    Calculator,
    /// A web panel, for example a self-hosted service.
    WebPanel {
        /// Panel URL.
        url: Url,
    },
    /// An AI assistant reached over a user-supplied webhook.
    AiAssistant {
        /// Webhook endpoint.
        endpoint: Url,
    },
    /// Installed extensions and their toggles.
    Extensions,
}
