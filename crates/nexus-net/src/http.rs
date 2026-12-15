//! HTTP client contract.
//!
//! Kept transport-agnostic so Phase 2 can pick `hyper` + `rustls` without
//! changing the download manager or the interceptor.

use std::future::Future;
use std::pin::Pin;

use url::Url;

use crate::error::NetError;

/// A boxed, sendable future. Object-safe traits cannot use `async fn`.
pub type NetFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, NetError>> + Send + 'a>>;

/// One HTTP request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// Target URL.
    pub url: Url,
    /// HTTP method, uppercase.
    pub method: String,
    /// Request headers, sent verbatim.
    pub headers: Vec<(String, String)>,
    /// Byte range, `(start, end_inclusive)`.
    pub range: Option<(u64, u64)>,
    /// Request body, empty for GET and HEAD.
    pub body: Vec<u8>,
    /// Proxy for this request.
    pub proxy: nexus_core::ProxyMode,
}

impl HttpRequest {
    /// A plain GET with no headers.
    #[must_use]
    pub fn get(url: Url) -> Self {
        Self {
            url,
            method: "GET".to_owned(),
            headers: Vec::new(),
            range: None,
            body: Vec::new(),
            proxy: nexus_core::ProxyMode::Direct,
        }
    }
}

/// One HTTP response, body buffered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code.
    pub status: u16,
    /// Response headers, lowercased names.
    pub headers: Vec<(String, String)>,
    /// Response body.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// First header with this name, case-insensitive.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let name = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.as_str())
    }

    /// Whether the response carries a success status.
    #[must_use]
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Sends HTTP requests through the configured proxy and TLS stack.
pub trait HttpClient: Send + Sync {
    /// Sends one request.
    fn send(&self, request: HttpRequest) -> NetFuture<'_, HttpResponse>;
}
