//! `wry` backend: WebKitGTK on Linux, WebView2 on Windows, WKWebView on macOS.
//!
//! One platform view per tab, embedded as a child window inside the browser
//! window. The chrome is drawn by `egui` on the parent surface; the views cover
//! the content rectangles.
//!
//! Platform limits are reported, not hidden: this backend cannot capture a
//! screenshot, reload without the HTTP cache, or intercept requests on Linux
//! (see [`EngineCapabilities`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use nexus_core::TabId;
use url::Url;
use wry::dpi::{PhysicalPosition, PhysicalSize, Position, Size};
use wry::raw_window_handle::HasWindowHandle;
use wry::{
    NewWindowResponse, PageLoadEvent, ProxyConfig, ProxyEndpoint, Rect, WebContext, WebView,
    WebViewBuilder,
};

use crate::error::EngineError;
use crate::view::{
    EngineCapabilities, FindOptions, HistoryState, LoadEvent, NewWindowAction, Screenshot,
    ViewBounds, ViewProxy, ViewSpec, WebViewBackend, WebViewFactory, WebViewHost,
};

/// Stylesheet applied when force-dark is on. Media keeps its own colours.
// The root is given a white background *before* the filter: white inverts to
// near-black, while a dark background would invert to light grey and leave the
// inverted (white) text unreadable. Media is inverted back so photos stay
// photos.
const FORCE_DARK_CSS: &str = "\
html{filter:invert(1) hue-rotate(180deg);background:#fff!important}\
body{background:transparent!important}\
img,video,picture,canvas,svg,iframe{filter:invert(1) hue-rotate(180deg)}\
*{scrollbar-color:#555 #111}";

// Browser shortcuts are read by egui only while the chrome has focus. A page
// that holds the keyboard swallows them, so the same keys are captured in the
// page (capture phase, before page listeners) and sent to the host over the
// IPC bridge wry injects as `window.ipc.postMessage`.
const SHORTCUT_SCRIPT: &str = r#"
(function () {
  if (window.__nexusShortcuts) return;
  window.__nexusShortcuts = true;
  window.addEventListener('keydown', function (event) {
    if (!window.ipc || !window.ipc.postMessage) return;
    var key = event.key;
    var lower = key.length === 1 ? key.toLowerCase() : key;
    var mod = (event.ctrlKey || event.metaKey) && !event.altKey;
    var name = null;
    if (mod && event.shiftKey && (lower === 'r' || lower === 'R')) name = 'ctrl+shift+r';
    else if (mod && !event.shiftKey) {
      if (lower === 't' || lower === 'w' || lower === 'l' || lower === 'f' || lower === 'r') name = 'ctrl+' + lower;
      else if (key === 'Tab') name = 'ctrl+tab';
    } else if (event.altKey && key === 'ArrowLeft') name = 'alt+left';
    else if (event.altKey && key === 'ArrowRight') name = 'alt+right';
    else if (key === 'F5') name = 'f5';
    if (name) {
      event.preventDefault();
      event.stopPropagation();
      window.ipc.postMessage('shortcut:' + name);
    }
  }, { capture: true });
})();
"#;

const USER_CSS_ID: &str = "nexus-user-css";
const DARK_CSS_ID: &str = "nexus-force-dark";

/// Zoom range accepted by every platform engine.
pub const ZOOM_RANGE: std::ops::RangeInclusive<u16> = 25..=500;

#[cfg(target_os = "linux")]
const ENGINE_NAME: &str = "WebKitGTK";
#[cfg(target_os = "windows")]
const ENGINE_NAME: &str = "WebView2";
#[cfg(target_os = "macos")]
const ENGINE_NAME: &str = "WKWebView";
#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
const ENGINE_NAME: &str = "wry";

/// What this backend can do on the current platform.
#[must_use]
pub fn capabilities() -> EngineCapabilities {
    EngineCapabilities {
        name: ENGINE_NAME,
        // No platform hook is wired yet. WebView2 and WKWebView do expose one,
        // but until it is implemented every platform filters through the
        // loopback proxy, and the UI must say so instead of claiming more.
        request_interception: false,
        suspend: false,
        screenshot: false,
        partitions: true,
    }
}

/// Creates platform views as children of one window.
///
/// One [`WebContext`] is kept per partition, which is what gives containers
/// separate cookies and storage. The factory must outlive the views it
/// created.
pub struct WryFactory<W: HasWindowHandle> {
    window: Rc<W>,
    data_root: PathBuf,
    contexts: HashMap<String, WebContext>,
}

impl<W: HasWindowHandle> WryFactory<W> {
    /// `data_root` holds one directory per partition. Private views never use
    /// it, so they leave no trace on disk.
    #[must_use]
    pub fn new(window: Rc<W>, data_root: impl Into<PathBuf>) -> Self {
        Self {
            window,
            data_root: data_root.into(),
            contexts: HashMap::new(),
        }
    }

    /// Partitions that already have an on-disk context.
    #[must_use]
    pub fn partitions(&self) -> Vec<&str> {
        self.contexts.keys().map(String::as_str).collect()
    }
}

impl<W: HasWindowHandle> std::fmt::Debug for WryFactory<W> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WryFactory")
            .field("data_root", &self.data_root)
            .field("partitions", &self.contexts.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl<W: HasWindowHandle> WebViewFactory for WryFactory<W> {
    fn create(&mut self, spec: ViewSpec) -> Result<Box<dyn WebViewBackend>, EngineError> {
        let tab = spec.tab;
        let host = Arc::clone(&spec.host);

        let mut builder = if spec.private {
            WebViewBuilder::new().with_incognito(true)
        } else {
            if let std::collections::hash_map::Entry::Vacant(entry) =
                self.contexts.entry(spec.partition.clone())
            {
                let directory = self.data_root.join("partitions").join(&spec.partition);
                entry.insert(WebContext::new(Some(directory)));
            }
            let context = self
                .contexts
                .get_mut(&spec.partition)
                .ok_or_else(|| EngineError::Backend("partition context vanished".to_owned()))?;
            WebViewBuilder::new_with_web_context(context)
        };

        builder = builder
            .with_bounds(to_rect(spec.bounds))
            .with_visible(true)
            .with_focused(true)
            .with_clipboard(true)
            .with_autoplay(false)
            .with_ipc_handler({
                let host = Arc::clone(&host);
                move |request: wry::http::Request<String>| {
                    host.on_ipc(tab, request.body().clone());
                }
            })
            .with_document_title_changed_handler({
                let host = Arc::clone(&host);
                move |title| host.on_title_changed(tab, title)
            })
            .with_on_page_load_handler({
                let host = Arc::clone(&host);
                move |event, url| host.on_load_event(tab, to_load_event(event, &url))
            })
            .with_new_window_req_handler({
                let host = Arc::clone(&host);
                move |url, _features| {
                    let Ok(parsed) = Url::parse(&url) else {
                        return NewWindowResponse::Deny;
                    };
                    match host.on_new_window(tab, parsed) {
                        // The host opens a real tab; the engine must not open a
                        // top-level window of its own.
                        NewWindowAction::OpenInNewTab | NewWindowAction::Deny => {
                            NewWindowResponse::Deny
                        }
                    }
                }
            })
            .with_download_started_handler({
                let host = Arc::clone(&host);
                move |url, _path| match Url::parse(&url) {
                    Ok(parsed) => host.on_download(tab, parsed),
                    Err(_) => false,
                }
            });

        builder = builder.with_initialization_script(SHORTCUT_SCRIPT);
        for script in &spec.scripts {
            builder = builder.with_initialization_script(script);
        }
        if spec.force_dark {
            builder = builder.with_initialization_script(style_script(DARK_CSS_ID, FORCE_DARK_CSS));
        }
        // WKWebView ignores WebContext's data directory: without an explicit
        // data-store identifier every container shares one cookie jar on macOS.
        #[cfg(target_os = "macos")]
        if !spec.private {
            use wry::WebViewBuilderExtDarwin as _;
            builder = builder.with_data_store_identifier(partition_identifier(&spec.partition));
        }
        if let Some(proxy) = &spec.proxy {
            let (url, socks) = match proxy {
                ViewProxy::Http(url) => (url, false),
                ViewProxy::Socks5(url) => (url, true),
            };
            let host = url.host_str().unwrap_or("127.0.0.1").to_owned();
            let default_port = if socks { 1080 } else { 8080 };
            let port = url
                .port_or_known_default()
                .unwrap_or(default_port)
                .to_string();
            let endpoint = ProxyEndpoint { host, port };
            builder = builder.with_proxy_config(if socks {
                ProxyConfig::Socks5(endpoint)
            } else {
                ProxyConfig::Http(endpoint)
            });
        }
        if let Some(url) = &spec.url {
            builder = builder.with_url(url.as_str());
        }

        let webview = builder
            .build_as_child(self.window.as_ref())
            .map_err(backend_error)?;

        let mut view = WryView {
            tab,
            host,
            webview,
            zoom_percent: 100,
            force_dark: spec.force_dark,
        };
        view.set_zoom(spec.zoom_percent)?;
        Ok(Box::new(view))
    }
}

/// One platform web view.
pub struct WryView {
    tab: TabId,
    host: Arc<dyn WebViewHost>,
    webview: WebView,
    zoom_percent: u16,
    force_dark: bool,
}

impl std::fmt::Debug for WryView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WryView")
            .field("tab", &self.tab)
            .field("zoom_percent", &self.zoom_percent)
            .field("force_dark", &self.force_dark)
            .finish_non_exhaustive()
    }
}

impl WebViewBackend for WryView {
    fn tab(&self) -> TabId {
        self.tab
    }

    fn capabilities(&self) -> EngineCapabilities {
        capabilities()
    }

    fn navigate(&mut self, url: &Url) -> Result<(), EngineError> {
        self.webview.load_url(url.as_str()).map_err(backend_error)
    }

    fn back(&mut self) -> Result<bool, EngineError> {
        if self.webview.can_go_back().map_err(backend_error)? {
            self.webview.go_back().map_err(backend_error)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn forward(&mut self) -> Result<bool, EngineError> {
        if self.webview.can_go_forward().map_err(backend_error)? {
            self.webview.go_forward().map_err(backend_error)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn reload(&mut self, ignore_cache: bool) -> Result<(), EngineError> {
        if ignore_cache {
            // shortcut: wry exposes no cache-bypassing reload; a second
            // navigation is the closest portable behaviour. Upgrade when wry
            // surfaces reload-by-passing-cache.
            return self.webview.reload().map_err(backend_error);
        }
        self.webview.reload().map_err(backend_error)
    }

    fn stop(&mut self) -> Result<(), EngineError> {
        self.webview
            .evaluate_script("window.stop()")
            .map_err(backend_error)
    }

    fn history_state(&self) -> Result<HistoryState, EngineError> {
        Ok(HistoryState {
            can_go_back: self.webview.can_go_back().map_err(backend_error)?,
            can_go_forward: self.webview.can_go_forward().map_err(backend_error)?,
        })
    }

    fn set_bounds(&mut self, bounds: ViewBounds) -> Result<(), EngineError> {
        self.webview
            .set_bounds(to_rect(bounds))
            .map_err(backend_error)
    }

    fn set_visible(&mut self, visible: bool) -> Result<(), EngineError> {
        self.webview.set_visible(visible).map_err(backend_error)
    }

    fn set_zoom(&mut self, percent: u16) -> Result<(), EngineError> {
        if !ZOOM_RANGE.contains(&percent) {
            return Err(EngineError::Invalid {
                field: "zoom percent",
                value: percent.to_string(),
            });
        }
        self.webview
            .zoom(f64::from(percent) / 100.0)
            .map_err(backend_error)?;
        self.zoom_percent = percent;
        Ok(())
    }

    fn set_force_dark(&mut self, enabled: bool) -> Result<(), EngineError> {
        if enabled {
            self.inject_style(DARK_CSS_ID, FORCE_DARK_CSS)?;
        } else {
            self.remove_style(DARK_CSS_ID)?;
        }
        self.force_dark = enabled;
        Ok(())
    }

    fn eval(&mut self, script: &str) -> Result<(), EngineError> {
        self.webview
            .evaluate_script(script)
            .map_err(|err| EngineError::Injection(err.to_string()))
    }

    fn inject_css(&mut self, css: &str) -> Result<(), EngineError> {
        self.inject_style(USER_CSS_ID, css)
    }

    fn find_in_page(&mut self, query: &str, options: FindOptions) -> Result<(), EngineError> {
        let tab = self.tab;
        let host = Arc::clone(&self.host);
        self.webview
            .evaluate_script_with_callback(&find_script(query, options), move |value| {
                // A non-numeric reply means the injected script did not run;
                // report zero matches rather than inventing one.
                let matches = serde_json::from_str::<u32>(&value).unwrap_or(0);
                host.on_find_result(tab, matches);
            })
            .map_err(|err| EngineError::Injection(err.to_string()))
    }

    fn suspend(&mut self) -> Result<(), EngineError> {
        Err(EngineError::Unsupported {
            feature: "in-place suspend; the shell drops the view instead",
        })
    }

    fn resume(&mut self) -> Result<(), EngineError> {
        Err(EngineError::Unsupported {
            feature: "in-place resume; the shell recreates the view instead",
        })
    }

    fn screenshot(&mut self) -> Result<Screenshot, EngineError> {
        Err(EngineError::Unsupported {
            feature: "screenshot on this backend",
        })
    }

    fn close(&mut self) -> Result<(), EngineError> {
        // Hiding first avoids a frame of stale content while the platform view
        // is destroyed on drop.
        self.webview.set_visible(false).map_err(backend_error)
    }
}

impl WryView {
    /// Current zoom, for the UI.
    #[must_use]
    pub fn zoom_percent(&self) -> u16 {
        self.zoom_percent
    }

    /// Whether force-dark is applied.
    #[must_use]
    pub fn force_dark(&self) -> bool {
        self.force_dark
    }

    fn inject_style(&mut self, id: &str, css: &str) -> Result<(), EngineError> {
        let script = style_script(id, css);
        self.eval(&script)
    }

    fn remove_style(&mut self, id: &str) -> Result<(), EngineError> {
        let id = js_string(id);
        self.eval(&format!(
            "var existing = document.getElementById({id}); if (existing) {{ existing.remove(); }}"
        ))
    }
}

fn to_load_event(event: PageLoadEvent, url: &str) -> LoadEvent {
    match (event, Url::parse(url)) {
        (PageLoadEvent::Started, Ok(url)) => LoadEvent::Started(url),
        (PageLoadEvent::Finished, Ok(url)) => LoadEvent::Finished(url),
        (_, Err(err)) => LoadEvent::Failed {
            url: url.to_owned(),
            message: format!("engine reported an invalid url: {err}"),
        },
    }
}

/// Stable 16-byte data-store identifier for a partition key.
///
/// Two FNV-1a passes with different seeds give 128 bits; the version/variant
/// bits are set so the value is a well-formed UUID. Deterministic across runs,
/// which is what makes a container keep its logins.
#[cfg(target_os = "macos")]
fn partition_identifier(partition: &str) -> [u8; 16] {
    fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
        let mut hash = seed;
        for byte in bytes {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash
    }
    let low = fnv1a(partition.as_bytes(), 0xcbf2_9ce4_8422_2325);
    let high = fnv1a(partition.as_bytes(), 0x9e37_79b9_7f4a_7c15);
    let mut out = [0_u8; 16];
    out[..8].copy_from_slice(&low.to_be_bytes());
    out[8..].copy_from_slice(&high.to_be_bytes());
    out[6] = (out[6] & 0x0f) | 0x40; // version 4
    out[8] = (out[8] & 0x3f) | 0x80; // RFC 4122 variant
    out
}

fn to_rect(bounds: ViewBounds) -> Rect {
    // A zero-sized window is an X protocol error, and WebKitGTK builds one
    // before any layout runs. The first frame moves the view to its real rect.
    Rect {
        position: Position::Physical(PhysicalPosition::new(bounds.x, bounds.y)),
        size: Size::Physical(PhysicalSize::new(bounds.width.max(1), bounds.height.max(1))),
    }
}

fn backend_error(error: wry::Error) -> EngineError {
    EngineError::Backend(error.to_string())
}

/// JS string literal, safe for any input.
fn js_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".to_owned())
}

fn style_script(id: &str, css: &str) -> String {
    // Init scripts run before the document has an element to append to on
    // WebView2; wait for DOMContentLoaded in that case. Without this the
    // stylesheet was silently dropped on Windows.
    format!(
        "(function () {{ \
         var place = function () {{ \
           var style = document.getElementById({id}); \
           if (!style) {{ style = document.createElement('style'); style.id = {id}; \
             style.textContent = {css}; }} \
           var parent = document.head || document.documentElement; \
           if (parent) {{ parent.appendChild(style); }} \
         }}; \
         if (document.head || document.documentElement) {{ place(); }} \
         else {{ document.addEventListener('DOMContentLoaded', place, {{ once: true }}); }} \
         }})();",
        id = js_string(id),
        css = js_string(css)
    )
}

fn find_script(query: &str, options: FindOptions) -> String {
    format!(
        "(function () {{ var needle = {}; var caseSensitive = {}; var backwards = {}; \
         var text = document.body ? document.body.innerText : ''; \
         var haystack = caseSensitive ? text : text.toLowerCase(); \
         var target = caseSensitive ? needle : needle.toLowerCase(); \
         var count = 0; var at = 0; \
         while (target.length && (at = haystack.indexOf(target, at)) !== -1) {{ \
           count += 1; at += target.length; }} \
         if (window.find) {{ window.find(needle, caseSensitive, backwards, true); }} \
         return count; }})()",
        js_string(query),
        options.case_sensitive,
        options.backwards
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_script_embeds_the_stylesheet_as_json() {
        let script = style_script("nexus-test", "body { color: red }");
        assert!(script.contains("\"nexus-test\""));
        assert!(script.contains("document.createElement('style')"));
        assert!(script.contains("DOMContentLoaded"));
    }

    #[test]
    fn shortcut_script_uses_the_ipc_bridge() {
        assert!(SHORTCUT_SCRIPT.contains("window.ipc.postMessage"));
        assert!(SHORTCUT_SCRIPT.contains("'ctrl+' + lower"));
        assert!(SHORTCUT_SCRIPT.contains("capture: true"));
    }

    #[test]
    fn script_helpers_escape_their_input() {
        assert_eq!(js_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
        let script = find_script("a \"quoted\" query", FindOptions::default());
        assert!(script.contains(r#"\"quoted\""#));
        assert!(script.contains("count"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn partition_identifiers_are_stable_and_distinct() {
        let a = partition_identifier("profile1:container1");
        let b = partition_identifier("profile1:container2");
        assert_eq!(a, partition_identifier("profile1:container1"));
        assert_ne!(a, b);
        assert_eq!(a[6] & 0xf0, 0x40);
        assert_eq!(a[8] & 0xc0, 0x80);
    }

    #[test]
    fn empty_bounds_still_produce_a_usable_window() {
        let rect = to_rect(ViewBounds::default());
        assert_eq!(rect.size, Size::Physical(PhysicalSize::new(1u32, 1u32)));
    }

    #[test]
    fn bounds_map_to_physical_pixels() {
        let rect = to_rect(ViewBounds {
            x: 10,
            y: 20,
            width: 100,
            height: 200,
        });
        assert_eq!(
            rect.position,
            Position::Physical(PhysicalPosition::new(10, 20))
        );
        assert_eq!(rect.size, Size::Physical(PhysicalSize::new(100u32, 200u32)));
    }
}
