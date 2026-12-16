//! The web view contract.

use std::sync::Arc;

use nexus_core::{ContainerId, ProfileId, TabId};
use url::Url;

use crate::error::EngineError;

/// Viewport rectangle in physical pixels, relative to the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ViewBounds {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

impl ViewBounds {
    /// A view with no pixels cannot be shown.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

/// What the engine can actually do on this platform.
///
/// Request interception is the load-bearing one: `wry` exposes it only on
/// WebView2 and WKWebView. Where it is false, `nexus-net` filters through a
/// local proxy instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EngineCapabilities {
    /// Human-readable engine name, for example `"WebKitGTK"`.
    pub name: &'static str,
    /// Can block or rewrite a request before it is sent.
    pub request_interception: bool,
    /// Can release and restore a view's process.
    pub suspend: bool,
    /// Can capture the visible viewport.
    pub screenshot: bool,
    /// Supports per-view cookie and storage partitions.
    pub partitions: bool,
}

/// Navigation progress reported by a backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadEvent {
    /// The engine started loading.
    Started(Url),
    /// The document committed (the URL bar may change now).
    Committed(Url),
    /// The load completed.
    Finished(Url),
    /// The load failed; `message` is the engine's text.
    Failed {
        /// The URL as the engine reported it. Kept as a string because a
        /// failed load is exactly when the URL may not parse.
        url: String,
        /// Engine error text, kept verbatim for the diagnostics panel.
        message: String,
    },
}

/// What to do with `window.open` and target=_blank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewWindowAction {
    /// Open the URL in a new tab of the same container.
    OpenInNewTab,
    /// Refuse: popups not triggered by a user gesture end here.
    Deny,
}

/// Proxy a view is created with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewProxy {
    /// HTTP CONNECT proxy (`http://host:port`).
    Http(Url),
    /// SOCKS5 proxy (`socks5://host:port`).
    Socks5(Url),
}

/// Audio or video kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    /// Audio-only stream.
    Audio,
    /// Video stream, with or without audio.
    Video,
}

/// A playable stream discovered in the page, for the PiP window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaStream {
    /// Stream URL.
    pub url: Url,
    /// MIME type reported by the page, empty when unknown.
    pub mime: String,
    /// Audio or video.
    pub kind: MediaKind,
}

/// Back/forward availability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HistoryState {
    /// A back entry exists.
    pub can_go_back: bool,
    /// A forward entry exists.
    pub can_go_forward: bool,
}

/// Find-in-page options.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FindOptions {
    /// Match case.
    pub case_sensitive: bool,
    /// Search upwards.
    pub backwards: bool,
    /// Wrap around the document.
    pub wrap: bool,
}

/// Captured viewport.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    /// Pixel width.
    pub width: u32,
    /// Pixel height.
    pub height: u32,
    /// PNG bytes.
    pub png: Vec<u8>,
}

/// Callbacks from the engine into the browser.
///
/// Called on the UI thread. Implementations must not block.
pub trait WebViewHost: Send + Sync {
    /// A navigation progressed.
    fn on_load_event(&self, view: TabId, event: LoadEvent);
    /// The document title changed.
    fn on_title_changed(&self, view: TabId, title: String);
    /// The page asked for a new window.
    fn on_new_window(&self, view: TabId, url: Url) -> NewWindowAction;
    /// The page started a download.
    ///
    /// The engine's own download is allowed only when this returns `true`.
    /// NexusRust runs downloads through its own manager (resume, checksum,
    /// bandwidth), so the shell queues the URL and returns `false`: otherwise
    /// the engine writes a second copy next to the managed one.
    fn on_download(&self, view: TabId, url: Url) -> bool;
    /// The page exposed a playable stream.
    fn on_media_found(&self, view: TabId, stream: MediaStream);
    /// A message the injected page script sent through `window.ipc.postMessage`.
    /// Used for browser shortcuts while the page holds the keyboard.
    fn on_ipc(&self, view: TabId, message: String);
    /// The match count for the last [`WebViewBackend::find_in_page`] call.
    ///
    /// Find is asynchronous on every platform, so the result arrives here
    /// rather than as a return value.
    fn on_find_result(&self, view: TabId, matches: u32);
}

/// Everything needed to create one web view.
pub struct ViewSpec {
    /// Tab that owns the view.
    pub tab: TabId,
    /// Owning profile.
    pub profile: ProfileId,
    /// Container, i.e. storage partition.
    pub container: ContainerId,
    /// Opaque partition key from `nexus-privacy`; engine never parses it.
    pub partition: String,
    /// No disk persistence for this view.
    pub private: bool,
    /// First document, `None` for the new tab page.
    pub url: Option<Url>,
    /// Initial viewport.
    pub bounds: ViewBounds,
    /// Page zoom, percent.
    pub zoom_percent: u16,
    /// Inject the force-dark stylesheet.
    pub force_dark: bool,
    /// Proxy every request must pass through: the filtering proxy, an HTTP
    /// CONNECT proxy or a SOCKS5 proxy. `None` means direct.
    pub proxy: Option<ViewProxy>,
    /// Scripts run in the page's world before any document script, used for
    /// fingerprint patches. Order is preserved.
    pub scripts: Vec<String>,
    /// Event sink.
    pub host: Arc<dyn WebViewHost>,
}

impl std::fmt::Debug for ViewSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewSpec")
            .field("tab", &self.tab)
            .field("profile", &self.profile)
            .field("container", &self.container)
            .field("partition", &self.partition)
            .field("private", &self.private)
            .field("url", &self.url)
            .field("bounds", &self.bounds)
            .field("zoom_percent", &self.zoom_percent)
            .field("force_dark", &self.force_dark)
            .field("proxy", &self.proxy)
            .field("scripts", &self.scripts.len())
            .finish_non_exhaustive()
    }
}

/// One live web view.
pub trait WebViewBackend {
    /// The tab this view belongs to.
    fn tab(&self) -> TabId;

    /// What the backend supports on this platform.
    fn capabilities(&self) -> EngineCapabilities;

    /// Navigates to `url`, replacing the current document.
    fn navigate(&mut self, url: &Url) -> Result<(), EngineError>;

    /// Goes back. Returns `false` when there is no back entry.
    fn back(&mut self) -> Result<bool, EngineError>;

    /// Goes forward. Returns `false` when there is no forward entry.
    fn forward(&mut self) -> Result<bool, EngineError>;

    /// Reloads, optionally bypassing the cache.
    fn reload(&mut self, ignore_cache: bool) -> Result<(), EngineError>;

    /// Stops the current load.
    fn stop(&mut self) -> Result<(), EngineError>;

    /// Back/forward availability.
    fn history_state(&self) -> Result<HistoryState, EngineError>;

    /// Moves and resizes the view inside the window.
    fn set_bounds(&mut self, bounds: ViewBounds) -> Result<(), EngineError>;

    /// Shows or hides the view without destroying it.
    fn set_visible(&mut self, visible: bool) -> Result<(), EngineError>;

    /// Sets page zoom, 25 to 500 percent.
    fn set_zoom(&mut self, percent: u16) -> Result<(), EngineError>;

    /// Injects the force-dark stylesheet on or off.
    fn set_force_dark(&mut self, enabled: bool) -> Result<(), EngineError>;

    /// Runs a script in the page's main world.
    fn eval(&mut self, script: &str) -> Result<(), EngineError>;

    /// Injects a stylesheet into the page.
    fn inject_css(&mut self, css: &str) -> Result<(), EngineError>;

    /// Finds text in the page.
    ///
    /// The number of matches is reported through
    /// [`WebViewHost::on_find_result`]: no platform exposes a synchronous
    /// count.
    fn find_in_page(&mut self, query: &str, options: FindOptions) -> Result<(), EngineError>;

    /// Releases the view's process and memory. The tab stays in the strip.
    fn suspend(&mut self) -> Result<(), EngineError>;

    /// Restores a suspended view.
    fn resume(&mut self) -> Result<(), EngineError>;

    /// Captures the visible viewport as PNG.
    fn screenshot(&mut self) -> Result<Screenshot, EngineError>;

    /// Destroys the view.
    fn close(&mut self) -> Result<(), EngineError>;
}

/// Creates backends. The concrete factory owns the platform event loop handle
/// and the per-partition contexts, so it is exclusive.
pub trait WebViewFactory {
    /// Creates one view.
    fn create(&mut self, spec: ViewSpec) -> Result<Box<dyn WebViewBackend>, EngineError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_width_or_height_is_empty() {
        assert!(
            ViewBounds {
                x: 0,
                y: 0,
                width: 0,
                height: 10
            }
            .is_empty()
        );
        assert!(
            ViewBounds {
                x: 0,
                y: 0,
                width: 10,
                height: 0
            }
            .is_empty()
        );
        assert!(
            !ViewBounds {
                x: 0,
                y: 0,
                width: 10,
                height: 10
            }
            .is_empty()
        );
    }
}
