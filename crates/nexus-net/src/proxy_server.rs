//! Loopback filtering proxy.
//!
//! WebKitGTK has no request-interception hook, so on Linux the filter runs in a
//! proxy the engine is configured to use. Windows and macOS use engine-level
//! interception instead; this proxy is the fallback the capability table
//! announces.
//!
//! What it can and cannot see, stated once so nobody expects more:
//!
//! - `http://` requests arrive in absolute form, so host, path and query are
//!   visible. Rules with `$path`, `$domain` or `$third-party` work as far as the
//!   browser exposes them, and a blocked request never leaves the machine.
//! - `https://` arrives as a `CONNECT host:port` tunnel. Only the host is
//!   visible; the tunnel is opaque by design. A rule that matches on path
//!   cannot fire here, and the browser does not decrypt the connection to make
//!   it possible.
//!
//! One thread per connection, plain `std` sockets: it keeps the proxy free of
//! an async runtime that the rest of the browser does not need. A connection is
//! a file descriptor and a thread; the loopback target is the engine itself, so
//! the count is bounded by what one page can open.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::time::Instant;

use nexus_core::ResourceKind;
use url::Url;

use crate::error::NetError;
use crate::filter::{FilterEngine, FilterVerdict};
use crate::https::{HttpsDecision, HttpsOnly, is_local_host};
use crate::request::RequestMeta;

/// Largest request head the proxy accepts. A page cannot make us buffer more.
const MAX_HEAD: usize = 64 * 1024;
/// How long a client may take to send its request head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(30);
/// How often the accept loop checks whether it should stop.
const ACCEPT_POLL: Duration = Duration::from_millis(20);
/// A blocked host counts once per burst. Network.framework on macOS opens
/// several candidate connections for one blocked resource; without this the
/// counter read 4 blocked for a page with one ad image.
const BLOCK_DEDUPE_WINDOW: Duration = Duration::from_millis(750);

/// How the proxy treats requests besides filtering them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProxyOptions {
    /// Upgrade plain HTTP to HTTPS, as the HTTPS-only setting requires.
    pub https_only: bool,
}

/// A filtering proxy listening on loopback.
///
/// Dropping it stops accepting new connections. Tunnels already open finish on
/// their own, because a half-closed tunnel would break in-flight downloads.
pub struct FilteringProxy {
    addr: SocketAddr,
    running: Arc<AtomicBool>,
    blocked: Arc<AtomicU64>,
}

impl FilteringProxy {
    /// Binds on `127.0.0.1:0` and starts serving with default options.
    pub fn start(filter: Arc<dyn FilterEngine>) -> Result<Self, NetError> {
        Self::start_with(filter, ProxyOptions::default())
    }

    /// Binds on `127.0.0.1:0` and starts serving.
    pub fn start_with(
        filter: Arc<dyn FilterEngine>,
        options: ProxyOptions,
    ) -> Result<Self, NetError> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .map_err(|err| NetError::Io(format!("cannot bind the filtering proxy: {err}")))?;
        let addr = listener
            .local_addr()
            .map_err(|err| NetError::Io(format!("cannot read the proxy address: {err}")))?;
        listener
            .set_nonblocking(true)
            .map_err(|err| NetError::Io(format!("cannot poll the proxy socket: {err}")))?;

        let running = Arc::new(AtomicBool::new(true));
        let blocked = Arc::new(AtomicU64::new(0));
        // Kept alive by the accept loop's clone.
        let recent = Arc::new(Mutex::new(HashMap::new()));
        let loop_flag = Arc::clone(&running);
        let loop_blocked = Arc::clone(&blocked);
        let loop_recent = Arc::clone(&recent);
        std::thread::Builder::new()
            .name("nexus-filter-proxy".to_owned())
            .spawn(move || {
                accept_loop(
                    &listener,
                    &loop_flag,
                    filter,
                    options,
                    &loop_blocked,
                    &loop_recent,
                );
            })
            .map_err(|err| NetError::Io(format!("cannot start the proxy thread: {err}")))?;

        Ok(Self {
            addr,
            running,
            blocked,
        })
    }

    /// Address the proxy listens on.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Proxy URL for the engine's proxy setting.
    #[must_use]
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Requests refused since start.
    #[must_use]
    pub fn blocked(&self) -> u64 {
        self.blocked.load(Ordering::Relaxed)
    }
}

impl Drop for FilteringProxy {
    fn drop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
    }
}

impl std::fmt::Debug for FilteringProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilteringProxy")
            .field("addr", &self.addr)
            .field("blocked", &self.blocked())
            .finish_non_exhaustive()
    }
}

fn accept_loop(
    listener: &TcpListener,
    running: &AtomicBool,
    filter: Arc<dyn FilterEngine>,
    options: ProxyOptions,
    blocked: &Arc<AtomicU64>,
    recent: &Arc<Mutex<HashMap<String, Instant>>>,
) {
    while running.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                // BSD and macOS inherit O_NONBLOCK from the listening socket;
                // an accepted connection must block to be usable.
                if stream.set_nonblocking(false).is_err() {
                    continue;
                }
                let blocked = Arc::clone(blocked);
                let recent = Arc::clone(recent);
                let filter = Arc::clone(&filter);
                // A thread per connection: the proxy is loopback-only, and a
                // failed spawn costs one request, not the browser.
                let _ = std::thread::Builder::new()
                    .name("nexus-filter-conn".to_owned())
                    .spawn(move || {
                        serve(stream, filter.as_ref(), options, &blocked, &recent);
                    });
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => std::thread::sleep(ACCEPT_POLL),
            // The listener is still open; a single failed accept must not stop
            // filtering for every later request.
            Err(_) => std::thread::sleep(ACCEPT_POLL),
        }
    }
}

fn serve(
    mut client: TcpStream,
    filter: &dyn FilterEngine,
    options: ProxyOptions,
    blocked: &AtomicU64,
    recent: &Mutex<HashMap<String, Instant>>,
) {
    let Some(head) = read_head(&mut client) else {
        return;
    };
    let Some(request) = Head::parse(&head) else {
        respond(&mut client, 400, "Bad Request", "malformed proxy request");
        return;
    };

    match request.method.as_str() {
        "CONNECT" => tunnel(client, &request, filter, blocked, recent),
        method
            if method.starts_with("GET")
                || method.starts_with("POST")
                || method.starts_with("HEAD")
                || method.starts_with("PUT")
                || method.starts_with("DELETE")
                || method.starts_with("PATCH")
                || method.starts_with("OPTIONS") =>
        {
            forward(client, &request, filter, options, blocked, recent);
        }
        _ => respond(&mut client, 400, "Bad Request", "unsupported proxy method"),
    }
}

/// A parsed request head, kept as raw text plus the pieces we need.
struct Head {
    method: String,
    target: String,
    /// Header block, first line excluded.
    headers: String,
}

impl Head {
    fn parse(raw: &str) -> Option<Self> {
        let mut lines = raw.split("\r\n");
        let request_line = lines.next()?;
        let mut parts = request_line.split(' ');
        let method = parts.next()?.to_owned();
        let target = parts.next()?.to_owned();
        let version = parts.next()?;
        if method.is_empty() || target.is_empty() || !version.starts_with("HTTP/") {
            return None;
        }
        let headers = lines.collect::<Vec<_>>().join("\r\n");
        Some(Self {
            method,
            target,
            headers,
        })
    }
}

fn split_host_port(raw: &str, default_port: u16) -> (String, u16) {
    let raw = raw.trim();
    // IPv6 literals keep their brackets and colons; only a trailing `:port`
    // after the closing bracket is a port.
    if let Some(end) = raw.rfind(']') {
        let host = raw[..=end].to_owned();
        let port = raw[end + 1..]
            .strip_prefix(':')
            .and_then(|port| port.parse().ok())
            .unwrap_or(default_port);
        return (host, port);
    }
    match raw.rsplit_once(':') {
        Some((host, port)) => (host.to_owned(), port.parse().unwrap_or(default_port)),
        None => (raw.to_owned(), default_port),
    }
}

fn tunnel(
    client: TcpStream,
    request: &Head,
    filter: &dyn FilterEngine,
    blocked: &AtomicU64,
    recent: &Mutex<HashMap<String, Instant>>,
) {
    // CONNECT carries an authority, not a URL: `host:port`, IPv6 in brackets.
    let (host, port) = split_host_port(&request.target, 443);
    let usable = !host.is_empty();
    if !usable {
        let mut client = client;
        respond(&mut client, 400, "Bad Request", "CONNECT needs a host");
        return;
    }
    // Only the host is visible here; build a URL so the same rules apply as on
    // the absolute-form path.
    let Ok(url) = Url::parse(&format!(
        "https://{}:{}/",
        host.trim_matches(['[', ']']),
        port
    )) else {
        let mut client = client;
        respond(&mut client, 400, "Bad Request", "CONNECT host is not a URL");
        return;
    };
    let mut meta = RequestMeta::document(url);
    meta.method = "CONNECT".to_owned();
    meta.kind = ResourceKind::Other;
    if let FilterVerdict::Block(_) = filter.check(&meta) {
        record_block(blocked, recent, &host.to_ascii_lowercase());
        let mut client = client;
        respond(
            &mut client,
            403,
            "Forbidden",
            "blocked by the NexusRust filter",
        );
        return;
    }

    let upstream = match TcpStream::connect((host.trim_matches(['[', ']']), port)) {
        Ok(upstream) => upstream,
        Err(_) => {
            let mut client = client;
            respond(&mut client, 502, "Bad Gateway", "cannot reach the origin");
            return;
        }
    };
    let mut client = client;
    if client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .is_err()
    {
        return;
    }
    pipe(client, upstream);
}

fn forward(
    mut client: TcpStream,
    request: &Head,
    filter: &dyn FilterEngine,
    options: ProxyOptions,
    blocked: &AtomicU64,
    recent: &Mutex<HashMap<String, Instant>>,
) {
    let Ok(url) = Url::parse(&request.target) else {
        respond(
            &mut client,
            400,
            "Bad Request",
            "proxy needs an absolute URL",
        );
        return;
    };
    let Some(host) = url.host_str().map(str::to_owned) else {
        respond(&mut client, 400, "Bad Request", "URL has no host");
        return;
    };
    // HTTPS-only runs before filtering: an upgrade is a different request, and
    // blocking it would be wrong when the HTTPS form is allowed.
    if options.https_only && !is_local_host(&host) {
        match HttpsOnly.decide(&url) {
            HttpsDecision::Upgrade(upgraded) => {
                respond_redirect(&mut client, upgraded.as_str());
                return;
            }
            HttpsDecision::Block(_) => {
                record_block(blocked, recent, &host.to_ascii_lowercase());
                respond(&mut client, 403, "Forbidden", "scheme refused (HTTPS-only)");
                return;
            }
            HttpsDecision::Allow => {}
        }
    }

    let final_url = {
        let mut meta = RequestMeta::document(url.clone());
        meta.method = request.method.clone();
        meta.kind = kind_from_extension(url.path());
        if let FilterVerdict::Block(_) = filter.check(&meta) {
            record_block(blocked, recent, &host.to_ascii_lowercase());
            respond(
                &mut client,
                403,
                "Forbidden",
                "blocked by the NexusRust filter",
            );
            return;
        }
        url
    };

    let port = final_url.port_or_known_default().unwrap_or(80);
    let mut upstream = match TcpStream::connect((host.as_str(), port)) {
        Ok(upstream) => upstream,
        Err(_) => {
            respond(&mut client, 502, "Bad Gateway", "cannot reach the origin");
            return;
        }
    };

    // Absolute form is only valid towards a proxy: the origin needs origin form.
    let mut origin_form = final_url.path().to_owned();
    if origin_form.is_empty() {
        origin_form.push('/');
    }
    if let Some(query) = final_url.query() {
        origin_form.push('?');
        origin_form.push_str(query);
    }
    let mut head = format!("{} {} HTTP/1.1\r\n", request.method, origin_form);
    for line in request.headers.split("\r\n") {
        let name = line
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        // Hop-by-hop headers belong to this connection, not the next one.
        if name.is_empty() || name == "proxy-connection" || name == "proxy-authorization" {
            continue;
        }
        head.push_str(line);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    if upstream.write_all(head.as_bytes()).is_err() {
        respond(
            &mut client,
            502,
            "Bad Gateway",
            "cannot forward the request",
        );
        return;
    }
    pipe(client, upstream);
}

/// Copies bytes in both directions until either side closes.
fn pipe(client: TcpStream, upstream: TcpStream) {
    let Ok(client_read) = client.try_clone() else {
        return;
    };
    let Ok(upstream_write) = upstream.try_clone() else {
        return;
    };

    let upload = std::thread::Builder::new()
        .name("nexus-filter-up".to_owned())
        .spawn(move || {
            let mut source = client_read;
            let mut sink = upstream_write;
            let _ = std::io::copy(&mut source, &mut sink);
            let _ = sink.shutdown(std::net::Shutdown::Write);
        });

    let mut source = upstream;
    let mut sink = client;
    let _ = std::io::copy(&mut source, &mut sink);
    let _ = sink.shutdown(std::net::Shutdown::Write);
    if let Ok(upload) = upload {
        let _ = upload.join();
    }
}

/// Reads up to the end of the request head.
fn read_head(stream: &mut TcpStream) -> Option<String> {
    let _ = stream.set_read_timeout(Some(HEAD_TIMEOUT));
    let deadline = std::time::Instant::now() + HEAD_TIMEOUT;
    let mut buffer = Vec::with_capacity(1024);
    let mut chunk = [0_u8; 2048];
    loop {
        let read = match stream.read(&mut chunk) {
            Ok(0) => return None,
            Ok(read) => read,
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            // A read timeout surfaces as `WouldBlock` once the socket's timeout
            // expires; keep waiting until the deadline, then give up.
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                if std::time::Instant::now() >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            Err(_) => return None,
        };
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.windows(4).any(|window| window == b"\r\n\r\n") {
            return Some(String::from_utf8_lossy(&buffer).into_owned());
        }
        if buffer.len() > MAX_HEAD {
            return None;
        }
    }
}

/// Counts a block, once per host per burst.
fn record_block(blocked: &AtomicU64, recent: &Mutex<HashMap<String, Instant>>, key: &str) {
    let now = Instant::now();
    let mut map = recent
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let fresh = map
        .get(key)
        .is_none_or(|last| now.duration_since(*last) >= BLOCK_DEDUPE_WINDOW);
    if fresh {
        blocked.fetch_add(1, Ordering::Relaxed);
        map.insert(key.to_owned(), now);
    }
    map.retain(|_, last| now.duration_since(*last) < Duration::from_secs(5));
}

/// Answers with a permanent redirect, which is how a proxy upgrades a plain
/// HTTP request without breaking the page's own links.
fn respond_redirect(stream: &mut TcpStream, location: &str) {
    let body = format!("NexusRust: upgraded to {location}\n");
    let response = format!(
        "HTTP/1.1 307 Temporary Redirect\r\n\
         Location: {location}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Loopback hosts never get upgraded: a local development server usually has no
/// TLS at all, and upgrading it would break the page instead of protecting it.
#[must_use]
pub fn is_loopback(host: &str) -> bool {
    matches!(host, "localhost" | "127.0.0.1" | "[::1]" | "::1") || host.ends_with(".localhost")
}

fn respond(stream: &mut TcpStream, status: u16, reason: &str, message: &str) {
    let body = format!("NexusRust: {message}\n");
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Best-effort resource kind from the path. A proxy cannot see the loading
/// context, so this is what the URL says.
fn kind_from_extension(path: &str) -> ResourceKind {
    let path = path.to_ascii_lowercase();
    let extension = path.rsplit_once('.').map(|(_, extension)| extension);
    match extension {
        Some("js" | "mjs") => ResourceKind::Script,
        Some("css") => ResourceKind::Stylesheet,
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "ico") => {
            ResourceKind::Image
        }
        Some("woff" | "woff2" | "ttf" | "otf") => ResourceKind::Font,
        Some("mp4" | "webm" | "mp3" | "ogg" | "m4a") => ResourceKind::Media,
        _ => ResourceKind::Other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::FilterStats;
    use nexus_core::BlockReason;
    use std::collections::HashSet;

    /// Blocks a fixed host set, so the proxy tests do not depend on list syntax.
    struct BlockHosts(HashSet<&'static str>);

    impl FilterEngine for BlockHosts {
        fn load_list(&mut self, _name: &str, _text: &str) -> Result<usize, NetError> {
            Ok(0)
        }
        fn remove_list(&mut self, _name: &str) {}
        fn check(&self, request: &RequestMeta) -> FilterVerdict {
            match request.request_host() {
                Some(host) if self.0.contains(host.as_str()) => {
                    FilterVerdict::Block(BlockReason::Ad)
                }
                _ => FilterVerdict::Allow,
            }
        }
        fn stats(&self) -> FilterStats {
            FilterStats::default()
        }
    }

    fn blocker(hosts: &[&'static str]) -> Arc<dyn FilterEngine> {
        Arc::new(BlockHosts(hosts.iter().copied().collect()))
    }

    /// An origin server that answers every request with `body`.
    fn origin(body: &'static str) -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind origin");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = [0_u8; 2048];
                let _ = stream.read(&mut head);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });
        addr
    }

    fn request(proxy: SocketAddr, raw: &str) -> String {
        let mut stream = TcpStream::connect(proxy).expect("connect proxy");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        stream.write_all(raw.as_bytes()).expect("write");
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response);
        String::from_utf8_lossy(&response).into_owned()
    }

    #[test]
    fn forwards_an_absolute_request_to_the_origin() {
        let origin = origin("hello through the proxy");
        let proxy = FilteringProxy::start(blocker(&[])).expect("proxy");
        let response = request(
            proxy.addr(),
            &format!(
                "GET http://{origin}/page?q=1 HTTP/1.1\r\nHost: {origin}\r\nProxy-Connection: keep-alive\r\n\r\n"
            ),
        );
        assert!(response.starts_with("HTTP/1.1 200 OK"), "got: {response}");
        assert!(
            response.ends_with("hello through the proxy"),
            "got: {response}"
        );
        assert_eq!(proxy.blocked(), 0);
    }

    #[test]
    fn refuses_a_blocked_absolute_request() {
        let proxy = FilteringProxy::start(blocker(&["ads.example"])).expect("proxy");
        let response = request(
            proxy.addr(),
            "GET http://ads.example/tracker.gif HTTP/1.1\r\nHost: ads.example\r\n\r\n",
        );
        assert!(response.starts_with("HTTP/1.1 403"), "got: {response}");
        assert_eq!(proxy.blocked(), 1);
    }

    #[test]
    fn refuses_a_blocked_connect_before_tunnelling() {
        let proxy = FilteringProxy::start(blocker(&["ads.example"])).expect("proxy");
        let response = request(
            proxy.addr(),
            "CONNECT ads.example:443 HTTP/1.1\r\nHost: ads.example:443\r\n\r\n",
        );
        assert!(response.starts_with("HTTP/1.1 403"), "got: {response}");
        assert_eq!(proxy.blocked(), 1);
    }

    #[test]
    fn tunnels_an_allowed_connect() {
        let echo = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind echo");
        let echo_addr = echo.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in echo.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut buffer = [0_u8; 64];
                // Echo until the client closes. Closing after one message makes
                // the test race the kernel: on macOS the socket can be reset
                // before the buffered echo is read.
                loop {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => {
                            if stream.write_all(&buffer[..read]).is_err() {
                                break;
                            }
                            let _ = stream.flush();
                        }
                    }
                }
            }
        });

        let proxy = FilteringProxy::start(blocker(&[])).expect("proxy");
        let mut stream = TcpStream::connect(proxy.addr()).expect("connect proxy");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("timeout");
        stream
            .write_all(
                format!("CONNECT {echo_addr} HTTP/1.1\r\nHost: {echo_addr}\r\n\r\n").as_bytes(),
            )
            .expect("connect line");
        // The establish line arrives in as many segments as the OS decides, so
        // read the whole head before sending anything through the tunnel.
        let mut head = Vec::new();
        let mut chunk = [0_u8; 256];
        loop {
            let read = stream.read(&mut chunk).expect("read establish");
            assert!(read > 0, "the proxy closed the tunnel while establishing");
            head.extend_from_slice(&chunk[..read]);
            if head.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        let established = String::from_utf8_lossy(&head).into_owned();
        assert!(
            established.starts_with("HTTP/1.1 200"),
            "got: {established}"
        );

        stream.write_all(b"ping").expect("write through tunnel");
        let mut echo_back = [0_u8; 16];
        let read = stream.read(&mut echo_back).expect("read echo");
        assert_eq!(&echo_back[..read], b"ping");
        assert_eq!(proxy.blocked(), 0);
    }

    #[test]
    fn https_only_upgrades_a_plain_request() {
        let proxy = FilteringProxy::start_with(blocker(&[]), ProxyOptions { https_only: true })
            .expect("proxy");
        let response = request(
            proxy.addr(),
            "GET http://example.com/page HTTP/1.1\r\nHost: example.com\r\n\r\n",
        );
        assert!(response.starts_with("HTTP/1.1 307"), "got: {response}");
        assert!(
            response.contains("Location: https://example.com/page"),
            "got: {response}"
        );
        assert_eq!(proxy.blocked(), 0);
    }

    #[test]
    fn https_only_leaves_loopback_alone() {
        let origin = origin("local stays local");
        let proxy = FilteringProxy::start_with(blocker(&[]), ProxyOptions { https_only: true })
            .expect("proxy");
        let response = request(
            proxy.addr(),
            &format!("GET http://{origin}/page HTTP/1.1\r\nHost: {origin}\r\n\r\n"),
        );
        assert!(response.starts_with("HTTP/1.1 200"), "got: {response}");
        assert!(response.ends_with("local stays local"));
    }

    #[test]
    fn a_malformed_head_is_rejected() {
        let proxy = FilteringProxy::start(blocker(&[])).expect("proxy");
        let response = request(proxy.addr(), "not-a-request\r\n\r\n");
        assert!(response.starts_with("HTTP/1.1 400"), "got: {response}");
    }

    #[test]
    fn a_burst_of_retries_counts_once() {
        let blocked = AtomicU64::new(0);
        let recent = Mutex::new(HashMap::new());
        for _ in 0..4 {
            record_block(&blocked, &recent, "ads.example");
        }
        assert_eq!(blocked.load(Ordering::Relaxed), 1);
        record_block(&blocked, &recent, "tracker.example");
        assert_eq!(blocked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn host_and_port_parsing_handles_ipv6() {
        assert_eq!(
            split_host_port("[2001:db8::1]:8443", 443),
            ("[2001:db8::1]".to_owned(), 8443)
        );
        assert_eq!(
            split_host_port("[2001:db8::1]", 443),
            ("[2001:db8::1]".to_owned(), 443)
        );
        assert_eq!(
            split_host_port("example.com:8080", 443),
            ("example.com".to_owned(), 8080)
        );
        assert_eq!(
            split_host_port("example.com", 443),
            ("example.com".to_owned(), 443)
        );
    }

    #[test]
    fn resource_kind_follows_the_extension() {
        assert_eq!(kind_from_extension("/a/b.js"), ResourceKind::Script);
        assert_eq!(kind_from_extension("/a/b.CSS"), ResourceKind::Stylesheet);
        assert_eq!(kind_from_extension("/pixel.gif"), ResourceKind::Image);
        assert_eq!(kind_from_extension("/font.woff2"), ResourceKind::Font);
        assert_eq!(kind_from_extension("/clip.webm"), ResourceKind::Media);
        assert_eq!(kind_from_extension("/api/data"), ResourceKind::Other);
        assert_eq!(kind_from_extension("/"), ResourceKind::Other);
    }
}
