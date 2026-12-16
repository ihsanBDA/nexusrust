#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Rendering engine boundary.
//!
//! `nexus-ui` talks to web views only through [`WebViewBackend`], so the
//! concrete engine can change without touching tab logic or chrome code.
//! Phase 0 ships the contract; Phase 1 adds the `wry` implementation.
//!
//! Threading: a web view is created and used on the UI thread only. The
//! platform engines (`WebKitGTK`, `WebView2`, `WKWebView`) are not `Send`, so
//! [`WebViewBackend`] deliberately has no `Send` bound.

pub mod error;
pub mod ipc;
pub mod reader;
pub mod script;
pub mod view;

#[cfg(feature = "backend-wry")]
pub mod wry_backend;

pub use error::EngineError;
pub use ipc::{IpcBridge, IpcMessage, IpcReply};
pub use reader::{ReaderArticle, ReaderExtractor, ReaderTypography};
pub use script::{InjectionTime, ScriptProvider, ScriptWorld, UserScript};
pub use view::{
    EngineCapabilities, FindOptions, HistoryState, LoadEvent, MediaKind, MediaStream,
    NewWindowAction, Screenshot, ViewBounds, ViewProxy, ViewSpec, WebViewBackend, WebViewFactory,
    WebViewHost,
};

#[cfg(feature = "backend-wry")]
pub use wry_backend::{WryFactory, WryView};
