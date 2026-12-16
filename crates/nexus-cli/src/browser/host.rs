//! Engine callbacks, queued for the UI thread.
//!
//! Platform engines call back from their own loop. Nothing here touches
//! browser state directly: an event is pushed, the egui context is asked for a
//! repaint, and the shell drains the queue at the start of the next frame. That
//! keeps every state change on one thread.

use std::sync::Mutex;

use eframe::egui;
use nexus_core::TabId;
use nexus_engine::{LoadEvent, MediaKind, MediaStream, NewWindowAction, WebViewHost};
use url::Url;

/// One thing the engine reported.
#[derive(Debug, Clone, PartialEq)]
pub enum HostEvent {
    /// Navigation progress.
    Load {
        /// Owning tab.
        tab: TabId,
        /// What happened.
        event: LoadEvent,
    },
    /// The document title changed.
    Title {
        /// Owning tab.
        tab: TabId,
        /// New title.
        title: String,
    },
    /// The page asked for a new window. The shell opens a tab for it.
    NewWindow {
        /// Tab that asked.
        tab: TabId,
        /// Requested URL.
        url: Url,
    },
    /// A download started.
    Download {
        /// Tab that started it.
        tab: TabId,
        /// File URL.
        url: Url,
    },
    /// A browser shortcut pressed while the page had the keyboard.
    Shortcut {
        /// Owning tab.
        tab: TabId,
        /// Shortcut name, e.g. `ctrl+t`.
        name: String,
    },
    /// The page declared a playable media element.
    MediaFound {
        /// Owning tab.
        tab: TabId,
        /// The stream the page exposed.
        stream: MediaStream,
    },
    /// A favicon finished downloading in the background.
    Favicon {
        /// Host the icon belongs to.
        host: String,
        /// Raw icon bytes (ICO or PNG).
        bytes: Vec<u8>,
    },
    /// Find-in-page finished counting.
    FindResult {
        /// Owning tab.
        tab: TabId,
        /// Match count.
        matches: u32,
    },
}

/// Shared callback sink handed to every view.
pub struct HostBridge {
    events: Mutex<Vec<HostEvent>>,
    ctx: egui::Context,
}

impl HostBridge {
    /// Creates a sink that repaints `ctx` as events arrive.
    #[must_use]
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            ctx,
        }
    }

    /// Queues a favicon fetched on a worker thread.
    pub fn push_favicon(&self, host: String, bytes: Vec<u8>) {
        self.push(HostEvent::Favicon { host, bytes });
    }

    /// Takes every queued event.
    pub fn drain(&self) -> Vec<HostEvent> {
        match self.events.lock() {
            Ok(mut queue) => std::mem::take(&mut *queue),
            // A panicking view callback must not deadlock the shell; the
            // queue is still readable through the poison guard.
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    fn push(&self, event: HostEvent) {
        match self.events.lock() {
            Ok(mut queue) => queue.push(event),
            Err(poisoned) => poisoned.into_inner().push(event),
        }
        self.ctx.request_repaint();
    }
}

impl std::fmt::Debug for HostBridge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBridge").finish_non_exhaustive()
    }
}

impl WebViewHost for HostBridge {
    fn on_load_event(&self, tab: TabId, event: LoadEvent) {
        self.push(HostEvent::Load { tab, event });
    }

    fn on_title_changed(&self, tab: TabId, title: String) {
        self.push(HostEvent::Title { tab, title });
    }

    fn on_new_window(&self, tab: TabId, url: Url) -> NewWindowAction {
        self.push(HostEvent::NewWindow { tab, url });
        NewWindowAction::OpenInNewTab
    }

    fn on_download(&self, tab: TabId, url: Url) -> bool {
        self.push(HostEvent::Download { tab, url });
        // `false` cancels the engine's own download; the manager handles it.
        // Returning `true` made WebKit/WebView2/WKWebView save a second copy.
        false
    }

    fn on_media_found(&self, tab: TabId, stream: MediaStream) {
        self.push(HostEvent::MediaFound { tab, stream });
    }

    fn on_ipc(&self, tab: TabId, message: String) {
        if let Some(name) = message.strip_prefix("shortcut:") {
            self.push(HostEvent::Shortcut {
                tab,
                name: name.to_owned(),
            });
        } else if let Some(payload) = message.strip_prefix("media:") {
            // `kind|mime|url`; the URL itself may contain `|`, so split twice.
            let mut parts = payload.splitn(3, '|');
            let kind = parts.next().unwrap_or("video");
            let mime = parts.next().unwrap_or("").to_owned();
            if let Some(url) = parts.next().and_then(|raw| Url::parse(raw).ok()) {
                self.on_media_found(
                    tab,
                    MediaStream {
                        url,
                        mime,
                        kind: if kind == "audio" {
                            MediaKind::Audio
                        } else {
                            MediaKind::Video
                        },
                    },
                );
            }
        }
    }

    fn on_find_result(&self, tab: TabId, matches: u32) {
        self.push(HostEvent::FindResult { tab, matches });
    }
}
