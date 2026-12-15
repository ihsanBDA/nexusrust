//! `hyper` + `rustls` HTTP client.
//!
//! One shared runtime and one connection pool for the whole browser. The
//! browser's own pages are fetched by the platform engine; this client serves
//! what the browser does itself: downloads, update checks and anything the
//! chrome needs to read.
//!
//! HTTP/2 is negotiated over ALPN when the server offers it. HTTP/3 is not
//! wired: `hyper`'s h3 client is still experimental and nothing in this phase
//! needs QUIC yet. Recorded as a deviation in `ARCHITECTURE.md`.

use std::time::Duration;

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use crate::error::NetError;
use crate::http::{HttpClient, HttpRequest, HttpResponse, NetFuture};

/// How long a whole request may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// Largest response this client buffers.
const MAX_BODY: usize = 64 * 1024 * 1024;

type Connection = HttpsConnector<HttpConnector>;
type Body = Full<Bytes>;

/// HTTP client backed by `hyper` and `rustls`.
pub struct HyperClient {
    runtime: tokio::runtime::Runtime,
    client: Client<Connection, Body>,
}

impl HyperClient {
    /// Builds the client: one runtime, a pooled connector and the webpki root
    /// store, so no TLS configuration is taken from the environment.
    pub fn new() -> Result<Self, NetError> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .thread_name("nexus-http")
            .build()
            .map_err(|err| NetError::Transport(format!("cannot start the HTTP runtime: {err}")))?;

        let mut http = HttpConnector::new();
        http.set_nodelay(true);
        // Proxies and Tor are routed by the proxy layer, not here.
        http.enforce_http(false);

        let connector = HttpsConnectorBuilder::new()
            .with_provider_and_webpki_roots(crypto_provider())
            .map_err(|err| NetError::Transport(format!("cannot load the root store: {err}")))?
            .https_or_http()
            .enable_http1()
            .enable_http2()
            .wrap_connector(http);

        let client = Client::builder(TokioExecutor::new())
            .pool_idle_timeout(Duration::from_secs(30))
            .build(connector);

        Ok(Self { runtime, client })
    }

    /// The runtime, for callers that need to run their own work next to the
    /// client (the download manager does).
    #[must_use]
    pub fn handle(&self) -> tokio::runtime::Handle {
        self.runtime.handle().clone()
    }
}

impl std::fmt::Debug for HyperClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HyperClient").finish_non_exhaustive()
    }
}

impl HttpClient for HyperClient {
    fn send(&self, request: HttpRequest) -> NetFuture<'_, HttpResponse> {
        let client = self.client.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        // The future runs on the client's own runtime: the caller may be a UI
        // thread with no reactor, and dropping the returned future must not
        // cancel a request that already left the machine.
        let task = async move {
            let result = execute(client, request).await;
            let _ = sender.send(result);
        };
        self.runtime.spawn(task);
        Box::pin(async move {
            receiver
                .await
                .map_err(|_| NetError::Transport("the HTTP task was dropped".to_owned()))?
        })
    }
}

async fn execute(
    client: Client<Connection, Body>,
    request: HttpRequest,
) -> Result<HttpResponse, NetError> {
    if !matches!(request.proxy, nexus_core::ProxyMode::Direct) {
        return Err(NetError::ProxyUnavailable(
            "this client only dials directly; use the proxy layer".to_owned(),
        ));
    }
    let url = request.url;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(NetError::InvalidUrl(format!(
            "{} is not an http(s) URL",
            url.scheme()
        )));
    }

    let mut builder = hyper::Request::builder()
        .method(request.method.as_str())
        .uri(url.as_str())
        .header(hyper::header::USER_AGENT, user_agent());
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    if let Some((start, end)) = request.range {
        builder = builder.header(hyper::header::RANGE, format!("bytes={start}-{end}"));
    }
    let body = Body::new(Bytes::from(request.body));
    let request = builder
        .body(body)
        .map_err(|err| NetError::InvalidUrl(format!("cannot build the request: {err}")))?;

    let response = tokio::time::timeout(REQUEST_TIMEOUT, client.request(request))
        .await
        .map_err(|_| NetError::Transport(format!("{url} timed out")))?
        .map_err(|err| NetError::Transport(format!("{url}: {err}")))?;

    let status = response.status();
    let headers = response
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_ascii_lowercase(),
                String::from_utf8_lossy(value.as_bytes()).into_owned(),
            )
        })
        .collect::<Vec<_>>();

    let collected = tokio::time::timeout(REQUEST_TIMEOUT, response.into_body().collect())
        .await
        .map_err(|_| NetError::Transport(format!("{url}: body timed out")))?
        .map_err(|err| NetError::Transport(format!("{url}: {err}")))?;
    let bytes = collected.to_bytes();
    if bytes.len() > MAX_BODY {
        return Err(NetError::Transport(format!(
            "{url}: response larger than {MAX_BODY} bytes"
        )));
    }

    Ok(HttpResponse {
        status: status.as_u16(),
        headers,
        body: bytes.to_vec(),
    })
}

/// TLS provider: `ring`, chosen over `aws-lc-rs` because it needs no C toolchain
/// at build time, which keeps a clean macOS and Windows build working. It has no
/// post-quantum key exchange yet; when that matters, switch this one function.
#[allow(deprecated)]
fn crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// The browser's own user agent for its internal requests.
fn user_agent() -> String {
    format!("NexusRust/{}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, TcpListener};

    /// Minimal HTTP/1.1 server that answers every request with one body.
    fn server(body: &'static str) -> std::net::SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = [0_u8; 2048];
                let _ = stream.read(&mut head);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        addr
    }

    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
    }

    #[test]
    fn a_get_round_trips_through_the_client() {
        let addr = server("hello from the local origin");
        let client = HyperClient::new().expect("client");
        let mut request =
            HttpRequest::get(url::Url::parse(&format!("http://{addr}/page")).expect("url"));
        request
            .headers
            .push(("accept".to_owned(), "text/plain".to_owned()));

        let response = runtime().block_on(client.send(request)).expect("request");
        assert_eq!(response.status, 200);
        assert!(response.is_success());
        assert_eq!(response.header("content-type"), Some("text/plain"));
        assert_eq!(response.body, b"hello from the local origin");
    }

    #[test]
    fn a_range_header_reaches_the_origin() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = [0_u8; 2048];
                let read = stream.read(&mut head).unwrap_or(0);
                let text = String::from_utf8_lossy(&head[..read]).into_owned();
                let _ = sender.send(text);
                let _ = stream.write_all(
                    b"HTTP/1.1 206 Partial Content\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi",
                );
            }
        });

        let client = HyperClient::new().expect("client");
        let mut request =
            HttpRequest::get(url::Url::parse(&format!("http://{addr}/file")).expect("url"));
        request.range = Some((0, 1));
        let response = runtime().block_on(client.send(request)).expect("request");
        assert_eq!(response.status, 206);
        let seen = receiver.recv_timeout(Duration::from_secs(5)).expect("head");
        assert!(
            seen.to_ascii_lowercase().contains("range: bytes=0-1"),
            "got: {seen}"
        );
    }

    #[test]
    fn a_proxy_request_is_refused_instead_of_dialled_directly() {
        let client = HyperClient::new().expect("client");
        let mut request = HttpRequest::get(url::Url::parse("https://example.com/").expect("url"));
        request.proxy = nexus_core::ProxyMode::Socks5 {
            url: "socks5://127.0.0.1:9050".to_owned(),
        };
        let result = runtime().block_on(client.send(request));
        assert!(matches!(result, Err(NetError::ProxyUnavailable(_))));
    }

    #[test]
    fn a_non_http_scheme_is_refused() {
        let client = HyperClient::new().expect("client");
        let request = HttpRequest::get(url::Url::parse("file:///etc/passwd").expect("url"));
        let result = runtime().block_on(client.send(request));
        assert!(matches!(result, Err(NetError::InvalidUrl(_))));
    }
}
