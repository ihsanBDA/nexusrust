//! Download manager: parallel range segments, pause/resume, checksum, restart.
//!
//! A download is split into up to `segments` contiguous byte ranges. One worker
//! thread per range fetches it in 128 KiB requests and writes 16 KiB slices at
//! its own offset, so progress is smooth, the bandwidth limiter applies per
//! slice, and a pause is honoured within a fraction of a second.
//!
//! The plan (ranges, per-range next offset) is persisted next to the profile as
//! JSON after every chunk. A download interrupted by a pause **or by closing
//! the browser** comes back as Paused after a restart and continues from the
//! recorded offsets: the `.part` file holds a byte-for-byte prefix of every
//! range already fetched.
//!
//! SHA-256 is verified before the `.part` file is renamed into place.

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use nexus_core::DownloadId;
use serde::{Deserialize, Serialize};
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
/// Marker carried through the error type for "stopped on purpose".
const PAUSED: &str = "paused";

/// One contiguous piece of the file: `[start, end]` inclusive and the next byte
/// that still has to be fetched.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Segment {
    start: u64,
    end: u64,
    next: u64,
}

impl Segment {
    fn done(&self) -> bool {
        self.next > self.end
    }
}

#[derive(Debug, Default, Clone)]
struct Plan {
    /// Whether the server honours byte ranges.
    ranges: bool,
    /// Empty while the total size is unknown.
    segments: Vec<Segment>,
}

/// Shared state for one download, readable while its workers run.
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
    plan: Mutex<Plan>,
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

    fn segments_done(&self) -> bool {
        let plan = self
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !plan.segments.is_empty() && plan.segments.iter().all(Segment::done)
    }
}

/// Persisted form of an unfinished download.
#[derive(Debug, Serialize, Deserialize)]
struct StoredDownload {
    id: u64,
    url: String,
    destination: PathBuf,
    segments: u8,
    sha256: Option<String>,
    referrer: Option<String>,
    limit_bps: Option<u64>,
    total: u64,
    ranges: bool,
    plan: Vec<Segment>,
}

type SharedEntries = Arc<Mutex<BTreeMap<u64, Arc<Entry>>>>;

/// Download manager on top of an [`HttpClient`].
pub struct HttpDownloads {
    client: Arc<dyn HttpClient>,
    next_id: Arc<AtomicU64>,
    entries: SharedEntries,
    /// JSON file with unfinished downloads; `None` keeps state in memory only.
    state_path: Option<PathBuf>,
    save_lock: Arc<Mutex<()>>,
}

impl std::fmt::Debug for HttpDownloads {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpDownloads")
            .field("known", &self.entries().len())
            .field("state_path", &self.state_path)
            .finish_non_exhaustive()
    }
}

impl HttpDownloads {
    /// Builds a manager around a client; state lives in memory only.
    #[must_use]
    pub fn new(client: Arc<dyn HttpClient>) -> Self {
        Self {
            client,
            next_id: Arc::new(AtomicU64::new(1)),
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            state_path: None,
            save_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Builds a manager that remembers unfinished downloads in `state_path`
    /// across restarts. Restored downloads come back as Paused.
    pub fn open(client: Arc<dyn HttpClient>, state_path: impl Into<PathBuf>) -> Self {
        let path = state_path.into();
        let manager = Self {
            client,
            next_id: Arc::new(AtomicU64::new(1)),
            entries: Arc::new(Mutex::new(BTreeMap::new())),
            state_path: Some(path.clone()),
            save_lock: Arc::new(Mutex::new(())),
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(_) => return manager,
        };
        let stored: Vec<StoredDownload> = serde_json::from_str(&text).unwrap_or_default();
        let mut highest = 0_u64;
        for item in stored {
            let Ok(url) = url::Url::parse(&item.url) else {
                continue;
            };
            let total = item.total;
            let part = part_path(&item.destination);
            let part_len = std::fs::metadata(&part).map_or(0, |meta| meta.len());
            // A segment cannot claim bytes the partial file does not hold.
            let mut plan = item.plan;
            for segment in &mut plan {
                if segment.next > part_len + 1 {
                    segment.next = segment.start.min(part_len);
                }
            }
            let downloaded: u64 = plan.iter().map(|s| s.next.saturating_sub(s.start)).sum();
            let entry = Arc::new(Entry {
                id: DownloadId::new(item.id),
                spec: DownloadSpec {
                    url,
                    destination: item.destination,
                    segments: item.segments,
                    expected_sha256: item.sha256.as_deref().and_then(parse_hex32),
                    referrer: item
                        .referrer
                        .as_deref()
                        .and_then(|raw| url::Url::parse(raw).ok()),
                    limit_bps: item.limit_bps,
                },
                state: Mutex::new(DownloadState::Paused),
                downloaded: AtomicU64::new(downloaded),
                total: AtomicU64::new(total),
                speed: AtomicU64::new(0),
                active: AtomicU8::new(0),
                pause: AtomicBool::new(true),
                cancel: AtomicBool::new(false),
                plan: Mutex::new(Plan {
                    ranges: item.ranges,
                    segments: plan,
                }),
            });
            highest = highest.max(item.id);
            manager.entries().insert(item.id, entry);
        }
        manager.next_id.store(highest + 1, Ordering::Relaxed);
        manager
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

    fn save(&self) {
        save_state(&self.entries, self.state_path.as_deref(), &self.save_lock);
    }
}

/// Writes every unfinished download to the state file, atomically.
fn save_state(entries: &SharedEntries, state_path: Option<&Path>, save_lock: &Mutex<()>) {
    let Some(path) = state_path else { return };
    let _guard = save_lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut stored = Vec::new();
    for entry in entries
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .values()
    {
        if !matches!(
            entry.state(),
            DownloadState::Queued | DownloadState::Running | DownloadState::Paused
        ) {
            continue;
        }
        let plan = entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if plan.segments.is_empty() {
            continue;
        }
        stored.push(StoredDownload {
            id: entry.id.get(),
            url: entry.spec.url.to_string(),
            destination: entry.spec.destination.clone(),
            segments: entry.spec.segments,
            sha256: entry.spec.expected_sha256.map(|digest| hex(&digest)),
            referrer: entry.spec.referrer.as_ref().map(url::Url::to_string),
            limit_bps: entry.spec.limit_bps,
            total: entry.total.load(Ordering::Relaxed),
            ranges: plan.ranges,
            plan: plan.segments,
        });
    }
    let json = serde_json::to_string(&stored).unwrap_or_else(|_| "[]".to_owned());
    if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        let _ = std::fs::create_dir_all(parent);
    }
    let temporary = path.with_extension("json.tmp");
    if std::fs::write(&temporary, json).is_ok() {
        let _ = std::fs::rename(&temporary, path);
    }
}

fn start_worker(
    client: Arc<dyn HttpClient>,
    entries: SharedEntries,
    state_path: Option<PathBuf>,
    save_lock: Arc<Mutex<()>>,
    entry: Arc<Entry>,
) -> Result<(), NetError> {
    std::thread::Builder::new()
        .name("nexus-download".to_owned())
        .spawn(move || run(client, entries, state_path, save_lock, entry))
        .map(|_| ())
        .map_err(|err| NetError::Transport(format!("cannot start a download worker: {err}")))
}

/// The download worker: probes the size, prepares the plan, runs one thread per
/// segment and finalises when every segment is done.
fn run(
    client: Arc<dyn HttpClient>,
    entries: SharedEntries,
    state_path: Option<PathBuf>,
    save_lock: Arc<Mutex<()>>,
    entry: Arc<Entry>,
) {
    // A pause requested while the entry was still Queued must not be lost by
    // the worker starting: resume() already clears the flag before spawning.
    if entry.state() == DownloadState::Paused {
        return;
    }
    entry.set_state(DownloadState::Running);
    let result = transfer(&client, &entry, &entries, state_path.as_deref(), &save_lock);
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
    save_state(&entries, state_path.as_deref(), &save_lock);
}

fn transfer(
    client: &Arc<dyn HttpClient>,
    entry: &Arc<Entry>,
    entries: &SharedEntries,
    state_path: Option<&Path>,
    save_lock: &Arc<Mutex<()>>,
) -> Result<(), NetError> {
    let spec = &entry.spec;
    let part = part_path(&spec.destination);
    if let Some(parent) = part.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|err| NetError::Io(format!("cannot create {}: {err}", parent.display())))?;
    }

    // Build or reuse the plan.
    let needs_plan = entry
        .plan
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .segments
        .is_empty();
    if needs_plan {
        let (total, ranges) = match probe(client.as_ref(), spec)? {
            Probe::Sized { total, ranges } => {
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
        if total > 0 {
            entry.total.store(total, Ordering::Relaxed);
            let segments_wanted = if ranges {
                u64::from(spec.segments.clamp(1, 16)).min(total.div_ceil(CHUNK_BYTES).max(1))
            } else {
                1
            };
            let base = total / segments_wanted;
            let extra = total % segments_wanted;
            let mut plan = Vec::new();
            let mut start = 0_u64;
            for index in 0..segments_wanted {
                let len = base + u64::from(index < extra);
                plan.push(Segment {
                    start,
                    end: start + len - 1,
                    next: start,
                });
                start += len;
            }
            *entry
                .plan
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Plan {
                ranges,
                segments: plan,
            };
        }
    }

    let plan = entry
        .plan
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();

    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(&part)
        .map_err(|err| NetError::Io(format!("cannot open {}: {err}", part.display())))?;

    if plan.segments.is_empty() {
        // Unknown size: one stream, not resumable, restarted from zero.
        file.set_len(0)
            .map_err(|err| NetError::Io(format!("cannot truncate the partial file: {err}")))?;
        let response = fetch(client.as_ref(), spec, None)?;
        if !response.is_success() {
            return Err(NetError::Http {
                url: spec.url.to_string(),
                status: response.status,
            });
        }
        let limiter = limiter_for(spec)?;
        let mut offset = 0_u64;
        let mut bytes_this_run = 0_u64;
        let started = std::time::Instant::now();
        let mut file = file;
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
        file.flush()
            .map_err(|err| NetError::Io(format!("cannot flush: {err}")))?;
        drop(file);
        verify_and_place(spec, &part)?;
        entry.speed.store(0, Ordering::Relaxed);
        return Ok(());
    }

    // A segment that has already fetched bytes must find them in the file.
    let required = plan
        .segments
        .iter()
        .filter(|segment| segment.next > segment.start)
        .map(|segment| segment.next)
        .max()
        .unwrap_or(0);
    let current_len = file.metadata().map_or(0, |meta| meta.len());
    if current_len < required {
        return Err(NetError::Io(format!(
            "{} is shorter than the recorded progress",
            part.display()
        )));
    }
    if !plan.ranges {
        // Without range support only a single segment, starting at zero, is valid.
        file.set_len(0)
            .map_err(|err| NetError::Io(format!("cannot truncate the partial file: {err}")))?;
        let mut fixed = plan.clone();
        fixed.segments = vec![Segment {
            start: 0,
            end: plan.segments[0].end,
            next: 0,
        }];
        *entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = fixed;
    }
    let downloaded: u64 = plan
        .segments
        .iter()
        .map(|s| s.next.saturating_sub(s.start))
        .sum();
    entry.downloaded.store(downloaded, Ordering::Relaxed);
    if entry.segments_done() {
        drop(file);
        verify_and_place(spec, &part)?;
        return Ok(());
    }
    save_state(entries, state_path, save_lock);

    let file = Arc::new(Mutex::new(file));
    let shared = Arc::new(SharedRun {
        client: Arc::clone(client),
        entry: Arc::clone(entry),
        file: Arc::clone(&file),
        entries: Arc::clone(entries),
        state_path: state_path.map(Path::to_path_buf),
        save_lock: Arc::clone(save_lock),
        limiter: limiter_for(spec)?,
        bytes_this_run: AtomicU64::new(0),
        started: std::time::Instant::now(),
        failure: Mutex::new(None),
        stopped: AtomicBool::new(false),
    });

    let segment_count = plan.segments.len();
    let threads = segment_count.clamp(1, 16);
    let mut handles = Vec::new();
    for worker in 0..threads {
        let shared = Arc::clone(&shared);
        let handle = std::thread::Builder::new()
            .name("nexus-segment".to_owned())
            .spawn(move || {
                shared.entry.active.fetch_add(1, Ordering::Relaxed);
                shared.worker(worker, threads);
                shared.entry.active.fetch_sub(1, Ordering::Relaxed);
            })
            .map_err(|err| NetError::Transport(format!("cannot start a segment worker: {err}")))?;
        handles.push(handle);
    }
    for handle in handles {
        let _ = handle.join();
    }

    let failure = shared
        .failure
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    if let Some(err) = failure {
        return Err(err);
    }
    if entry.pause.load(Ordering::Relaxed) {
        return Err(NetError::Transport(PAUSED.to_owned()));
    }
    if !entry.segments_done() {
        return Err(NetError::Transport(
            "download ended before every segment was complete".to_owned(),
        ));
    }
    file.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .flush()
        .map_err(|err| NetError::Io(format!("cannot flush: {err}")))?;
    drop(file);
    verify_and_place(spec, &part)?;
    entry.speed.store(0, Ordering::Relaxed);
    Ok(())
}

/// Everything the segment threads share.
struct SharedRun {
    client: Arc<dyn HttpClient>,
    entry: Arc<Entry>,
    file: Arc<Mutex<std::fs::File>>,
    entries: SharedEntries,
    state_path: Option<PathBuf>,
    save_lock: Arc<Mutex<()>>,
    limiter: Option<TokenBucket>,
    bytes_this_run: AtomicU64,
    started: std::time::Instant,
    failure: Mutex<Option<NetError>>,
    stopped: AtomicBool,
}

impl SharedRun {
    fn worker(&self, worker: usize, workers: usize) {
        let segment_count = self
            .entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .segments
            .len();
        // Segment `i` belongs to worker `i % workers`.
        let mut index = worker;
        while index < segment_count {
            if let Err(err) = self.run_segment(index) {
                let mut failure = self
                    .failure
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if failure.is_none() {
                    *failure = Some(err);
                }
                self.stopped.store(true, Ordering::Relaxed);
                return;
            }
            index += workers;
        }
    }

    fn run_segment(&self, index: usize) -> Result<(), NetError> {
        loop {
            if self.stopped.load(Ordering::Relaxed) {
                return Ok(());
            }
            if self.entry.cancel.load(Ordering::Relaxed) {
                return Err(NetError::Transport("cancelled".to_owned()));
            }
            if self.entry.pause.load(Ordering::Relaxed) {
                return Err(NetError::Transport(PAUSED.to_owned()));
            }
            let Some(segment) = self.segment(index) else {
                return Ok(());
            };
            if segment.next > segment.end {
                return Ok(());
            }
            let end = (segment.next + CHUNK_BYTES - 1).min(segment.end);
            let asked = if self.ranges() {
                Some((segment.next, end))
            } else {
                None
            };
            let response = fetch(self.client.as_ref(), &self.entry.spec, asked)?;
            let chunk = match response.status {
                206 => response.body,
                200 if asked.is_some() => {
                    // The server ignored the range: only safe when this is the
                    // single, whole-file segment.
                    let single = self
                        .entry
                        .plan
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner)
                        .segments
                        .len()
                        == 1;
                    if !single {
                        return Err(NetError::RangeUnsupported(
                            "the server ignored a range request mid-flight".to_owned(),
                        ));
                    }
                    self.reset_plan_to_zero();
                    response.body
                }
                200 => response.body,
                status => {
                    return Err(NetError::Http {
                        url: self.entry.spec.url.to_string(),
                        status,
                    });
                }
            };
            if chunk.is_empty() {
                return Err(NetError::Transport(
                    "the server sent an empty body".to_owned(),
                ));
            }

            // Write slice by slice: limiter, pause/cancel and progress per slice.
            let mut cursor = segment.next;
            for slice in chunk.chunks(SLICE_BYTES) {
                if self.stopped.load(Ordering::Relaxed) {
                    return Ok(());
                }
                if self.entry.cancel.load(Ordering::Relaxed) {
                    return Err(NetError::Transport("cancelled".to_owned()));
                }
                if self.entry.pause.load(Ordering::Relaxed) {
                    return Err(NetError::Transport(PAUSED.to_owned()));
                }
                if let Some(limiter) = &self.limiter {
                    wait_for(limiter, slice.len() as u64);
                }
                {
                    let mut file = self
                        .file
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    file.seek(SeekFrom::Start(cursor))
                        .map_err(|err| NetError::Io(format!("cannot seek: {err}")))?;
                    file.write_all(slice)
                        .map_err(|err| NetError::Io(format!("cannot write: {err}")))?;
                }
                cursor += slice.len() as u64;
                self.advance_segment(index, cursor);
                let bytes = self
                    .bytes_this_run
                    .fetch_add(slice.len() as u64, Ordering::Relaxed)
                    + slice.len() as u64;
                self.entry
                    .downloaded
                    .fetch_add(slice.len() as u64, Ordering::Relaxed);
                self.entry
                    .speed
                    .store(bytes_per_second(bytes, self.started), Ordering::Relaxed);
            }
            // One save per chunk keeps the state file fresh without turning a
            // fast local download into a write storm.
            save_state(&self.entries, self.state_path.as_deref(), &self.save_lock);
        }
    }

    fn ranges(&self) -> bool {
        self.entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .ranges
    }

    fn segment(&self, index: usize) -> Option<Segment> {
        self.entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .segments
            .get(index)
            .copied()
    }

    fn advance_segment(&self, index: usize, cursor: u64) {
        if let Some(segment) = self
            .entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .segments
            .get_mut(index)
        {
            segment.next = cursor;
        }
    }

    fn reset_plan_to_zero(&self) {
        let mut plan = self
            .entry
            .plan
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(segment) = plan.segments.first_mut() {
            segment.next = 0;
        }
    }
}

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

fn limiter_for(spec: &DownloadSpec) -> Result<Option<TokenBucket>, NetError> {
    spec.limit_bps
        .map_or(Ok(None), |bps| TokenBucket::new(bps, now_ms()).map(Some))
}

fn verify_and_place(spec: &DownloadSpec, part: &Path) -> Result<(), NetError> {
    if let Some(expected) = spec.expected_sha256 {
        let actual = sha256_file(part)?;
        if actual != expected {
            return Err(NetError::Checksum {
                expected: hex(&expected),
                actual: hex(&actual),
            });
        }
    }
    std::fs::rename(part, &spec.destination).map_err(|err| {
        NetError::Io(format!(
            "cannot move {} to {}: {err}",
            part.display(),
            spec.destination.display()
        ))
    })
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

fn part_path(destination: &Path) -> PathBuf {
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
            Some(wait_ms) => {
                std::thread::sleep(std::time::Duration::from_millis(wait_ms.min(200)));
            }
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

fn sha256_file(path: &Path) -> Result<[u8; 32], NetError> {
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

fn parse_hex32(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0_u8; 32];
    for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
        out[index] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?;
    }
    Some(out)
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
            plan: Mutex::new(Plan::default()),
        });
        self.entries().insert(id.get(), Arc::clone(&entry));
        if let Err(err) = start_worker(
            Arc::clone(&self.client),
            Arc::clone(&self.entries),
            self.state_path.clone(),
            Arc::clone(&self.save_lock),
            entry,
        ) {
            self.entries().remove(&id.get());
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
        start_worker(
            Arc::clone(&self.client),
            Arc::clone(&self.entries),
            self.state_path.clone(),
            Arc::clone(&self.save_lock),
            entry,
        )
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
        self.save();
        Ok(())
    }

    fn progress(&self, id: DownloadId) -> Result<DownloadProgress, NetError> {
        Ok(self.lookup(id)?.progress())
    }

    fn list(&self) -> Vec<DownloadProgress> {
        self.entries()
            .values()
            .rev()
            .map(|entry| entry.progress())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::{Ipv4Addr, TcpListener, TcpStream};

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
                let lower = line.trim_end().to_ascii_lowercase();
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

    fn client() -> Arc<dyn HttpClient> {
        Arc::new(crate::hyper_client::HyperClient::new().expect("client"))
    }

    fn manager() -> HttpDownloads {
        HttpDownloads::new(client())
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

    fn wait_state(manager: &HttpDownloads, id: DownloadId, wanted: DownloadState) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if manager.progress(id).expect("progress").state == wanted {
                return true;
            }
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }

    #[test]
    fn downloads_a_file_in_parallel_segments() {
        static BODY: &[u8] = &[7_u8; 600_000];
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
        assert!(
            wait_state(&manager, id, DownloadState::Completed),
            "resume did not finish"
        );
        let written = std::fs::read(&destination).expect("read");
        assert_eq!(written.len(), BODY.len());
        assert_eq!(written, BODY);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_paused_download_survives_a_manager_restart() {
        static BODY: &[u8] = &[5_u8; 1_100_000];
        let addr = range_server(BODY);
        let dir = scratch("restart");
        let state_file = dir.join("downloads.json");
        let destination = dir.join("big.bin");
        let id = {
            let manager = HttpDownloads::open(client(), &state_file);
            let id = manager
                .enqueue(DownloadSpec {
                    url: url::Url::parse(&format!("http://{addr}/big.bin")).expect("url"),
                    destination: destination.clone(),
                    segments: 4,
                    expected_sha256: None,
                    referrer: None,
                    limit_bps: Some(512 * 1024),
                })
                .expect("enqueue");
            std::thread::sleep(std::time::Duration::from_millis(250));
            manager.pause(id).expect("pause");
            assert_eq!(wait_done(&manager, id), DownloadState::Paused);
            id
        };
        assert!(state_file.exists(), "state file should have been written");

        // A fresh manager, as if the browser had been closed and reopened.
        let reopened = HttpDownloads::open(client(), &state_file);
        let listed = reopened.list();
        assert_eq!(listed.len(), 1, "unfinished download should be restored");
        assert_eq!(listed[0].state, DownloadState::Paused);
        assert_eq!(listed[0].id, id);
        assert!(listed[0].downloaded > 0);

        reopened.resume(id).expect("resume after restart");
        assert!(
            wait_state(&reopened, id, DownloadState::Completed),
            "restarted download did not finish"
        );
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
