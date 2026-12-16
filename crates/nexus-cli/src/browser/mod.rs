//! The window shell: egui chrome around one `wry` view per visible pane.
//!
//! Layout of a frame:
//!
//! 1. Drain engine callbacks queued since the last frame.
//! 2. Draw the tab strip, toolbar, find bar and status bar.
//! 3. Reserve a rect per pane with [`egui::EmbeddedView`].
//! 4. `output_hook` moves each platform view to the rect egui reported.
//!
//! Nothing draws the page itself: `wry` owns those pixels.

mod host;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;
use nexus_core::{Config, ContainerId, ProfileId, Tab, TabId, TabLayout, TabManager, TabState};
use nexus_engine::{
    EngineError, FindOptions, LoadEvent, ViewBounds, ViewSpec, WebViewBackend, WebViewFactory,
    WryFactory,
};
use nexus_net::{
    AdblockFilter, DownloadManager, DownloadSpec, DownloadState, FilterEngine, FilteringProxy,
    HttpDownloads, HttpsDecision, HttpsOnly, HyperClient, ProxyOptions, load_dir, load_starter,
};
use nexus_privacy::{
    Container, ContainerStore, DefaultFingerprintPolicy, FingerprintPolicy, partition_key,
};
use nexus_storage::{
    Bookmark, BookmarkKind, BookmarkStore, Credential, CredentialSummary, EncryptedVault,
    HistoryQuery, HistoryStore, JsonContainerStore, NewBookmark, NewVisit, PasswordVault,
    RedbBookmarkStore, RedbHistoryStore, RedbSessionStore, SecretString, Session, SessionStore,
    SessionTab, Visit,
};
use nexus_ui::{
    OmniboxCommand, OmniboxInput, ShellAction, SplitAxis, SplitLayout, Suggestion, SuggestionKind,
    parse_omnibox, rank_suggestions,
};
use url::Url;

use host::{HostBridge, HostEvent};

/// Default search engine. One of the open decisions in `ARCHITECTURE.md`;
/// DuckDuckGo is the least surprising default until the user picks.
const SEARCH_PREFIX: &str = "https://duckduckgo.com/?q=";

/// Gap between panes, in points.
const PANE_GAP: f32 = 1.0;

/// Profile used by every tab until profiles get their own UI (Phase 2).
const DEFAULT_PROFILE: ProfileId = ProfileId::new(1);
/// Container used by every tab until containers get their own UI (Phase 2).
const DEFAULT_CONTAINER: ContainerId = ContainerId::new(1);
/// Container id for private tabs; only its distinctness matters.
const PRIVATE_CONTAINER: ContainerId = ContainerId::new(0);

/// Starts the window. Returns once the window is closed or creation failed.
pub fn run(config: Config, data_dir: PathBuf, start_url: Option<Url>) -> Result<(), String> {
    // wry builds every Linux view inside a GTK window, so GTK must be up
    // before the first view exists. On Windows and macOS the platform view is
    // a plain child window and needs no toolkit initialisation.
    #[cfg(target_os = "linux")]
    gtk::init().map_err(|err| format!("cannot initialise GTK: {err}"))?;

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("NexusRust")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([640.0, 400.0]),
        ..Default::default()
    };

    eframe::run_native(
        "NexusRust",
        options,
        Box::new(move |cc| {
            let browser = Browser::new(cc, config, &data_dir, start_url.clone())?;
            Ok(Box::new(browser))
        }),
    )
    .map_err(|err| err.to_string())
}

struct Browser {
    config: Config,
    host: Arc<HostBridge>,
    factory: WryFactory<eframe::EmbeddedViews>,
    sessions: RedbSessionStore,
    profile: ProfileId,
    tabs: TabManager,
    /// Views that exist. A tab gets one the first time it is shown and keeps it
    /// until it is closed, so switching back is instant.
    views: HashMap<TabId, Box<dyn WebViewBackend>>,
    /// Tabs currently painted in the viewport, left to right.
    panes: Vec<TabId>,
    /// Divider ratios, `None` for a single pane.
    split: Option<SplitLayout>,
    private_tabs: HashSet<TabId>,
    loading: HashSet<TabId>,
    omnibox: String,
    suggestions: Vec<Suggestion>,
    omnibox_rect: egui::Rect,
    focus_omnibox: bool,
    find_open: bool,
    find_query: String,
    find_matches: Option<u32>,
    /// Shared with the proxy thread.
    filter: Arc<AdblockFilter>,
    /// Filtering proxy, `None` when the bind failed: views then go direct and
    /// the status bar says so.
    proxy: Option<FilteringProxy>,
    proxy_url: Option<Url>,
    /// Why filtering is not active, if it is not.
    filter_problem: Option<String>,
    container_store: JsonContainerStore,
    containers: Vec<Container>,
    history: RedbHistoryStore,
    /// Recent visits, loaded when the history panel opens.
    history_rows: Vec<Visit>,
    history_open: bool,
    bookmarks: RedbBookmarkStore,
    bookmark_rows: Vec<Bookmark>,
    bookmarks_open: bool,
    vault: EncryptedVault,
    vault_rows: Vec<CredentialSummary>,
    vault_open: bool,
    /// Master password being typed. Cleared as soon as it is used.
    vault_master: String,
    vault_username: String,
    vault_password: String,
    vault_save_open: bool,
    downloads: Arc<HttpDownloads>,
    download_dir: PathBuf,
    profile_dir: PathBuf,
    downloads_open: bool,
    /// The container switcher is a panel, toggled by the toolbar.
    containers_open: bool,
    /// Last time the sleeper looked for idle tabs.
    last_sleep_check_ms: u64,
    status: String,
}

impl Browser {
    fn new(
        cc: &eframe::CreationContext<'_>,
        config: Config,
        data_dir: &Path,
        start_url: Option<Url>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());

        let host = Arc::new(HostBridge::new(cc.egui_ctx.clone()));
        let factory = WryFactory::new(
            std::rc::Rc::new(cc.embedded_views().clone()),
            data_dir.join("engine"),
        );
        let sessions = RedbSessionStore::open(data_dir.join("session.redb"))?;
        let history = RedbHistoryStore::open(data_dir.join("history.redb"))?;
        let bookmarks = RedbBookmarkStore::open(data_dir.join("bookmarks.redb"))?;
        let vault = EncryptedVault::in_profile(data_dir);
        let download_client = Arc::new(
            HyperClient::new().map_err(|err| format!("cannot start the HTTP client: {err}"))?,
        );
        let downloads = Arc::new(HttpDownloads::open(
            download_client,
            data_dir.join("downloads.json"),
        ));
        let download_dir = config
            .downloads
            .directory
            .clone()
            .unwrap_or_else(|| data_dir.join("Downloads"));
        let tabs = TabManager::new(config.tabs.max_tabs)?;

        // Filtering: the starter list, then whatever lists the user dropped in
        // the profile. A failure never stops the browser from opening; it is
        // reported instead of silently pretending to filter.
        let mut adblock = AdblockFilter::new();
        let mut filter_problem = None;
        let mut container_problem = None;
        if let Err(err) = load_starter(&mut adblock) {
            filter_problem = Some(err.to_string());
        }
        if let Err(err) = load_dir(&data_dir.join("filters"), &mut adblock) {
            filter_problem = Some(err.to_string());
        }
        let filter = Arc::new(adblock);
        let container_store = JsonContainerStore::in_profile(data_dir);
        let containers = match container_store.list() {
            Ok(containers) => containers,
            Err(err) => {
                container_problem = Some(err.to_string());
                Vec::new()
            }
        };
        let (proxy, proxy_url, proxy_problem) = if config.privacy.adblock {
            match FilteringProxy::start_with(
                Arc::clone(&filter) as Arc<dyn FilterEngine>,
                ProxyOptions {
                    https_only: config.privacy.https_only,
                },
            ) {
                Ok(proxy) => match Url::parse(&proxy.url()) {
                    Ok(url) => (Some(proxy), Some(url), None),
                    Err(err) => (None, None, Some(err.to_string())),
                },
                Err(err) => (None, None, Some(err.to_string())),
            }
        } else {
            (None, None, None)
        };
        let filter_problem = filter_problem.or(proxy_problem);

        let mut browser = Self {
            config,
            host,
            factory,
            sessions,
            profile: DEFAULT_PROFILE,
            tabs,
            views: HashMap::new(),
            panes: Vec::new(),
            split: None,
            private_tabs: HashSet::new(),
            loading: HashSet::new(),
            omnibox: String::new(),
            suggestions: Vec::new(),
            omnibox_rect: egui::Rect::NOTHING,
            focus_omnibox: false,
            find_open: false,
            find_query: String::new(),
            find_matches: None,
            filter,
            proxy,
            proxy_url,
            filter_problem,
            container_store,
            containers,
            containers_open: false,
            last_sleep_check_ms: 0,
            history,
            history_rows: Vec::new(),
            history_open: false,
            bookmarks,
            bookmark_rows: Vec::new(),
            bookmarks_open: false,
            vault,
            vault_rows: Vec::new(),
            vault_open: false,
            vault_master: String::new(),
            vault_username: String::new(),
            vault_password: String::new(),
            vault_save_open: false,
            downloads,
            download_dir,
            profile_dir: data_dir.to_path_buf(),
            downloads_open: false,
            status: String::new(),
        };
        if let Some(problem) = container_problem {
            browser.status = problem;
        }

        if browser.config.tabs.restore_session {
            match browser.sessions.load() {
                Ok(Some(session)) => browser.restore(&session),
                Ok(None) => {}
                Err(err) => browser.status = format!("session not restored: {err}"),
            }
        }
        if browser.tabs.tabs().is_empty() {
            browser.open_tab(false, None);
        }
        if let Some(url) = start_url {
            browser.open_tab(false, Some(url));
        }
        Ok(browser)
    }

    // ---------------------------------------------------------------- tabs

    /// Opens a tab and makes it the only visible pane.
    fn open_tab(&mut self, private: bool, url: Option<Url>) {
        self.open_tab_in(DEFAULT_CONTAINER, private, url);
    }

    /// Opens a tab inside a container. Different containers get different
    /// partitions, so the same site can be signed in twice at once.
    fn open_tab_in(&mut self, container: ContainerId, private: bool, url: Option<Url>) {
        let container = if private {
            PRIVATE_CONTAINER
        } else {
            container
        };
        // A tab opened from the command line or a restored session follows the
        // same HTTPS-only rule as one typed into the omnibox.
        let url = match url.map(|url| self.prepare_url(url)) {
            None => None,
            Some(Ok(url)) => Some(url),
            Some(Err(message)) => {
                self.status = message;
                None
            }
        };
        match self.tabs.open(self.profile, container, url, now_ms()) {
            Ok(id) => {
                if private {
                    self.private_tabs.insert(id);
                }
                self.panes = vec![id];
                self.split = None;
                self.sync_omnibox();
                self.save_session();
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    /// Creates a container, persists it and opens a tab in it.
    fn new_container(&mut self) {
        const PALETTE: [&str; 8] = [
            "3b82f6", "ef4444", "22c55e", "eab308", "a855f7", "ec4899", "14b8a6", "f97316",
        ];
        let next_id = self
            .containers
            .iter()
            .map(|container| container.id.get())
            .max()
            .unwrap_or(1)
            .saturating_add(1);
        let color = PALETTE[self.containers.len() % PALETTE.len()];
        let name = format!("Container {next_id}");
        let container = match Container::new(ContainerId::new(next_id), &name, color, None) {
            Ok(container) => container,
            Err(err) => {
                self.status = err.to_string();
                return;
            }
        };
        if let Err(err) = self.container_store.upsert(&container) {
            self.status = err.to_string();
            return;
        }
        let id = container.id;
        self.containers.push(container);
        self.open_tab_in(id, false, None);
    }

    /// Records the tab's current page unless it is private. A failure is
    /// reported in the status bar: silently losing history is worse than a line
    /// of noise.
    fn record_visit(&mut self, tab: TabId) {
        if self.private_tabs.contains(&tab) {
            return;
        }
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else { return };
        // A new tab page is not a visit: only real pages belong in history.
        if !is_recordable(&url) {
            return;
        }
        let visit = NewVisit {
            url,
            title: entry.title.clone(),
            visited_ms: now_ms(),
            profile: self.profile,
            container: entry.container,
            private: false,
        };
        if let Err(err) = self.history.record(visit) {
            self.status = err.to_string();
            return;
        }
        if self.history_open {
            self.refresh_history();
        }
    }

    fn open_history(&mut self) {
        self.history_open = true;
        self.refresh_history();
    }

    fn refresh_history(&mut self) {
        let query = HistoryQuery {
            limit: 50,
            ..HistoryQuery::default()
        };
        match self.history.search(&query) {
            Ok(rows) => self.history_rows = rows,
            Err(err) => self.status = err.to_string(),
        }
    }

    fn history_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let mut chosen = None;
        let mut close = false;
        let mut clear = false;
        ui.horizontal(|ui| {
            ui.label(format!("History · {} visits", self.history_rows.len()));
            if ui.button("Clear").clicked() {
                clear = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .id_salt("nexus-history")
            .show(ui, |ui| {
                for visit in &self.history_rows {
                    let title = if visit.title.is_empty() {
                        visit.url.as_str()
                    } else {
                        visit.title.as_str()
                    };
                    let text = format!("{title}   {}", visit.url);
                    if ui.selectable_label(false, text).clicked() {
                        chosen = Some(visit.url.clone());
                    }
                }
            });
        if let Some(url) = chosen {
            if let Some(tab) = self.tabs.active() {
                actions.push(ShellAction::Navigate {
                    tab,
                    input: url.to_string(),
                });
            }
            self.history_open = false;
        }
        if clear {
            if let Err(err) = self.history.clear() {
                self.status = err.to_string();
            }
            self.refresh_history();
        }
        if close {
            self.history_open = false;
        }
    }

    // ----------------------------------------------------------- bookmarks

    /// Bookmarks the active page. Repeating it on the same URL is reported, not
    /// silently duplicated.
    fn bookmark_active(&mut self) {
        let Some(tab) = self.tabs.active() else {
            self.status = "no page to bookmark".to_owned();
            return;
        };
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else {
            self.status = "this tab has no page yet".to_owned();
            return;
        };
        let title = if entry.title.is_empty() {
            url.as_str().to_owned()
        } else {
            entry.title.clone()
        };
        if let Ok(existing) = self.bookmarks.search(url.as_str())
            && existing.iter().any(|bookmark| {
                matches!(&bookmark.kind, BookmarkKind::Link { url: saved } if *saved == url)
            })
        {
            self.status = "already bookmarked".to_owned();
            return;
        }
        let bookmark = NewBookmark {
            parent: None,
            kind: BookmarkKind::Link { url },
            title,
            tags: Vec::new(),
        };
        match self.bookmarks.create(bookmark) {
            Ok(_) => {
                self.status = "bookmarked".to_owned();
                if self.bookmarks_open {
                    self.refresh_bookmarks();
                }
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn open_bookmarks(&mut self) {
        self.bookmarks_open = true;
        self.refresh_bookmarks();
    }

    fn refresh_bookmarks(&mut self) {
        let mut rows = Vec::new();
        if let Ok(roots) = self.bookmarks.children(None) {
            for root in roots {
                if root.kind == BookmarkKind::Folder {
                    if let Ok(children) = self.bookmarks.children(Some(root.id)) {
                        rows.extend(children);
                    }
                } else {
                    rows.push(root);
                }
            }
        }
        self.bookmark_rows = rows;
    }

    fn bookmarks_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let mut chosen = None;
        let mut remove = None;
        let mut close = false;
        let mut add_current = false;
        ui.horizontal(|ui| {
            ui.label(format!("Bookmarks · {}", self.bookmark_rows.len()));
            if ui.button("Bookmark this page (Ctrl+D)").clicked() {
                add_current = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .id_salt("nexus-bookmarks")
            .show(ui, |ui| {
                for bookmark in &self.bookmark_rows {
                    let BookmarkKind::Link { url } = &bookmark.kind else {
                        continue;
                    };
                    ui.horizontal(|ui| {
                        let text = format!("{}   {url}", bookmark.title);
                        if ui.selectable_label(false, text).clicked() {
                            chosen = Some(url.clone());
                        }
                        if ui.small_button("x").clicked() {
                            remove = Some(bookmark.id);
                        }
                    });
                }
            });
        if let Some(url) = chosen {
            if let Some(tab) = self.tabs.active() {
                actions.push(ShellAction::Navigate {
                    tab,
                    input: url.to_string(),
                });
            }
            self.bookmarks_open = false;
        }
        if add_current {
            self.bookmark_active();
        }
        if let Some(id) = remove {
            if let Err(err) = self.bookmarks.delete(id) {
                self.status = err.to_string();
            }
            self.refresh_bookmarks();
        }
        if close {
            self.bookmarks_open = false;
        }
    }

    // --------------------------------------------------------------- vault

    /// Fills the login form for this page when the vault is unlocked and holds a
    /// credential for its origin. Nothing happens while the vault is locked: the
    /// user has not typed the master password, so we do not even look.
    fn autofill(&mut self, tab: TabId) {
        if !self.vault.is_unlocked() {
            return;
        }
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else { return };
        let Some(origin) = origin_of(&url) else {
            return;
        };
        let Ok(rows) = self.vault.list() else {
            return;
        };
        let Some(summary) = rows.iter().find(|summary| summary.origin == origin) else {
            return;
        };
        let Ok(credential) = self.vault.get(summary.id) else {
            return;
        };
        let script = fill_script(&credential.username, credential.password.expose());
        let mut result = Ok(());
        self.with_view(Some(tab), |view| {
            result = view.eval(&script);
        });
        if let Err(err) = result {
            self.status = err.to_string();
        }
    }

    // ---------------------------------------------------- reader and video

    /// Reader mode for the active page: a second run restores the page.
    fn toggle_reader(&mut self, tab: TabId) {
        let css = nexus_ui::reader_css(
            self.config.appearance.force_dark,
            false,
            self.reader_columns(),
        );
        let script = nexus_ui::reader_script(&css);
        let mut result = Ok(());
        self.with_view(Some(tab), |view| {
            result = view.eval(&script);
        });
        match result {
            Ok(()) => self.status = "reader mode toggled".to_owned(),
            Err(err) => self.status = err.to_string(),
        }
    }

    fn reader_columns(&self) -> u32 {
        // Roughly 90 characters at 20 px; matches the reader stylesheet.
        720
    }

    /// Moves the page's video into the platform picture-in-picture window.
    fn toggle_pip(&mut self, tab: TabId) {
        let script = nexus_ui::pip_script();
        let mut result = Ok(());
        self.with_view(Some(tab), |view| {
            result = view.eval(&script);
        });
        match result {
            Ok(()) => {
                self.status = "picture-in-picture requested; the platform decides".to_owned();
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    /// Toggles text-only mode. The stylesheet is an init script, so existing
    /// views are recreated: a script added after creation would not survive the
    /// next reload. Tabs keep their URLs; only the view is rebuilt.
    fn toggle_lite(&mut self) {
        self.config.lite_mode.enabled = !self.config.lite_mode.enabled;
        self.config.lite_mode.text_only = self.config.lite_mode.enabled;
        let tabs: Vec<TabId> = self.views.keys().copied().collect();
        for tab in tabs {
            if let Some(mut view) = self.views.remove(&tab)
                && let Err(err) = view.close()
            {
                self.status = err.to_string();
            }
        }
        self.status = format!(
            "lite mode: {}",
            if self.config.lite_mode.enabled {
                "on"
            } else {
                "off"
            }
        );
    }

    /// `:clear`: removes history and the saved session. Bookmarks, the vault and
    /// containers are user data, not browsing data, and stay.
    fn clear_browsing_data(&mut self) {
        let mut problems = Vec::new();
        if let Err(err) = self.history.clear() {
            problems.push(err.to_string());
        }
        if let Err(err) = self.sessions.clear() {
            problems.push(err.to_string());
        }
        self.history_rows.clear();
        if problems.is_empty() {
            self.status =
                "cleared history and session (bookmarks, vault, containers kept)".to_owned();
        } else {
            self.status = format!("clear failed: {}", problems.join("; "));
        }
    }

    // ----------------------------------------------------------- downloads

    /// Queues a download for the URL the page offered, named after the path.
    fn start_download(&mut self, tab: TabId, url: Url) {
        let file_name = url
            .path_segments()
            .and_then(|mut segments| segments.next_back())
            .filter(|name| !name.is_empty())
            .map_or_else(|| "download.bin".to_owned(), str::to_owned);
        let destination = self.download_dir.join(file_name);
        let referrer = self.tabs.get(tab).and_then(|entry| entry.url.clone());
        let limit_bps = match self.config.limits.download_kbps {
            0 => None,
            kbps => Some(u64::from(kbps) * 1024),
        };
        let spec = DownloadSpec {
            url: url.clone(),
            destination,
            segments: self.config.downloads.segments,
            expected_sha256: None,
            referrer,
            limit_bps,
        };
        match self.downloads.enqueue(spec) {
            Ok(id) => {
                self.status = format!("downloading {url} ({id})");
                self.downloads_open = true;
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn downloads_panel(&mut self, ui: &mut egui::Ui) {
        let rows = self.downloads.list();
        let mut action: Option<(DownloadIdAction, nexus_core::DownloadId)> = None;
        ui.horizontal(|ui| {
            ui.label(format!("Downloads · {}", rows.len()));
            if ui.button("Close").clicked() {
                self.downloads_open = false;
            }
        });
        egui::ScrollArea::vertical()
            .max_height(160.0)
            .id_salt("nexus-downloads")
            .show(ui, |ui| {
                for row in &rows {
                    ui.horizontal(|ui| {
                        let total = row.total.map_or_else(
                            || format!("{} KiB", row.downloaded / 1024),
                            |total| format!("{}/{} KiB", row.downloaded / 1024, total / 1024),
                        );
                        ui.label(format!("{:?} · {total} · {}/s", row.state, row.speed_bps));
                        let toggle = match row.state {
                            DownloadState::Running | DownloadState::Queued => {
                                Some(("Pause", DownloadIdAction::Pause))
                            }
                            DownloadState::Paused => Some(("Resume", DownloadIdAction::Resume)),
                            _ => None,
                        };
                        if let Some((label, what)) = toggle
                            && ui.small_button(label).clicked()
                        {
                            action = Some((what, row.id));
                        }
                        // Cancel deletes the file, so it is only offered while
                        // there is still a transfer to abandon. A finished entry
                        // previously showed Cancel and clicking it removed the
                        // downloaded file.
                        let active = matches!(
                            row.state,
                            DownloadState::Queued | DownloadState::Running | DownloadState::Paused
                        );
                        if active && ui.small_button("Cancel").clicked() {
                            action = Some((DownloadIdAction::Cancel, row.id));
                        }
                    });
                }
            });
        if let Some((what, id)) = action {
            let result = match what {
                DownloadIdAction::Pause => self.downloads.pause(id),
                DownloadIdAction::Resume => self.downloads.resume(id),
                DownloadIdAction::Cancel => self.downloads.cancel(id),
            };
            if let Err(err) = result {
                self.status = err.to_string();
            }
        }
    }

    fn open_vault(&mut self) {
        self.vault_open = true;
        self.refresh_vault();
    }

    fn refresh_vault(&mut self) {
        if !self.vault.is_unlocked() {
            self.vault_rows.clear();
            return;
        }
        match self.vault.list() {
            Ok(rows) => self.vault_rows = rows,
            Err(err) => self.status = err.to_string(),
        }
    }

    fn unlock_vault(&mut self) {
        let master = SecretString::new(std::mem::take(&mut self.vault_master));
        match self.vault.unlock(&master) {
            Ok(()) => {
                self.status = "vault unlocked".to_owned();
                self.refresh_vault();
            }
            Err(err) => {
                self.vault.lock();
                self.status = err.to_string();
            }
        }
    }

    /// Saves the login typed in the form for the active page's origin.
    fn save_credential(&mut self) {
        let Some(tab) = self.tabs.active() else {
            self.status = "no page to save".to_owned();
            return;
        };
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else {
            self.status = "this tab has no page yet".to_owned();
            return;
        };
        let mut origin = url.clone();
        origin.set_path("/");
        origin.set_query(None);
        origin.set_fragment(None);

        let credential = Credential {
            id: None,
            origin,
            username: self.vault_username.trim().to_owned(),
            password: SecretString::new(std::mem::take(&mut self.vault_password)),
            notes: None,
        };
        if credential.username.is_empty() || credential.password.is_empty() {
            self.status = "a login needs a user name and a password".to_owned();
            return;
        }
        match self.vault.put(&credential) {
            Ok(_) => {
                self.status = "login saved".to_owned();
                self.vault_username.clear();
                self.vault_save_open = false;
                self.refresh_vault();
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn vault_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Vault");
            if ui.button("Close").clicked() {
                self.vault_open = false;
            }
            if self.vault.is_unlocked() && ui.button("Lock").clicked() {
                self.vault.lock();
                self.vault_rows.clear();
                self.vault_save_open = false;
            }
        });

        if !self.vault.is_unlocked() {
            ui.horizontal(|ui| {
                ui.label("Master password:");
                let response =
                    ui.add(egui::TextEdit::singleline(&mut self.vault_master).password(true));
                let submitted =
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if submitted || ui.button("Unlock").clicked() {
                    self.unlock_vault();
                }
            });
            ui.label("The vault stays encrypted on disk; the master password is never stored.");
            return;
        }

        ui.horizontal(|ui| {
            if ui.button("Save this page").clicked() {
                self.vault_save_open = !self.vault_save_open;
            }
            ui.label(format!("{} logins", self.vault_rows.len()));
        });
        if self.vault_save_open {
            ui.horizontal(|ui| {
                ui.label("User:");
                ui.add(egui::TextEdit::singleline(&mut self.vault_username).desired_width(160.0));
                ui.label("Password:");
                ui.add(egui::TextEdit::singleline(&mut self.vault_password).password(true));
                if ui.button("Save").clicked() {
                    self.save_credential();
                }
            });
        }

        let mut remove = None;
        egui::ScrollArea::vertical()
            .max_height(160.0)
            .id_salt("nexus-vault")
            .show(ui, |ui| {
                for summary in &self.vault_rows {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}   {}", summary.origin, summary.username));
                        if ui.small_button("x").clicked() {
                            remove = Some(summary.id);
                        }
                    });
                }
            });
        if let Some(id) = remove {
            if let Err(err) = self.vault.delete(id) {
                self.status = err.to_string();
            }
            self.refresh_vault();
        }
    }

    fn container_of(&self, tab: TabId) -> Option<ContainerId> {
        self.tabs.get(tab).map(|entry| entry.container)
    }

    /// Colour a tab label by its container. `None` for the default container and
    /// for private tabs, which the theme already distinguishes.
    fn container_color(&self, container: ContainerId) -> Option<egui::Color32> {
        if container == PRIVATE_CONTAINER {
            // Private tabs read as a different place: purple, no container needed.
            return Some(egui::Color32::from_rgb(0xa8, 0x55, 0xf7));
        }
        if container == DEFAULT_CONTAINER {
            return None;
        }
        let found = self
            .containers
            .iter()
            .find(|candidate| candidate.id == container)?;
        let hex = u32::from_str_radix(&found.color, 16).ok()?;
        Some(egui::Color32::from_rgb(
            ((hex >> 16) & 0xff) as u8,
            ((hex >> 8) & 0xff) as u8,
            (hex & 0xff) as u8,
        ))
    }

    fn restore(&mut self, session: &Session) {
        let mut restored = Vec::with_capacity(session.tabs.len());
        for saved in &session.tabs {
            match self
                .tabs
                .open(self.profile, saved.container, Some(saved.url.clone()), 0)
            {
                Ok(id) => {
                    if let Err(err) = self.tabs.set_title(id, saved.title.clone()) {
                        self.status = err.to_string();
                    }
                    if let Err(err) = self.tabs.set_pinned(id, saved.pinned) {
                        self.status = err.to_string();
                    }
                    restored.push(id);
                }
                Err(err) => {
                    self.status = err.to_string();
                    break;
                }
            }
        }
        if restored.is_empty() {
            return;
        }
        let index = session.active_index.min(restored.len() - 1);
        if let Some(id) = restored.get(index).copied() {
            if let Err(err) = self.tabs.activate(id, 0) {
                self.status = err.to_string();
            }
            self.panes = vec![id];
        }
    }

    fn close_tab(&mut self, tab: TabId) {
        if let Some(mut view) = self.views.remove(&tab) {
            if let Err(err) = view.close() {
                self.status = err.to_string();
            }
        }
        if let Err(err) = self.tabs.close(tab) {
            self.status = err.to_string();
        }
        self.private_tabs.remove(&tab);
        self.loading.remove(&tab);
        self.panes.retain(|pane| *pane != tab);
        if self.panes.is_empty() {
            if let Some(next) = self.tabs.active() {
                self.panes.push(next);
            }
        }
        if self.panes.len() < 2 {
            self.split = None;
        }
        self.sync_omnibox();
    }

    fn activate_tab(&mut self, tab: TabId) {
        if let Err(err) = self.tabs.activate(tab, now_ms()) {
            self.status = err.to_string();
        }
        if self.panes.len() < 2 {
            self.panes = vec![tab];
        }
        self.sync_omnibox();
        self.save_session();
    }

    /// Points the address field at whatever the active tab shows, so switching
    /// tabs never leaves a stale URL in it.
    fn sync_omnibox(&mut self) {
        self.suggestions.clear();
        let url = self
            .tabs
            .active()
            .and_then(|tab| self.tabs.get(tab))
            .and_then(|tab| tab.url.as_ref())
            .map(|url| url.as_str().to_owned());
        self.omnibox = url.unwrap_or_default();
    }

    /// Releases the platform view of every tab that has been idle long enough.
    ///
    /// Sleeping means "drop the process and keep the tab": the view is closed,
    /// the tab stays in the strip with its URL, and reopening it creates a new
    /// view that reloads the page. That is the same trade Chromium and Edge
    /// make for discarded tabs, and it is the only way the memory target is
    /// reachable with many tabs.
    fn sleep_tabs(&mut self) {
        let config = self.config.sleeping_tabs.clone();
        if !config.enabled {
            return;
        }
        let now = now_ms();
        // Once every 10 s is enough for a 15-minute timer and costs nothing.
        if now.saturating_sub(self.last_sleep_check_ms) < 10_000 {
            return;
        }
        self.last_sleep_check_ms = now;
        // Under memory pressure the idle timer is ignored: the oldest
        // background tabs go first, and the ceiling is enforced rather than
        // hoped for.
        let pressure = memory_pressure_mb().is_some_and(|rss| rss > self.config.limits.ram_mb);
        let idle = if pressure {
            std::time::Duration::from_secs(1)
        } else {
            std::time::Duration::from_secs(u64::from(config.idle_minutes) * 60)
        };
        let candidates = self
            .tabs
            .suspend_candidates(now, idle, config.suspend_pinned);
        for tab in candidates {
            // A tab painted in a split pane is visible even when it is not the
            // active one.
            if self.panes.contains(&tab) {
                continue;
            }
            if let Some(mut view) = self.views.remove(&tab)
                && let Err(err) = view.close()
            {
                self.status = err.to_string();
            }
            if let Err(err) = self.tabs.mark_suspended(tab) {
                self.status = err.to_string();
            }
        }
    }

    // -------------------------------------------------------------- engine

    /// Creates the platform view for a tab if it does not exist yet.
    fn ensure_view(&mut self, tab: TabId) -> Result<TabId, EngineError> {
        if self.views.contains_key(&tab) {
            return Ok(tab);
        }
        let Some(entry) = self.tabs.get(tab) else {
            return Err(EngineError::ViewNotFound(tab));
        };
        let private = self.private_tabs.contains(&tab);
        let spec = ViewSpec {
            tab,
            profile: self.profile,
            container: entry.container,
            partition: partition_key(self.profile, entry.container, private)
                .as_str()
                .to_owned(),
            private,
            url: entry.url.clone(),
            bounds: ViewBounds::default(),
            zoom_percent: self.config.appearance.default_zoom_percent,
            force_dark: self.config.appearance.force_dark,
            proxy: self.proxy_url.clone(),
            scripts: {
                let mut scripts = Vec::new();
                if self.config.privacy.fingerprint_protection {
                    let policy = DefaultFingerprintPolicy;
                    let profile = policy.profile_for(self.profile, entry.container);
                    scripts.push(policy.script(&profile));
                }
                if self.config.lite_mode.enabled && self.config.lite_mode.text_only {
                    // An init script, not a one-off injection: it has to survive
                    // reloads and navigations.
                    scripts.push(nexus_ui::lite_mode_script(&nexus_ui::lite_mode_css()));
                }
                scripts
            },
            host: Arc::clone(&self.host) as Arc<dyn nexus_engine::WebViewHost>,
        };
        let view = self.factory.create(spec)?;
        self.views.insert(tab, view);
        if entry.state == TabState::Suspended
            && let Err(err) = self.tabs.mark_resumed(tab, now_ms())
        {
            self.status = err.to_string();
        }
        Ok(tab)
    }

    fn navigate(&mut self, tab: TabId, input: &str) {
        match parse_omnibox(input) {
            Ok(OmniboxInput::Url(url)) => self.go(tab, url),
            Ok(OmniboxInput::Search(query)) => {
                let encoded: String =
                    url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
                match Url::parse(&format!("{SEARCH_PREFIX}{encoded}")) {
                    Ok(url) => self.go(tab, url),
                    Err(err) => self.status = format!("cannot build the search URL: {err}"),
                }
            }
            Ok(OmniboxInput::Calculator(expression)) => match nexus_ui::evaluate(&expression) {
                Ok(value) => {
                    let text = nexus_ui::format_result(value);
                    self.status = format!("{expression} = {text}");
                    self.omnibox = text;
                }
                Err(err) => {
                    self.status = format!("{expression}: {err}");
                    self.omnibox.clear();
                }
            },
            Ok(OmniboxInput::Command(OmniboxCommand::History)) => self.open_history(),
            Ok(OmniboxInput::Command(OmniboxCommand::Bookmarks)) => self.open_bookmarks(),
            Ok(OmniboxInput::Command(OmniboxCommand::Vault)) => self.open_vault(),
            Ok(OmniboxInput::Command(OmniboxCommand::Downloads)) => {
                self.downloads_open = true;
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Reader)) => {
                if let Some(tab) = self.tabs.active() {
                    self.toggle_reader(tab);
                }
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Pip)) => {
                if let Some(tab) = self.tabs.active() {
                    self.toggle_pip(tab);
                }
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Lite)) => self.toggle_lite(),
            Ok(OmniboxInput::Command(OmniboxCommand::Private)) => self.open_tab(true, None),
            Ok(OmniboxInput::Command(OmniboxCommand::Containers)) => {
                self.containers_open = true;
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Limits)) => {
                let limits = &self.config.limits;
                let sleep = &self.config.sleeping_tabs;
                self.status = format!(
                    "limits: RAM {} MB · CPU {} threads · down {} KiB/s · up {} KiB/s · sleep {} min",
                    limits.ram_mb,
                    limits.cpu_threads,
                    limits.download_kbps,
                    limits.upload_kbps,
                    sleep.idle_minutes
                );
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Extensions)) => {
                self.status =
                    "extensions: 0 loaded (WASM runtime present; loader not wired)".to_owned();
            }
            Ok(OmniboxInput::Command(OmniboxCommand::Settings)) => {
                self.status = format!(
                    "settings: edit a TOML file and pass --config; profile at {}",
                    self.profile_dir.display()
                );
            }
            Ok(OmniboxInput::Command(OmniboxCommand::ClearData)) => self.clear_browsing_data(),
            Err(err) => self.status = err.to_string(),
        }
        // A command is not an address: put the active page's URL back.
        if input.starts_with(':') {
            self.sync_omnibox();
        }
    }

    /// Applies HTTPS-only to any URL the browser is about to load, whether it
    /// was typed, restored, or passed with `--url`.
    fn prepare_url(&self, url: Url) -> Result<Url, String> {
        if !self.config.privacy.https_only {
            return Ok(url);
        }
        match HttpsOnly.decide_navigation(&url) {
            HttpsDecision::Upgrade(upgraded) => Ok(upgraded),
            HttpsDecision::Block(reason) => Err(format!("{url} refused: {reason:?} (HTTPS-only)")),
            HttpsDecision::Allow => Ok(url),
        }
    }

    fn go(&mut self, tab: TabId, url: Url) {
        // HTTPS-only, before the view sees the URL: the proxy would otherwise
        // bounce the page through a redirect on every plain HTTP load.
        let url = match self.prepare_url(url) {
            Ok(url) => url,
            Err(message) => {
                self.status = message;
                return;
            }
        };
        if let Err(err) = self.ensure_view(tab) {
            self.status = err.to_string();
            return;
        }
        if let Some(view) = self.views.get_mut(&tab) {
            if let Err(err) = view.navigate(&url) {
                self.status = err.to_string();
            }
        }
        if let Err(err) = self.tabs.set_url(tab, url) {
            self.status = err.to_string();
        }
        if self.panes.len() < 2 {
            self.panes = vec![tab];
        }
    }

    fn with_view(&mut self, tab: Option<TabId>, run: impl FnOnce(&mut dyn WebViewBackend)) {
        let Some(tab) = tab else { return };
        if let Err(err) = self.ensure_view(tab) {
            self.status = err.to_string();
            return;
        }
        if let Some(view) = self.views.get_mut(&tab) {
            run(view.as_mut());
        }
    }

    // -------------------------------------------------------------- events

    fn drain_host_events(&mut self) {
        for event in self.host.drain() {
            match event {
                HostEvent::Load { tab, event } => self.on_load(tab, event),
                HostEvent::Title { tab, title } => {
                    if let Err(err) = self.tabs.set_title(tab, title) {
                        self.status = err.to_string();
                    }
                }
                HostEvent::NewWindow { tab, url } => {
                    let container = self
                        .tabs
                        .get(tab)
                        .map_or(DEFAULT_CONTAINER, |entry| entry.container);
                    match self.tabs.open(self.profile, container, Some(url), now_ms()) {
                        Ok(id) => {
                            self.panes = vec![id];
                            self.split = None;
                        }
                        Err(err) => self.status = err.to_string(),
                    }
                }
                HostEvent::Download { tab, url } => self.start_download(tab, url),
                HostEvent::Shortcut { name, .. } => self.handle_shortcut(&name),
                HostEvent::FindResult { matches, .. } => self.find_matches = Some(matches),
            }
        }
    }

    fn on_load(&mut self, tab: TabId, event: LoadEvent) {
        match event {
            LoadEvent::Started(url) => {
                self.loading.insert(tab);
                if let Err(err) = self.tabs.set_url(tab, url.clone()) {
                    self.status = err.to_string();
                }
                // A reload or a redirect must show the address that is loading.
                if self.tabs.active() == Some(tab) {
                    self.omnibox = url.to_string();
                    self.suggestions.clear();
                }
                self.status = "loading…".to_owned();
            }
            LoadEvent::Committed(url) => {
                if let Err(err) = self.tabs.set_url(tab, url.clone()) {
                    self.status = err.to_string();
                }
                // Keep the address bar honest after a navigation or a redirect.
                if self.tabs.active() == Some(tab) {
                    self.omnibox = url.to_string();
                    self.suggestions.clear();
                }
            }
            LoadEvent::Finished(_) => {
                self.loading.remove(&tab);
                if self.status == "loading…" {
                    self.status.clear();
                }
                self.save_session();
                self.record_visit(tab);
                self.autofill(tab);
            }
            LoadEvent::Failed { url, message } => {
                self.loading.remove(&tab);
                self.status = format!("{url}: {message}");
            }
        }
    }

    // ------------------------------------------------------------ actions

    fn apply(&mut self, action: ShellAction) {
        match action {
            ShellAction::NewTab => self.open_tab(false, None),
            ShellAction::NewPrivateTab => self.open_tab(true, None),
            ShellAction::CloseTab(tab) => self.close_tab(tab),
            ShellAction::ActivateTab(tab) => self.activate_tab(tab),
            ShellAction::Navigate { tab, input } => {
                self.omnibox = input.clone();
                self.suggestions.clear();
                self.navigate(tab, &input);
            }
            ShellAction::Back(tab) => {
                let mut result = Ok(false);
                self.with_view(Some(tab), |view| {
                    result = view.back();
                });
                match result {
                    Ok(true) => self.omnibox.clear(),
                    Ok(false) => self.status = "no back entry".to_owned(),
                    Err(err) => self.status = err.to_string(),
                }
            }
            ShellAction::Forward(tab) => {
                let mut result = Ok(false);
                self.with_view(Some(tab), |view| {
                    result = view.forward();
                });
                match result {
                    Ok(true) => self.omnibox.clear(),
                    Ok(false) => self.status = "no forward entry".to_owned(),
                    Err(err) => self.status = err.to_string(),
                }
            }
            ShellAction::Reload { tab, hard } => {
                let mut result = Ok(());
                self.with_view(Some(tab), |view| {
                    result = view.reload(hard);
                });
                if let Err(err) = result {
                    self.status = err.to_string();
                }
            }
            ShellAction::Stop(tab) => {
                let mut result = Ok(());
                self.with_view(Some(tab), |view| {
                    result = view.stop();
                });
                if let Err(err) = result {
                    self.status = err.to_string();
                }
            }
            ShellAction::SetLayout(layout) => self.config.tabs.layout = layout,
            ShellAction::SplitWith {
                primary,
                secondary,
                axis,
            } => {
                if primary == secondary {
                    self.status = "cannot split a tab with itself".to_owned();
                } else {
                    match SplitLayout::new(2, axis) {
                        Ok(layout) => {
                            self.split = Some(layout);
                            self.panes = vec![primary, secondary];
                        }
                        Err(err) => self.status = err.to_string(),
                    }
                }
            }
            ShellAction::CloseSplit(_) => {
                self.split = None;
                self.panes = self.tabs.active().into_iter().collect();
            }
            ShellAction::SetForceDark(enabled) => {
                self.config.appearance.force_dark = enabled;
                let mut failed = None;
                for view in self.views.values_mut() {
                    if let Err(err) = view.set_force_dark(enabled) {
                        failed = Some(err);
                    }
                }
                if let Some(err) = failed {
                    self.status = err.to_string();
                }
            }
            ShellAction::SetZoom { tab, percent } => {
                self.with_view(Some(tab), |view| {
                    let _ = view.set_zoom(percent);
                });
            }
            other => self.status = format!("{other:?} arrives in a later phase"),
        }
    }

    // --------------------------------------------------------------- panes

    fn pane_rects(&self, area: egui::Rect) -> Vec<(TabId, egui::Rect)> {
        let Some(first) = self.panes.first().copied() else {
            return Vec::new();
        };
        let Some(layout) = self.split.as_ref().filter(|_| self.panes.len() >= 2) else {
            return vec![(first, area)];
        };
        let geometry = nexus_ui::Rect {
            x: area.min.x,
            y: area.min.y,
            width: area.width(),
            height: area.height(),
        };
        layout
            .panes(geometry, PANE_GAP)
            .into_iter()
            .zip(self.panes.iter().copied())
            .map(|(rect, tab)| {
                (
                    tab,
                    egui::Rect::from_min_size(
                        egui::pos2(rect.x, rect.y),
                        egui::vec2(rect.width, rect.height),
                    ),
                )
            })
            .collect()
    }

    fn content(&mut self, ui: &mut egui::Ui) {
        let area = ui.available_rect_before_wrap();
        ui.painter()
            .rect_filled(area, 0.0, egui::Color32::from_gray(18));

        let rects = self.pane_rects(area);
        let mut shown = Vec::with_capacity(rects.len());
        for (tab, rect) in rects {
            if let Err(err) = self.ensure_view(tab) {
                self.status = err.to_string();
                continue;
            }
            shown.push(tab);
            egui::EmbeddedView::new(pane_id(tab)).show_in(ui, rect);
        }

        let mut failed = None;
        for (tab, view) in &mut self.views {
            if shown.contains(tab) {
                continue;
            }
            if let Err(err) = view.set_visible(false) {
                failed = Some(err);
            }
        }
        if let Some(err) = failed {
            self.status = err.to_string();
        }
        if self.tabs.tabs().is_empty() {
            ui.label("No tabs open. Ctrl+T opens one.");
        }
    }

    // -------------------------------------------------------------- chrome

    fn shortcuts(&mut self, ctx: &egui::Context) -> Vec<ShellAction> {
        let active = self.tabs.active();
        let mut actions = Vec::new();
        let shifted = ctx.input(|input| input.modifiers.shift);

        let keys = ctx.input_mut(|input| {
            (
                input.consume_key(egui::Modifiers::CTRL, egui::Key::T),
                input.consume_key(egui::Modifiers::CTRL, egui::Key::W),
                input.consume_key(egui::Modifiers::CTRL, egui::Key::L),
                input.consume_key(egui::Modifiers::CTRL, egui::Key::F),
                input.consume_key(egui::Modifiers::CTRL, egui::Key::R)
                    || input.key_pressed(egui::Key::F5),
                input.consume_key(egui::Modifiers::CTRL, egui::Key::Tab),
                input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowLeft),
                input.consume_key(egui::Modifiers::ALT, egui::Key::ArrowRight),
            )
        });
        let (new_tab, close_tab, focus, find, reload, next_tab, back, forward) = keys;
        let bookmark =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::CTRL, egui::Key::D));
        if bookmark {
            self.bookmark_active();
        }

        if new_tab {
            actions.push(ShellAction::NewTab);
        }
        if close_tab {
            if let Some(tab) = active {
                actions.push(ShellAction::CloseTab(tab));
            }
        }
        if focus {
            self.focus_omnibox = true;
        }
        if find {
            self.find_open = !self.find_open;
            if !self.find_open {
                self.find_matches = None;
            }
        }
        if reload {
            if let Some(tab) = active {
                actions.push(ShellAction::Reload { tab, hard: shifted });
            }
        }
        if next_tab {
            let tabs = self.tabs.tabs();
            if let (Some(current), false) = (
                tabs.iter().position(|tab| Some(tab.id) == active),
                tabs.len() < 2,
            ) {
                if let Some(next) = tabs.get((current + 1) % tabs.len()) {
                    actions.push(ShellAction::ActivateTab(next.id));
                }
            }
        }
        if back {
            if let Some(tab) = active {
                actions.push(ShellAction::Back(tab));
            }
        }
        if forward {
            if let Some(tab) = active {
                actions.push(ShellAction::Forward(tab));
            }
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.find_open = false;
            self.find_matches = None;
        }
        actions
    }

    /// Runs a browser shortcut that came from the page (the page held the
    /// keyboard). The egui path in [`Self::shortcuts`] handles the same keys when
    /// the chrome has focus.
    fn handle_shortcut(&mut self, name: &str) {
        let active = self.tabs.active();
        match name {
            "ctrl+t" => self.open_tab(false, None),
            "ctrl+w" => {
                if let Some(tab) = active {
                    self.close_tab(tab);
                }
            }
            "ctrl+l" => self.focus_omnibox = true,
            "ctrl+f" => {
                self.find_open = !self.find_open;
                if !self.find_open {
                    self.find_matches = None;
                }
            }
            "ctrl+r" | "f5" => {
                if let Some(tab) = active {
                    self.apply(ShellAction::Reload { tab, hard: false });
                }
            }
            "ctrl+shift+r" => {
                if let Some(tab) = active {
                    self.apply(ShellAction::Reload { tab, hard: true });
                }
            }
            "ctrl+tab" => {
                let tabs = self.tabs.tabs().to_vec();
                if let (Some(current), true) = (
                    tabs.iter().position(|tab| Some(tab.id) == active),
                    tabs.len() > 1,
                ) {
                    if let Some(next) = tabs.get((current + 1) % tabs.len()) {
                        self.activate_tab(next.id);
                    }
                }
            }
            "alt+left" => {
                if let Some(tab) = active {
                    self.apply(ShellAction::Back(tab));
                }
            }
            "alt+right" => {
                if let Some(tab) = active {
                    self.apply(ShellAction::Forward(tab));
                }
            }
            _ => {}
        }
    }

    fn tab_strip(&self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let active = self.tabs.active();
        let tabs: Vec<Tab> = self.tabs.tabs().to_vec();
        let loading: Vec<bool> = tabs
            .iter()
            .map(|tab| self.loading.contains(&tab.id))
            .collect();
        let colors: Vec<Option<egui::Color32>> = tabs
            .iter()
            .map(|tab| self.container_color(tab.container))
            .collect();
        let vertical = self.config.tabs.layout == TabLayout::Vertical;
        let scroll = if vertical {
            egui::ScrollArea::vertical()
        } else {
            egui::ScrollArea::horizontal()
        };
        scroll.id_salt("nexus-tabs").show(ui, |ui| {
            // A horizontal strip is one row; the vertical one stacks its tabs.
            let entries: Vec<(&Tab, bool, Option<egui::Color32>)> = tabs
                .iter()
                .zip(loading.iter().copied())
                .zip(colors.iter().copied())
                .map(|((tab, is_loading), color)| (tab, is_loading, color))
                .collect();
            let mut rows = |ui: &mut egui::Ui| {
                for (tab, is_loading, color) in &entries {
                    Self::tab_row(ui, tab, active, *is_loading, *color, actions);
                }
                if ui
                    .small_button("+")
                    .on_hover_text("New tab (Ctrl+T)")
                    .clicked()
                {
                    actions.push(ShellAction::NewTab);
                }
            };
            if vertical {
                ui.vertical(&mut rows);
            } else {
                ui.horizontal(&mut rows);
            }
        });
    }

    fn tab_row(
        ui: &mut egui::Ui,
        tab: &Tab,
        active: Option<TabId>,
        loading: bool,
        color: Option<egui::Color32>,
        actions: &mut Vec<ShellAction>,
    ) {
        let label = tab_label(tab);
        let label = if loading {
            format!("* {label}")
        } else if tab.state == TabState::Suspended {
            format!("- {label}")
        } else {
            label
        };
        let label = match color {
            Some(color) => egui::RichText::new(label).color(color),
            None => egui::RichText::new(label),
        };
        ui.horizontal(|ui| {
            if ui.selectable_label(Some(tab.id) == active, label).clicked() {
                actions.push(ShellAction::ActivateTab(tab.id));
            }
            if ui
                .small_button("x")
                .on_hover_text("Close tab (Ctrl+W)")
                .clicked()
            {
                actions.push(ShellAction::CloseTab(tab.id));
            }
        });
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let active = self.tabs.active();
        let history = active
            .and_then(|tab| self.views.get(&tab))
            .and_then(|view| view.history_state().ok())
            .unwrap_or_default();
        let is_loading = active.is_some_and(|tab| self.loading.contains(&tab));

        ui.horizontal(|ui| {
            if ui
                .add_enabled(history.can_go_back, egui::Button::new("<"))
                .on_hover_text("Back (Alt+Left)")
                .clicked()
            {
                if let Some(tab) = active {
                    actions.push(ShellAction::Back(tab));
                }
            }
            if ui
                .add_enabled(history.can_go_forward, egui::Button::new(">"))
                .on_hover_text("Forward (Alt+Right)")
                .clicked()
            {
                if let Some(tab) = active {
                    actions.push(ShellAction::Forward(tab));
                }
            }
            let reload = ui
                .button(if is_loading { "Stop" } else { "Reload" })
                .on_hover_text("Reload (Ctrl+R)");
            if reload.clicked() {
                if let Some(tab) = active {
                    if is_loading {
                        actions.push(ShellAction::Stop(tab));
                    } else {
                        actions.push(ShellAction::Reload { tab, hard: false });
                    }
                }
            }

            let width = (ui.available_width() - 300.0).max(160.0);
            let response = ui.add_sized(
                [width, 24.0],
                egui::TextEdit::singleline(&mut self.omnibox)
                    .hint_text("Search or enter address  (Ctrl+L)"),
            );
            if self.focus_omnibox {
                response.request_focus();
                self.focus_omnibox = false;
            }
            self.omnibox_rect = response.rect;
            if response.changed() {
                self.refresh_suggestions();
            }
            // Enter submits whether egui reports focus as still held or already
            // released on this frame: the two orderings differ between platforms
            // and window-focus transitions, and only one of them used to work.
            let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
            if enter && (response.has_focus() || response.lost_focus()) {
                self.submit_omnibox(actions);
            }

            if ui
                .selectable_label(self.find_open, "Find")
                .on_hover_text("Find in page (Ctrl+F)")
                .clicked()
            {
                self.find_open = !self.find_open;
            }
            if ui
                .selectable_label(self.config.appearance.force_dark, "Dark")
                .on_hover_text("Force dark")
                .clicked()
            {
                actions.push(ShellAction::SetForceDark(
                    !self.config.appearance.force_dark,
                ));
            }
            let vertical = self.config.tabs.layout == TabLayout::Vertical;
            if ui
                .selectable_label(vertical, "Tabs")
                .on_hover_text("Vertical tabs")
                .clicked()
            {
                actions.push(ShellAction::SetLayout(if vertical {
                    TabLayout::Horizontal
                } else {
                    TabLayout::Vertical
                }));
            }
            let split = self.split.is_some();
            if ui
                .selectable_label(split, "Split")
                .on_hover_text("Split view")
                .clicked()
            {
                match active {
                    Some(tab) if split => actions.push(ShellAction::CloseSplit(tab)),
                    Some(tab) => {
                        let other = self
                            .tabs
                            .tabs()
                            .iter()
                            .find(|candidate| candidate.id != tab)
                            .map(|candidate| candidate.id);
                        match other {
                            Some(secondary) => actions.push(ShellAction::SplitWith {
                                primary: tab,
                                secondary,
                                axis: SplitAxis::Columns,
                            }),
                            None => self.status = "open a second tab to split the view".to_owned(),
                        }
                    }
                    None => self.status = "no tab to split".to_owned(),
                }
            }

            // Containers: a tab belongs to one, and a different container means
            // a different cookie jar.
            let current = active.and_then(|tab| self.container_of(tab));
            let current = current.unwrap_or(DEFAULT_CONTAINER);
            let label = self
                .containers
                .iter()
                .find(|container| container.id == current)
                .map_or_else(|| "Default".to_owned(), |container| container.name.clone());
            let short: String = label.chars().take(12).collect();
            if ui
                .selectable_label(self.containers_open, short)
                .on_hover_text(format!("Container: {label}"))
                .clicked()
            {
                self.containers_open = !self.containers_open;
            }
        });
    }

    fn refresh_suggestions(&mut self) {
        let candidates = self.omnibox_candidates();
        self.suggestions = rank_suggestions(&self.omnibox, candidates, 6);
    }

    fn omnibox_candidates(&self) -> Vec<Suggestion> {
        let mut candidates = Vec::new();
        for tab in self.tabs.tabs() {
            let Some(url) = &tab.url else { continue };
            let title = if tab.title.is_empty() {
                url.as_str().to_owned()
            } else {
                tab.title.clone()
            };
            candidates.push(Suggestion::new(
                SuggestionKind::OpenTab,
                title,
                url.as_str(),
            ));
        }
        for command in [
            ("history", "Visit history"),
            ("settings", "Browser settings"),
            ("downloads", "Downloads"),
            ("bookmarks", "Bookmarks"),
            ("reader", "Reader mode"),
            ("pip", "Picture-in-picture"),
            ("vault", "Password vault"),
            ("private", "New private tab"),
            ("lite", "Text-only mode"),
        ] {
            candidates.push(Suggestion::new(
                SuggestionKind::Command,
                format!(":{}", command.0),
                command.1,
            ));
        }
        candidates
    }

    fn submit_omnibox(&mut self, actions: &mut Vec<ShellAction>) {
        let Some(tab) = self.tabs.active() else {
            return;
        };
        let input = self.omnibox.trim().to_owned();
        if input.is_empty() {
            return;
        }
        self.suggestions.clear();
        actions.push(ShellAction::Navigate { tab, input });
    }

    /// Suggestions, drawn as a panel rather than a floating area: a native view
    /// paints over anything that overlaps it, so an area under the toolbar would
    /// simply be invisible.
    fn suggestion_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .max_height(180.0)
            .id_salt("nexus-suggestions")
            .show(ui, |ui| {
                for suggestion in &self.suggestions {
                    let text = format!("{}   {}", suggestion.title, suggestion.subtitle);
                    if ui.selectable_label(false, text).clicked() {
                        chosen = Some(suggestion.title.clone());
                    }
                }
            });
        if let Some(text) = chosen {
            self.omnibox = text.clone();
            self.suggestions.clear();
            if let Some(tab) = self.tabs.active() {
                actions.push(ShellAction::Navigate { tab, input: text });
            }
        }
    }

    /// Container switcher, also a panel: opening a tab is a tab action, and the
    /// menu machinery would be hidden behind the view anyway.
    fn container_panel(&mut self, ui: &mut egui::Ui) {
        let entries: Vec<(ContainerId, String, egui::Color32)> = self
            .containers
            .iter()
            .map(|container| {
                (
                    container.id,
                    container.name.clone(),
                    self.container_color(container.id)
                        .unwrap_or(egui::Color32::GRAY),
                )
            })
            .collect();

        let mut chosen = None;
        let mut create = false;
        let mut close = false;
        let mut private = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button("Default").clicked() {
                chosen = Some(DEFAULT_CONTAINER);
            }
            if ui.button("Private tab").clicked() {
                private = true;
            }
            for (id, name, color) in entries {
                if ui.button(egui::RichText::new(name).color(color)).clicked() {
                    chosen = Some(id);
                }
            }
            if ui.button("New container").clicked() {
                create = true;
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        if private {
            self.containers_open = false;
            self.open_tab(true, None);
        } else if let Some(container) = chosen {
            self.containers_open = false;
            self.open_tab_in(container, false, None);
        } else if create {
            self.containers_open = false;
            self.new_container();
        } else if close {
            self.containers_open = false;
        }
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        ui.horizontal(|ui| {
            ui.label("Find:");
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find_query).hint_text("text on this page"),
            );
            let submitted =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if submitted {
                if let Some(tab) = self.tabs.active() {
                    let query = self.find_query.clone();
                    self.run_find(tab, &query, false, false);
                    let _ = actions;
                }
            }
            match self.find_matches {
                Some(0) => ui.label("no matches"),
                Some(count) => ui.label(format!("{count} matches")),
                None => ui.label(""),
            };
            if ui.button("<").on_hover_text("Previous match").clicked() {
                if let Some(tab) = self.tabs.active() {
                    let query = self.find_query.clone();
                    self.run_find(tab, &query, true, false);
                }
            }
            if ui.button(">").on_hover_text("Next match").clicked() {
                if let Some(tab) = self.tabs.active() {
                    let query = self.find_query.clone();
                    self.run_find(tab, &query, false, false);
                }
            }
            if ui.button("Done").clicked() {
                self.find_open = false;
                self.find_matches = None;
            }
        });
    }

    fn run_find(&mut self, tab: TabId, query: &str, backwards: bool, case_sensitive: bool) {
        if query.is_empty() {
            return;
        }
        let options = FindOptions {
            case_sensitive,
            backwards,
            wrap: true,
        };
        let mut result = Ok(());
        self.with_view(Some(tab), |view| {
            result = view.find_in_page(query, options);
        });
        if let Err(err) = result {
            self.status = err.to_string();
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let capabilities = nexus_engine::wry_backend::capabilities();
        let stats = self.filter.stats();
        let blocked = self.proxy.as_ref().map_or(0, FilteringProxy::blocked);
        ui.horizontal(|ui| {
            ui.label(&self.status);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(capabilities.name);
                match (&self.filter_problem, self.proxy.is_some()) {
                    (Some(problem), _) => {
                        ui.label(format!("filter off: {problem}"));
                    }
                    (None, true) if capabilities.request_interception => {
                        ui.label(format!("in-engine filter · {} rules", stats.rules));
                    }
                    (None, true) => {
                        ui.label(format!(
                            "proxy filter · {} rules · {blocked} blocked",
                            stats.rules
                        ));
                    }
                    (None, false) => {
                        ui.label("direct (filtering off)");
                    }
                }
            });
        });
    }
}

impl eframe::App for Browser {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // WebKitGTK posts its work onto the GTK main loop, which we own: no
        // toolkit loop runs behind eframe. Pump it while it has work, and fall
        // back to a slow heartbeat so page timers keep firing.
        let busy = pump_toolkit() || !self.loading.is_empty();
        ctx.request_repaint_after(if busy {
            std::time::Duration::from_millis(8)
        } else {
            std::time::Duration::from_millis(200)
        });
        self.drain_host_events();
        self.sleep_tabs();

        let mut actions = self.shortcuts(&ctx);

        let vertical = self.config.tabs.layout == TabLayout::Vertical;
        if vertical {
            egui::Panel::left("nexus-tabs")
                .resizable(true)
                .default_size(200.0)
                .show(ui, |ui| self.tab_strip(ui, &mut actions));
        } else {
            egui::Panel::top("nexus-tabs").show(ui, |ui| self.tab_strip(ui, &mut actions));
        }
        egui::Panel::top("nexus-toolbar").show(ui, |ui| self.toolbar(ui, &mut actions));
        if self.containers_open {
            egui::Panel::top("nexus-containers").show(ui, |ui| self.container_panel(ui));
        }
        if self.history_open {
            egui::Panel::top("nexus-history").show(ui, |ui| self.history_panel(ui, &mut actions));
        }
        if self.bookmarks_open {
            egui::Panel::top("nexus-bookmarks")
                .show(ui, |ui| self.bookmarks_panel(ui, &mut actions));
        }
        if self.vault_open {
            egui::Panel::top("nexus-vault").show(ui, |ui| self.vault_panel(ui));
        }
        if self.downloads_open {
            egui::Panel::top("nexus-downloads").show(ui, |ui| self.downloads_panel(ui));
        }
        if !self.suggestions.is_empty() {
            egui::Panel::top("nexus-suggestions")
                .show(ui, |ui| self.suggestion_panel(ui, &mut actions));
        }
        if self.find_open {
            egui::Panel::top("nexus-find").show(ui, |ui| self.find_bar(ui, &mut actions));
        }
        egui::Panel::bottom("nexus-status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::no_frame().show(ui, |ui| self.content(ui));

        for action in actions {
            self.apply(action);
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let scale = ctx.pixels_per_point();
        let mut failed = None;
        for placed in &output.platform_output.embedded_views {
            let Some(tab) = self
                .panes
                .iter()
                .copied()
                .find(|tab| pane_id(*tab) == placed.id)
            else {
                continue;
            };
            let Some(view) = self.views.get_mut(&tab) else {
                continue;
            };
            let rect = placed.visible;
            let bounds = ViewBounds {
                x: (rect.min.x * scale).round() as i32,
                y: (rect.min.y * scale).round() as i32,
                width: (rect.width() * scale).round() as u32,
                height: (rect.height() * scale).round() as u32,
            };
            let result = if bounds.is_empty() {
                view.set_visible(false)
            } else {
                view.set_bounds(bounds)
                    .and_then(|()| view.set_visible(true))
            };
            if let Err(err) = result {
                failed = Some(err);
            }
        }
        if let Some(err) = failed {
            self.status = err.to_string();
        }
    }

    fn on_exit(&mut self) {
        self.save_session();
    }
}

impl Browser {
    /// Writes the session to disk. Called on navigation, on tab changes and on
    /// exit, so a crash or a hard kill costs at most the current page.
    fn save_session(&mut self) {
        let mut saved = Vec::new();
        let mut active_index = 0;
        let active = self.tabs.active();
        for tab in self.tabs.tabs() {
            if self.private_tabs.contains(&tab.id) {
                continue;
            }
            let Some(url) = tab.url.clone() else { continue };
            if Some(tab.id) == active {
                active_index = saved.len();
            }
            saved.push(SessionTab {
                url,
                title: tab.title.clone(),
                container: tab.container,
                group: tab.group,
                pinned: tab.pinned,
                scroll_y: 0.0,
            });
        }
        if saved.is_empty() {
            // Nothing worth restoring: drop the old snapshot instead of
            // resurrecting a window the user already closed.
            if let Err(err) = self.sessions.clear() {
                eprintln!("nexus: cannot clear the session: {err}");
            }
            return;
        }
        let session = Session {
            tabs: saved,
            active_index,
            saved_ms: now_ms(),
        };
        if let Err(err) = self.sessions.save(&session) {
            eprintln!("nexus: cannot save the session: {err}");
        }
    }
}

/// Runs pending toolkit work. Returns `true` when anything ran, which is the
/// signal to keep repainting at full speed.
#[cfg(target_os = "linux")]
fn pump_toolkit() -> bool {
    let mut ran = false;
    for _ in 0..256 {
        if !gtk::events_pending() {
            break;
        }
        gtk::main_iteration_do(false);
        ran = true;
    }
    ran
}

#[cfg(not(target_os = "linux"))]
fn pump_toolkit() -> bool {
    false
}

/// Which download action a button asked for.
#[derive(Debug, Clone, Copy)]
enum DownloadIdAction {
    Pause,
    Resume,
    Cancel,
}

/// Origin of a page: scheme, host and port, nothing else. A credential saved for
/// a path is still a credential for its origin.
fn origin_of(url: &Url) -> Option<Url> {
    if !is_recordable(url) {
        return None;
    }
    let mut origin = url.clone();
    origin.set_path("/");
    origin.set_query(None);
    origin.set_fragment(None);
    Some(origin)
}

/// Script that fills the first password field and the field before it.
///
/// It only writes into fields that are empty, dispatches the events a framework
/// listens for, and stops at the first form it fills, so a page with a login and
/// a sign-up form does not get both filled.
fn fill_script(username: &str, password: &str) -> String {
    format!(
        r"(() => {{
  const username = {};
  const password = {};
  const fields = Array.from(document.querySelectorAll('input[type=password]'))
    .filter((field) => field.value === '' && !field.disabled && !field.readOnly);
  if (fields.length === 0) return;
  const passwordField = fields[0];
  const form = passwordField.form || document;
  const candidates = Array.from(form.querySelectorAll('input'))
    .filter((field) => field !== passwordField && field.value === '')
    .filter((field) => ['text', 'email', 'tel', 'username', ''].includes(field.type))
    .filter((field) => field.disabled === false && field.readOnly === false);
  const userField = candidates.find((field) => field.autocomplete === 'username') || candidates[0];
  const set = (field, value) => {{
    field.focus();
    field.value = value;
    field.dispatchEvent(new Event('input', {{ bubbles: true }}));
    field.dispatchEvent(new Event('change', {{ bubbles: true }}));
  }};
  if (userField) set(userField, username);
  set(passwordField, password);
}})();",
        js_quote(username),
        js_quote(password)
    )
}

/// Quotes a string for embedding in JavaScript.
fn js_quote(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            other => escaped.push(other),
        }
    }
    escaped.push('"');
    escaped
}

/// Resident set size of this process, in MiB.
///
/// Linux reads `/proc`, macOS asks `ps`. Windows has no cheap std-only path, so
/// it reports `None` and the governor simply does not fire there; the tab timer
/// still applies.
fn memory_pressure_mb() -> Option<u32> {
    #[cfg(target_os = "linux")]
    {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
        let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        Some(u32::try_from(kib / 1024).unwrap_or(u32::MAX))
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("ps")
            .args(["-o", "rss=", "-p", &std::process::id().to_string()])
            .output()
            .ok()?;
        let kib: u64 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .ok()?;
        Some(u32::try_from(kib / 1024).unwrap_or(u32::MAX))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        None
    }
}

/// Pages worth a history row: HTTP and HTTPS only.
fn is_recordable(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && url.host_str().is_some()
}

fn pane_id(tab: TabId) -> egui::Id {
    egui::Id::unique(("nexus-pane", tab.get()))
}

fn tab_label(tab: &Tab) -> String {
    let raw = if !tab.title.is_empty() {
        tab.title.clone()
    } else if let Some(host) = tab.url.as_ref().and_then(Url::host_str) {
        host.to_owned()
    } else {
        "New Tab".to_owned()
    };
    let short: String = raw.chars().take(28).collect();
    if short.is_empty() {
        "New Tab".to_owned()
    } else {
        short
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_drops_the_path_and_query() {
        let origin =
            origin_of(&Url::parse("https://mail.example/login?next=%2Finbox").expect("url"))
                .expect("origin");
        assert_eq!(origin.as_str(), "https://mail.example/");
        assert_eq!(
            origin_of(&Url::parse("http://127.0.0.1:8080/a/b").expect("url"))
                .expect("origin")
                .as_str(),
            "http://127.0.0.1:8080/"
        );
        assert!(origin_of(&Url::parse("about:blank").expect("url")).is_none());
    }

    #[test]
    fn the_fill_script_quotes_what_it_embeds() {
        let script = fill_script("ada\"x", "p\\w</script>");
        assert!(script.contains(r#""ada\"x""#), "{script}");
        assert!(script.contains(r#""p\\w\u003c/script\u003e""#), "{script}");
        assert!(script.contains("dispatchEvent"));
        assert!(!script.contains("</script>"));
    }

    #[test]
    fn only_real_pages_are_recorded() {
        for raw in ["https://example.com/", "http://example.com/a"] {
            assert!(is_recordable(&Url::parse(raw).expect("url")), "{raw}");
        }
        for raw in ["about:blank", "data:text/plain,hi", "file:///tmp/a"] {
            assert!(!is_recordable(&Url::parse(raw).expect("url")), "{raw}");
        }
    }
}
