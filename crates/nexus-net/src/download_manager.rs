//! Download manager: segmented requests, resume, checksum verification.
//!
//! One worker thread per download. The worker asks the HTTP client for the
//! remaining ranges one at a time and appends them to `<destination>.part`; a
//! pause is honoured between ranges, so the partial file is always a clean
//! prefix of the file. Resume continues from the recorded offset, which is what
//! makes an interrupted download cheap instead of restarting it.
//!
//! `sha2` verifies the finished file when the caller supplies a digest. Nothing
//! is renamed into place until it matches.

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nexus_core::DownloadId;
use sha2::{Digest, Sha256};

use crate::download::{DownloadManager, DownloadProgress, DownloadSpec, DownloadState};
use crate::error::NetError;
use crate::http::{HttpClient, HttpRequest, HttpResponse};
use crate::rate::{RateLimiter, TokenBucket};

/// Largest file this manager accepts, to keep a typo from filling the disk.
const MAX_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Largest range requested at once. Small enough that progress moves and a
/// pause is honoured within a fraction of a second, even on a slow line.
const CHUNK_BYTES: u64 = 128 * 1024;
/// Bytes written between two limiter checks and progress updates.
const SLICE_BYTES: usize = 16 * 1024;

/// Shared state for one download, readable while the worker runs.
struct Entry {
    id: DownloadId,
    spec: DownloadSpec,
    state: Mutex<DownloadState>,
    downloaded: AtomicU64,
    total: AtomicU64,
    speed: AtomicU64,
    active: AtomicU8,
    pause: AtomicBool,
    cancel: AtomicBool,
}

impl Entry {
    fn set_state(&self, state: DownloadState) {
        *self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = state;
    }

    fn state(&self) -> DownloadState {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    fn progress(&self) -> DownloadProgress {
        let total = self.total.load(Ordering::Relaxed);
        DownloadProgress {
            id: self.id,
            downloaded: self.downloaded.load(Ordering::Relaxed),
            total: (total > 0).then_some(total),
            state: self.state(),
            speed_bps: self.speed.load(Ordering::Relaxed),
            active_segments: self.active.load(Ordering::Relaxed),
        }
    }
}

/// Download manager on top of an [`HttpClient`].
pub struct HttpDownloads {
    client: Arc<dyn HttpClient>,
    next_id: AtomicU64,
    entries: Mutex<BTreeMap<u64, Arc<Entry>>>,
}

impl std::fmt::Debug for HttpDownloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpDownloads")
            .field("known", &self.entries().len())
            .finish_non_exhaustive()
    }
}

impl HttpDownloads {
    /// Builds a manager around a client.
    #[must_use]
    pub fn new(client: Arc<dyn HttpClient>) -> Self {
        Self {
            client,
            next_id: AtomicU64::new(1),
            entries: Mutex::new(BTreeMap::new()),
        }
    }

    fn entries(&self) -> std::sync::MutexGuard<'_, BTreeMap<u64, Arc<Entry>>> {
        self.entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn lookup(&self, id: DownloadId) -> Result<Arc<Entry>, NetError> {
        self.entries()
            .get(&id.get())
            .cloned()
            .ok_or(NetError::DownloadNotFound(id))
    }
}

/// The worker: resolve the size, then append ranges until done or paused.
fn run(client: Arc<dyn HttpClient>, entry: Arc<Entry>) {
    {
        entry.set_state(DownloadState::Running);
        entry.active.store(1, Ordering::Relaxed);
        let result = transfer(client.as_ref(), &entry);
        entry.active.store(0, Ordering::Relaxed);
        match result {
            Ok(()) => {
                entry.set_state(DownloadState::Completed);
            }
            Err(NetError::Transport(reason)) if reason == PAUSED => {
                entry.set_state(DownloadState::Paused);
            }
            Err(err) => {
                entry.set_state(DownloadState::Failed(err.to_string()));
            }
        }
    }
}

fn transfer(client: &dyn HttpClient, entry: &Entry) -> Result<(), NetError> {
    let spec = &entry.spec;
    let part = part_path(&spec.destination);
    if let Some(parent) = part.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|err| NetError::Io(format!("cannot create {}: {err}", parent.display())))?;
    }

    let (total, ranges) = match probe(client, spec)? {
        Probe::Sized { total, ranges } => {
            entry.total.store(total, Ordering::Relaxed);
            if total > MAX_BYTES {
                return Err(NetError::Transport(format!(
                    "{} is larger than the {} byte ceiling",
                    spec.url, MAX_BYTES
                )));
            }
            (total, ranges)
        }
        Probe::Unknown => (0, false),
    };

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)
        .map_err(|err| NetError::Io(format!("cannot open {}: {err}", part.display())))?;
    let mut offset = file
        .metadata()
        .map_err(|err| NetError::Io(format!("cannot stat {}: {err}", part.display())))?
        .len();
    if total > 0 && !ranges && offset > 0 {
        // Without range support a partial file cannot be resumed; start
        // over instead of producing a corrupt file.
        offset = 0;
        file.set_len(0)
            .map_err(|err| NetError::Io(format!("cannot truncate the partial file: {err}")))?;
    }
    entry.downloaded.store(offset, Ordering::Relaxed);

    let limiter = spec
        .limit_bps
        .map_or(Ok(None), |bps| TokenBucket::new(bps, now_ms()).map(Some))?;
    let segments = spec.segments.clamp(1, 16);
    let started = std::time::Instant::now();
    let mut bytes_this_run = 0_u64;

    if total > 0 {
        while offset < total {
            if entry.cancel.load(Ordering::Relaxed) {
                return Err(NetError::Transport("cancelled".to_owned()));
            }
            if entry.pause.load(Ordering::Relaxed) {
                return Err(NetError::Transport(PAUSED.to_owned()));
            }
            // Spread the file over the requested segments, in bounded chunks.
            let span = total.div_ceil(u64::from(segments)).max(1);
            let budget = span.clamp(1, CHUNK_BYTES);
            let end = (offset + budget).min(total) - 1;
            let asked = ranges.then_some((offset, end));
            let response = fetch(client, spec, asked)?;
            let chunk = match response.status {
                206 => response.body,
                200 if asked.is_some() => {
                    // The server ignored the range and sent the whole file:
                    // start over rather than appending it at an offset.
                    offset = 0;
                    file.set_len(0).map_err(|err| {
                        NetError::Io(format!("cannot truncate the partial file: {err}"))
                    })?;
                    response.body
                }
                200 => response.body,
                status => {
                    return Err(NetError::Http {
                        url: spec.url.to_string(),
                        status,
                    });
                }
            };
            if chunk.is_empty() {
                return Err(NetError::Transport(
                    "the server sent an empty body".to_owned(),
                ));
            }
            write_body(
                entry,
                &mut file,
                &chunk,
                &mut offset,
                limiter.as_ref(),
                &mut bytes_this_run,
                started,
                total,
            )?;
        }
    } else {
        // No `Content-Length`: one stream, appended as it arrives.
        let response = fetch(client, spec, None)?;
        if !response.is_success() {
            return Err(NetError::Http {
                url: spec.url.to_string(),
                status: response.status,
            });
        }
        write_body(
            entry,
            &mut file,
            &response.body,
            &mut offset,
            limiter.as_ref(),
            &mut bytes_this_run,
            started,
            0,
        )?;
    }

    file.flush()
        .map_err(|err| NetError::Io(format!("cannot flush: {err}")))?;
    drop(file);

    if let Some(expected) = spec.expected_sha256 {
        let actual = sha256_file(&part)?;
        if actual != expected {
            return Err(NetError::Checksum {
                expected: hex(&expected),
                actual: hex(&actual),
            });
        }
    }

    std::fs::rename(&part, &spec.destination).map_err(|err| {
        NetError::Io(format!(
            "cannot move {} to {}: {err}",
            part.display(),
            spec.destination.display()
        ))
    })?;
    entry.speed.store(0, Ordering::Relaxed);
    Ok(())
}

fn fetch(
    client: &dyn HttpClient,
    spec: &DownloadSpec,
    range: Option<(u64, u64)>,
) -> Result<HttpResponse, NetError> {
    let mut request = HttpRequest::get(spec.url.clone());
    request.range = range;
    if let Some(referrer) = &spec.referrer {
        request
            .headers
            .push(("referer".to_owned(), referrer.as_str().to_owned()));
    }
    pollster::block_on(client.send(request))
}

/// Marker carried through the error type for "stopped on purpose".
const PAUSED: &str = "paused";

/// Writes a received body in slices: limiter check, pause/cancel check and
/// progress update every [`SLICE_BYTES`]. Returns `PAUSED`/`cancelled` as a
/// transport error with the partial data already on disk.
#[allow(clippy::too_many_arguments)]
fn write_body(
    entry: &Entry,
    file: &mut std::fs::File,
    chunk: &[u8],
    offset: &mut u64,
    limiter: Option<&TokenBucket>,
    bytes_this_run: &mut u64,
    started: std::time::Instant,
    total: u64,
) -> Result<(), NetError> {
    for slice in chunk.chunks(SLICE_BYTES) {
        if entry.cancel.load(Ordering::Relaxed) {
            return Err(NetError::Transport("cancelled".to_owned()));
        }
        if entry.pause.load(Ordering::Relaxed) {
            return Err(NetError::Transport(PAUSED.to_owned()));
        }
        if let Some(limiter) = limiter {
            wait_for(limiter, slice.len() as u64);
        }
        file.seek(SeekFrom::Start(*offset))
            .map_err(|err| NetError::Io(format!("cannot seek: {err}")))?;
        file.write_all(slice)
            .map_err(|err| NetError::Io(format!("cannot write: {err}")))?;
        *offset += slice.len() as u64;
        *bytes_this_run += slice.len() as u64;
        // Never claim more bytes than the file holds.
        let shown = if total > 0 {
            (*offset).min(total)
        } else {
            *offset
        };
        entry.downloaded.store(shown, Ordering::Relaxed);
        entry.speed.store(
            bytes_per_second(*bytes_this_run, started),
            Ordering::Relaxed,
        );
    }
    Ok(())
}

fn part_path(destination: &std::path::Path) -> std::path::PathBuf {
    let mut name = destination
        .file_name()
        .map_or_else(|| "download".into(), |name| name.to_os_string());
    name.push(".part");
    destination.with_file_name(name)
}

/// What the server told us about the file.
enum Probe {
    /// Size known, and ranges accepted or not.
    Sized { total: u64, ranges: bool },
    /// No usable `Content-Length`.
    Unknown,
}

fn probe(client: &dyn HttpClient, spec: &DownloadSpec) -> Result<Probe, NetError> {
    let mut request = HttpRequest::get(spec.url.clone());
    request.method = "HEAD".to_owned();
    let response = match pollster::block_on(client.send(request)) {
        Ok(response) => response,
        // A HEAD refusal is not fatal: fall through to a streaming GET.
        Err(_) => return Ok(Probe::Unknown),
    };
    if !response.is_success() {
        return Err(NetError::Http {
            url: spec.url.to_string(),
            status: response.status,
        });
    }
    let total = response
        .header("content-length")
        .and_then(|value| value.parse::<u64>().ok());
    let ranges = response
        .header("accept-ranges")
        .is_some_and(|value| value.to_ascii_lowercase().contains("bytes"));
    match total {
        Some(total) if total > 0 => Ok(Probe::Sized { total, ranges }),
        _ => Ok(Probe::Unknown),
    }
}

fn wait_for(limiter: &dyn RateLimiter, bytes: u64) {
    loop {
        match limiter.reserve(bytes, now_ms()) {
            None | Some(0) => return,
            Some(wait_ms) => std::thread::sleep(std::time::Duration::from_millis(wait_ms.min(200))),
        }
    }
}

fn bytes_per_second(bytes: u64, started: std::time::Instant) -> u64 {
    let elapsed = started.elapsed().as_secs_f64();
    if elapsed <= 0.0 {
        return 0;
    }
    #[allow(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss
    )]
    {
        (bytes as f64 / elapsed) as u64
    }
}

fn sha256_file(path: &std::path::Path) -> Result<[u8; 32], NetError> {
    let mut file = std::fs::File::open(path)
        .map_err(|err| NetError::Io(format!("cannot read {}: {err}", path.display())))?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher)
        .map_err(|err| NetError::Io(format!("cannot hash {}: {err}", path.display())))?;
    Ok(hasher.finalize().into())
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

impl DownloadManager for HttpDownloads {
    fn enqueue(&self, spec: DownloadSpec) -> Result<DownloadId, NetError> {
        if !matches!(spec.url.scheme(), "http" | "https") {
            return Err(NetError::InvalidUrl(format!(
                "cannot download {}",
                spec.url.scheme()
            )));
        }
        let id = DownloadId::new(self.next_id.fetch_add(1, Ordering::Relaxed));
        let entry = Arc::new(Entry {
            id,
            spec,
            state: Mutex::new(DownloadState::Queued),
            downloaded: AtomicU64::new(0),
            total: AtomicU64::new(0),
            speed: AtomicU64::new(0),
            active: AtomicU8::new(0),
            pause: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        });
        self.entries().insert(id.get(), Arc::clone(&entry));
        if let Err(err) = start_worker(Arc::clone(&self.client), Arc::clone(&entry)) {
            entry.set_state(DownloadState::Failed(err.to_string()));
            return Err(err);
        }
        Ok(id)
    }

    fn pause(&self, id: DownloadId) -> Result<(), NetError> {
        let entry = self.lookup(id)?;
        match entry.state() {
            DownloadState::Running | DownloadState::Queued => {}
            state => {
                return Err(NetError::InvalidTransition {
                    id,
                    action: "pause",
                    state,
                });
            }
        }
        entry.pause.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn resume(&self, id: DownloadId) -> Result<(), NetError> {
        let entry = self.lookup(id)?;
        if entry.state() != DownloadState::Paused {
            return Err(NetError::InvalidTransition {
                id,
                action: "resume",
                state: entry.state(),
            });
        }
        entry.pause.store(false, Ordering::Relaxed);
        entry.set_state(DownloadState::Queued);
        start_worker(Arc::clone(&self.client), entry)
    }

    fn cancel(&self, id: DownloadId) -> Result<(), NetError> {
        let entry = self.lookup(id)?;
        // A finished download is not cancelled: deleting a completed file is
        // the user's business, not a stray click on a stale button.
        if matches!(
            entry.state(),
            DownloadState::Completed | DownloadState::Failed(_) | DownloadState::Cancelled
        ) {
            return Err(NetError::InvalidTransition {
                id,
                action: "cancel",
                state: entry.state(),
            });
        }
        entry.cancel.store(true, Ordering::Relaxed);
        entry.pause.store(false, Ordering::Relaxed);
        let part = part_path(&entry.spec.destination);
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&entry.spec.destination);
        entry.set_state(DownloadState::Cancelled);
        Ok(())
    }

    fn progress(&self, id: DownloadId) -> Result<DownloadProgress, NetError> {
        Ok(self.lookup(id)?.progress())
    }

    fn list(&self) -> Vec<DownloadProgress> {
        // Newest first.
        self.entries()
            .values()
            .rev()
            .map(|entry| entry.progress())
            .collect()
    }
}

fn start_worker(client: Arc<dyn HttpClient>, entry: Arc<Entry>) -> Result<(), NetError> {
    std::thread::Builder::new()
        .name("nexus-download".to_owned())
        .spawn(move || run(client, entry))
        .map(|_| ())
        .map_err(|err| NetError::Transport(format!("cannot start a download worker: {err}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};
    use std::path::PathBuf;

    /// Serves one byte pattern with `Content-Length` and byte ranges.
    fn range_server(body: &'static [u8]) -> std::net::SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("bind");
        let addr = listener.local_addr().expect("addr");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { return };
                std::thread::spawn(move || {
                    let _ = serve_range(stream, body);
                });
            }
        });
        addr
    }

    fn serve_range(stream: TcpStream, body: &'static [u8]) -> std::io::Result<()> {
        let mut reader = BufReader::new(stream);
        let mut head = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line)? == 0 {
                return Ok(());
            }
            if line == "\r\n" {
                break;
            }
            head.push_str(&line);
        }
        let mut stream = reader.into_inner();
        let method = head.split(' ').next().unwrap_or("").to_owned();
        // Header names arrive lowercased from hyper.
        let range = head
            .lines()
            .find_map(|line| {
                let lower = line.to_ascii_lowercase();
                lower
                    .strip_prefix("range: bytes=")
                    .map(|value| value.to_owned())
            })
            .and_then(|value| {
                let (start, end) = value.split_once('-')?;
                Some((start.parse::<usize>().ok()?, end.parse::<usize>().ok()?))
            });

        if method == "HEAD" {
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(response.as_bytes())?;
            return Ok(());
        }

        match range {
            Some((start, end)) => {
                let end = end.min(body.len().saturating_sub(1));
                let slice = &body[start..=end];
                let response = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{end}/{}\r\nConnection: close\r\n\r\n",
                    slice.len(),
                    body.len()
                );
                stream.write_all(response.as_bytes())?;
                stream.write_all(slice)?;
            }
            None => {
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(response.as_bytes())?;
                stream.write_all(body)?;
            }
        }
        Ok(())
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nexus-dl-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    fn manager() -> HttpDownloads {
        let client = Arc::new(crate::hyper_client::HyperClient::new().expect("client"));
        HttpDownloads::new(client)
    }

    fn wait_done(manager: &HttpDownloads, id: DownloadId) -> DownloadState {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let state = manager.progress(id).expect("progress").state;
            if matches!(
                state,
                DownloadState::Completed
                    | DownloadState::Failed(_)
                    | DownloadState::Paused
                    | DownloadState::Cancelled
            ) {
                return state;
            }
            if std::time::Instant::now() > deadline {
                return state;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }

    #[test]
    fn downloads_a_file_in_segments() {
        static BODY: &[u8] = &[7_u8; 200_000];
        let addr = range_server(BODY);
        let dir = scratch("segments");
        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/blob.bin")).expect("url"),
                destination: dir.join("blob.bin"),
                segments: 4,
                expected_sha256: None,
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        let state = wait_done(&manager, id);
        assert_eq!(state, DownloadState::Completed, "{state:?}");
        let written = std::fs::read(dir.join("blob.bin")).expect("read");
        assert_eq!(written.len(), BODY.len());
        assert_eq!(written, BODY);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verifies_the_digest_before_moving_the_file() {
        static BODY: &[u8] = b"checksum me";
        let digest: [u8; 32] = Sha256::digest(BODY).into();
        let addr = range_server(BODY);
        let dir = scratch("digest");
        let manager = manager();

        let good = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/ok.txt")).expect("url"),
                destination: dir.join("ok.txt"),
                segments: 1,
                expected_sha256: Some(digest),
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        assert_eq!(wait_done(&manager, good), DownloadState::Completed);

        let bad = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/bad.txt")).expect("url"),
                destination: dir.join("bad.txt"),
                segments: 1,
                expected_sha256: Some([0_u8; 32]),
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        let state = wait_done(&manager, bad);
        assert!(matches!(state, DownloadState::Failed(_)), "{state:?}");
        assert!(!dir.join("bad.txt").exists(), "a bad digest must not land");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resumes_from_the_partial_file() {
        static BODY: &[u8] = &[3_u8; 120_000];
        let addr = range_server(BODY);
        let dir = scratch("resume");
        let destination = dir.join("resume.bin");
        // Pretend the first 40 000 bytes already arrived.
        std::fs::write(
            destination.with_file_name("resume.bin.part"),
            &BODY[..40_000],
        )
        .expect("seed partial");

        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/resume.bin")).expect("url"),
                destination: destination.clone(),
                segments: 1,
                expected_sha256: None,
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        assert_eq!(wait_done(&manager, id), DownloadState::Completed);
        let written = std::fs::read(&destination).expect("read");
        assert_eq!(written.len(), BODY.len());
        assert_eq!(written, BODY);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancel_removes_the_partial_file() {
        static BODY: &[u8] = &[1_u8; 400_000];
        let addr = range_server(BODY);
        let dir = scratch("cancel");
        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/cancel.bin")).expect("url"),
                destination: dir.join("cancel.bin"),
                segments: 4,
                expected_sha256: None,
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        manager.cancel(id).expect("cancel");
        assert_eq!(
            manager.progress(id).expect("progress").state,
            DownloadState::Cancelled
        );
        assert!(!dir.join("cancel.bin").exists());
        assert!(!dir.join("cancel.bin.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pause_mid_transfer_keeps_partial_data_and_resume_finishes() {
        static BODY: &[u8] = &[9_u8; 640_000];
        let addr = range_server(BODY);
        let dir = scratch("pause");
        let destination = dir.join("slow.bin");
        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/slow.bin")).expect("url"),
                destination: destination.clone(),
                segments: 1,
                expected_sha256: None,
                referrer: None,
                // 640 KB at 320 KB/s: the bucket starts with one second of
                // burst (320 KB), the rest is paced in 16 KB slices.
                limit_bps: Some(320 * 1024),
            })
            .expect("enqueue");
        std::thread::sleep(std::time::Duration::from_millis(200));
        manager.pause(id).expect("pause");
        let state = wait_done(&manager, id);
        assert_eq!(state, DownloadState::Paused, "{state:?}");
        let partial = manager.progress(id).expect("progress");
        assert!(
            partial.downloaded > 0 && partial.downloaded < BODY.len() as u64,
            "expected partial progress, got {partial:?}"
        );

        manager.resume(id).expect("resume");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let state = manager.progress(id).expect("progress").state;
            if state == DownloadState::Completed {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "resume did not finish: {state:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let written = std::fs::read(&destination).expect("read");
        assert_eq!(written.len(), BODY.len());
        assert_eq!(written, BODY);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cancelling_a_finished_download_is_refused() {
        static BODY: &[u8] = b"done";
        let addr = range_server(BODY);
        let dir = scratch("cancel-done");
        let destination = dir.join("done.txt");
        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/done.txt")).expect("url"),
                destination: destination.clone(),
                segments: 1,
                expected_sha256: None,
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        assert_eq!(wait_done(&manager, id), DownloadState::Completed);
        assert!(matches!(
            manager.cancel(id),
            Err(NetError::InvalidTransition { .. })
        ));
        assert!(destination.exists(), "a completed file must survive");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_http_urls_are_accepted() {
        let manager = manager();
        let result = manager.enqueue(DownloadSpec {
            url: url::Url::parse("ftp://example.com/a").expect("url"),
            destination: PathBuf::from("/tmp/a"),
            segments: 1,
            expected_sha256: None,
            referrer: None,
            limit_bps: None,
        });
        assert!(matches!(result, Err(NetError::InvalidUrl(_))));
    }

    #[test]
    fn pausing_a_finished_download_is_an_invalid_transition() {
        static BODY: &[u8] = b"tiny";
        let addr = range_server(BODY);
        let dir = scratch("transition");
        let manager = manager();
        let id = manager
            .enqueue(DownloadSpec {
                url: url::Url::parse(&format!("http://{addr}/tiny.txt")).expect("url"),
                destination: dir.join("tiny.txt"),
                segments: 1,
                expected_sha256: None,
                referrer: None,
                limit_bps: None,
            })
            .expect("enqueue");
        assert_eq!(wait_done(&manager, id), DownloadState::Completed);
        assert!(matches!(
            manager.resume(id),
            Err(NetError::InvalidTransition { .. })
        ));
        assert!(matches!(
            manager.pause(id),
            Err(NetError::InvalidTransition { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
