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
mod icons;
mod theme;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use eframe::egui;
use nexus_core::{
    Config, ContainerId, ProfileId, ProxyMode, Tab, TabId, TabLayout, TabManager, TabState,
};
use nexus_engine::{
    EngineError, FindOptions, LoadEvent, ViewBounds, ViewProxy, ViewSpec, WebViewBackend,
    WebViewFactory, WryFactory,
};
use nexus_ext::{PluginHook, PluginRuntime, WasmPlugins, load_plugins};
use nexus_net::{
    AdblockFilter, DownloadManager, DownloadSpec, DownloadState, FilterEngine, FilteringProxy,
    HttpClient, HttpDownloads, HttpRequest, HttpsDecision, HttpsOnly, HyperClient, ProxyOptions,
    ProxyRouter, ProxyRouterTable, ProxyScope, load_dir, load_starter,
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
use icons::Icon;
use theme::Theme;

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

    let base = egui::ViewportBuilder::default()
        .with_title("NexusRust")
        .with_inner_size([1280.0, 800.0])
        .with_min_inner_size([640.0, 400.0]);
    // Safari-style chrome on macOS: content runs under a transparent title bar
    // and the tab strip leaves room for the traffic lights.
    #[cfg(target_os = "macos")]
    let viewport = base
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_title_shown(false);
    #[cfg(not(target_os = "macos"))]
    let viewport = base;
    let options = eframe::NativeOptions {
        viewport,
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
    history_query: String,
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
    /// Panel for choosing the second pane of a split.
    split_chooser_open: bool,
    /// Design tokens for the active colour scheme.
    theme: Theme,
    /// egui context, kept for loading textures from callbacks.
    ctx: egui::Context,
    /// The browser's own HTTP client (favicons and the download manager share it).
    http_client: Arc<dyn HttpClient>,
    /// Decoded favicons by host.
    favicons: HashMap<String, egui::TextureHandle>,
    /// Media streams discovered per tab, deduplicated by URL.
    media: HashMap<TabId, Vec<nexus_engine::MediaStream>>,
    /// Per-container and global proxy choices from the config and containers.
    proxy_router: ProxyRouterTable,
    /// Tabs whose views use an external proxy instead of the filtering proxy.
    external_proxy_tabs: HashSet<TabId>,
    /// Hosts whose favicon fetch is already running.
    favicon_inflight: HashSet<String>,
    /// Sandboxed WASM plugins loaded from `<profile>/plugins`.
    plugins: WasmPlugins,
    /// Why plugin loading failed, if it did.
    plugin_problem: Option<String>,
    /// Short hint for the control under the pointer; shown in the status bar
    /// because a floating tooltip would be hidden behind the native view.
    hover_hint: Option<String>,
    /// When the transient status message expires.
    status_until: Option<std::time::Instant>,
    /// Row selected in the suggestion panel via the keyboard, once the user
    /// has pressed an arrow key.
    suggestion_index: Option<usize>,
    /// Whether the omnibox had keyboard focus on the previous frame, used to
    /// draw its focus ring.
    omnibox_focused: bool,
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
        let theme = Theme::for_config(config.appearance.theme, config.appearance.accent.as_deref());
        theme.apply(&cc.egui_ctx, config.appearance.reduce_motion);

        let host = Arc::new(HostBridge::new(cc.egui_ctx.clone()));
        let ctx = cc.egui_ctx.clone();
        let factory = WryFactory::new(
            std::rc::Rc::new(cc.embedded_views().clone()),
            data_dir.join("engine"),
        );
        let sessions = RedbSessionStore::open(data_dir.join("session.redb"))?;
        let history = RedbHistoryStore::open(data_dir.join("history.redb"))?;
        let bookmarks = RedbBookmarkStore::open(data_dir.join("bookmarks.redb"))?;
        let vault = EncryptedVault::in_profile(data_dir);
        let http_client: Arc<dyn HttpClient> = Arc::new(
            HyperClient::new().map_err(|err| format!("cannot start the HTTP client: {err}"))?,
        );
        let downloads = Arc::new(HttpDownloads::open(
            Arc::clone(&http_client),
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
        let mut plugins = WasmPlugins::new();
        let plugin_problem = load_plugins(&mut plugins, &data_dir.join("plugins"))
            .err()
            .map(|err| err.to_string());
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

        let mut proxy_router = ProxyRouterTable::new(config.privacy.proxy.clone());
        for container in &containers {
            if let Some(mode) = &container.proxy {
                proxy_router.set_container(container.id, Some(mode.clone()));
            }
        }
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
            split_chooser_open: false,
            theme,
            ctx,
            http_client,
            favicons: HashMap::new(),
            favicon_inflight: HashSet::new(),
            media: HashMap::new(),
            proxy_router,
            external_proxy_tabs: HashSet::new(),
            plugins,
            plugin_problem,
            hover_hint: None,
            status_until: None,
            suggestion_index: None,
            omnibox_focused: false,
            last_sleep_check_ms: 0,
            history,
            history_rows: Vec::new(),
            history_query: String::new(),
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
        let text = self.history_query.trim();
        let query = HistoryQuery {
            text: (!text.is_empty()).then(|| text.to_owned()),
            limit: 50,
            ..HistoryQuery::default()
        };
        match self.history.search(&query) {
            Ok(rows) => self.history_rows = rows,
            Err(err) => self.status = err.to_string(),
        }
    }

    fn history_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let theme = self.theme;
        let mut chosen = None;
        let mut close = false;
        let mut clear = false;
        let mut search_changed = false;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("History")
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(format!("{} visits", self.history_rows.len()))
                    .size(11.5)
                    .color(theme.text_muted),
            );
            let search = ui.add(
                egui::TextEdit::singleline(&mut self.history_query)
                    .hint_text(egui::RichText::new("Search history").color(theme.text_muted))
                    .desired_width(200.0),
            );
            if search.changed() {
                search_changed = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.button("Close").clicked() {
                    close = true;
                }
                if ui.button("Clear").clicked() {
                    clear = true;
                }
            });
        });
        if search_changed {
            self.refresh_history();
        }
        if self.history_rows.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                let message = if self.history_query.trim().is_empty() {
                    "No visits yet. Pages you open appear here."
                } else {
                    "No visits match that search."
                };
                ui.label(
                    egui::RichText::new(message)
                        .size(12.0)
                        .color(theme.text_muted),
                );
            });
        } else {
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("nexus-history")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let now = now_ms();
                    let mut bucket = "";
                    for visit in &self.history_rows {
                        let group = history_bucket(visit.visited_ms, now);
                        if group != bucket {
                            bucket = group;
                            ui.horizontal(|ui| {
                                ui.add_space(8.0);
                                ui.label(
                                    egui::RichText::new(group)
                                        .size(11.0)
                                        .color(theme.text_muted),
                                );
                            });
                        }
                        let title = if visit.title.is_empty() {
                            visit.url.as_str()
                        } else {
                            visit.title.as_str()
                        };
                        let host = visit.url.host_str().unwrap_or("");
                        let when = short_time(visit.visited_ms);
                        if self
                            .panel_row(ui, Icon::History, title, host, &when, theme.text_muted)
                            .clicked()
                        {
                            chosen = Some(visit.url.clone());
                        }
                    }
                });
        }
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
                self.note("bookmarked");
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
        let theme = self.theme;
        let mut chosen = None;
        let mut remove = None;
        let mut close = false;
        let mut add_current = false;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Bookmarks")
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(format!("{}", self.bookmark_rows.len()))
                    .size(11.5)
                    .color(theme.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.button("Close").clicked() {
                    close = true;
                }
                if ui.button("Bookmark this page  ·  Ctrl+D").clicked() {
                    add_current = true;
                }
            });
        });
        if self.bookmark_rows.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("No bookmarks yet. Press Ctrl+D on a page.")
                        .size(12.0)
                        .color(theme.text_muted),
                );
            });
        } else {
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .id_salt("nexus-bookmarks")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for bookmark in &self.bookmark_rows {
                        let BookmarkKind::Link { url } = &bookmark.kind else {
                            continue;
                        };
                        ui.horizontal(|ui| {
                            let row = self.panel_row(
                                ui,
                                Icon::Bookmark,
                                &bookmark.title,
                                url.as_str(),
                                "",
                                theme.accent,
                            );
                            if row.clicked() {
                                chosen = Some(url.clone());
                            }
                            if ui.small_button("x").clicked() {
                                remove = Some(bookmark.id);
                            }
                        });
                    }
                });
        }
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
            Ok(()) => self.note("reader mode toggled"),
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
                self.note("picture-in-picture requested; the platform decides");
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
        let message = format!(
            "lite mode: {}",
            if self.config.lite_mode.enabled {
                "on"
            } else {
                "off"
            }
        );
        self.note(message);
    }

    /// Asks the page to report its video and audio elements (and any that a
    /// script adds later); the reply arrives as [`HostEvent::MediaFound`].
    fn scan_media(&mut self, tab: TabId) {
        let script = nexus_ui::media_scan_script();
        let mut result = Ok(());
        self.with_view(Some(tab), |view| {
            result = view.eval(&script);
        });
        if let Err(err) = result {
            self.status = err.to_string();
        }
    }

    /// Fetches `/favicon.ico` for the tab's host once. The download runs on a
    /// short-lived thread; the decoded texture is installed when the bytes come
    /// back through the host bridge. Failures leave the monogram in place.
    fn request_favicon(&mut self, tab: TabId) {
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else {
            return;
        };
        if !matches!(url.scheme(), "http" | "https") {
            return;
        }
        let Some(host) = url.host_str().map(str::to_owned) else {
            return;
        };
        if self.favicons.contains_key(&host) || self.favicon_inflight.contains(&host) {
            return;
        }
        let Ok(icon_url) = url.join("/favicon.ico") else {
            return;
        };
        self.favicon_inflight.insert(host.clone());
        let client = Arc::clone(&self.http_client);
        let bridge = Arc::clone(&self.host);
        let _ = std::thread::Builder::new()
            .name("nexus-favicon".to_owned())
            .spawn(move || {
                let mut request = HttpRequest::get(icon_url);
                request.headers.push((
                    "accept".to_owned(),
                    "image/ico,image/png,image/*".to_owned(),
                ));
                let bytes = match pollster::block_on(client.send(request)) {
                    Ok(response) if response.is_success() && response.body.len() <= 512 * 1024 => {
                        response.body
                    }
                    _ => Vec::new(),
                };
                // Always answer, so the host stops waiting for this host name.
                bridge.push_favicon(host, bytes);
            });
    }

    /// Hands a finished page to every loaded plugin through the OnPageLoad
    /// hook. The reply is not used yet; a plugin that traps is reported in the
    /// status bar instead of failing silently.
    fn notify_plugins(&mut self, tab: TabId) {
        if self.plugins.list().is_empty() {
            return;
        }
        let Some(entry) = self.tabs.get(tab) else {
            return;
        };
        let Some(url) = entry.url.clone() else {
            return;
        };
        let payload = format!(
            "{{\"url\":{},\"title\":{}}}",
            js_quote(url.as_str()),
            js_quote(&entry.title)
        );
        let ids: Vec<nexus_core::PluginId> =
            self.plugins.list().iter().map(|info| info.id).collect();
        for id in ids {
            if let Err(err) = self
                .plugins
                .call(id, PluginHook::OnPageLoad, payload.as_bytes())
            {
                self.status = err.to_string();
            }
        }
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
                self.note(format!("downloading {url} ({id})"));
                self.downloads_open = true;
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn downloads_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let rows = self.downloads.list();
        let mut action: Option<(DownloadIdAction, nexus_core::DownloadId)> = None;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Downloads")
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(format!("{}", rows.len()))
                    .size(11.5)
                    .color(theme.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.button("Close").clicked() {
                    self.downloads_open = false;
                }
            });
        });
        if rows.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("No downloads yet.")
                        .size(12.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }
        egui::ScrollArea::vertical()
            .max_height(170.0)
            .id_salt("nexus-downloads")
            .show(ui, |ui| {
                for row in &rows {
                    let (icon, color) = match &row.state {
                        DownloadState::Completed => (Icon::Check, theme.success),
                        DownloadState::Failed(_) => (Icon::Warning, theme.danger),
                        DownloadState::Paused => (Icon::Pause, theme.warning),
                        DownloadState::Cancelled => (Icon::Stop, theme.text_muted),
                        _ => (Icon::Download, theme.accent),
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        let (slot, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 24.0), egui::Sense::hover());
                        icons::paint(
                            ui.painter(),
                            egui::Rect::from_center_size(slot.center(), egui::vec2(14.0, 14.0)),
                            icon,
                            color,
                            theme.bg_chrome,
                        );
                        let total = row.total;
                        let fraction = match total {
                            Some(total) if total > 0 => {
                                (row.downloaded as f32 / total as f32).clamp(0.0, 1.0)
                            }
                            _ => 0.0,
                        };
                        let (bar, _) =
                            ui.allocate_exact_size(egui::vec2(150.0, 24.0), egui::Sense::hover());
                        let track = egui::Rect::from_min_size(
                            egui::pos2(bar.min.x, bar.center().y - 3.0),
                            egui::vec2(bar.width(), 6.0),
                        );
                        ui.painter().rect_filled(track, 3.0, theme.bg_hover);
                        if fraction > 0.0 {
                            let fill = egui::Rect::from_min_size(
                                track.min,
                                egui::vec2(track.width() * fraction, track.height()),
                            );
                            ui.painter().rect_filled(
                                fill,
                                3.0,
                                if matches!(row.state, DownloadState::Failed(_)) {
                                    theme.danger
                                } else {
                                    color
                                },
                            );
                        }
                        let status_text = match &row.state {
                            DownloadState::Completed => "Completed".to_owned(),
                            DownloadState::Failed(err) => {
                                format!("Failed · {}", fit_title(err, 40))
                            }
                            DownloadState::Paused => "Paused".to_owned(),
                            DownloadState::Cancelled => "Cancelled".to_owned(),
                            _ => "Running".to_owned(),
                        };
                        let size_text = match total {
                            Some(total) => {
                                format!("{}/{} KiB", row.downloaded / 1024, total / 1024)
                            }
                            None => format!("{} KiB", row.downloaded / 1024),
                        };
                        ui.label(
                            egui::RichText::new(status_text)
                                .size(12.0)
                                .color(theme.text),
                        );
                        ui.label(
                            egui::RichText::new(size_text)
                                .size(11.5)
                                .color(theme.text_muted),
                        );
                        if row.speed_bps > 0 {
                            ui.label(
                                egui::RichText::new(format!("{}/s", human_speed(row.speed_bps)))
                                    .size(11.0)
                                    .color(theme.text_muted),
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.add_space(6.0);
                            let active = matches!(
                                row.state,
                                DownloadState::Queued
                                    | DownloadState::Running
                                    | DownloadState::Paused
                            );
                            if active
                                && self
                                    .icon_button(ui, Icon::Close, "Cancel download", true, false)
                                    .clicked()
                            {
                                action = Some((DownloadIdAction::Cancel, row.id));
                            }
                            let toggle = match row.state {
                                DownloadState::Running | DownloadState::Queued => {
                                    Some((Icon::Pause, "Pause", DownloadIdAction::Pause))
                                }
                                DownloadState::Paused => {
                                    Some((Icon::Play, "Resume", DownloadIdAction::Resume))
                                }
                                _ => None,
                            };
                            if let Some((icon, hint, what)) = toggle
                                && self.icon_button(ui, icon, hint, true, false).clicked()
                            {
                                action = Some((what, row.id));
                            }
                        });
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
                self.note("vault unlocked");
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
                self.note("login saved");
                self.vault_username.clear();
                self.vault_save_open = false;
                self.refresh_vault();
            }
            Err(err) => self.status = err.to_string(),
        }
    }

    fn vault_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            let (slot, _) = ui.allocate_exact_size(egui::vec2(18.0, 22.0), egui::Sense::hover());
            icons::paint(
                ui.painter(),
                egui::Rect::from_center_size(slot.center(), egui::vec2(14.0, 14.0)),
                Icon::Vault,
                theme.accent,
                theme.bg_chrome,
            );
            ui.label(
                egui::RichText::new("Vault")
                    .size(13.5)
                    .strong()
                    .color(theme.text),
            );
            if self.vault.is_unlocked() {
                ui.label(
                    egui::RichText::new(format!("{} logins", self.vault_rows.len()))
                        .size(11.5)
                        .color(theme.text_muted),
                );
            } else {
                ui.label(
                    egui::RichText::new("locked")
                        .size(11.5)
                        .color(theme.text_muted),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                if ui.button("Close").clicked() {
                    self.vault_open = false;
                }
                if self.vault.is_unlocked() && ui.button("Lock").clicked() {
                    self.vault.lock();
                    self.vault_rows.clear();
                    self.vault_save_open = false;
                }
            });
        });

        if !self.vault.is_unlocked() {
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("Master password")
                        .size(12.0)
                        .color(theme.text_muted),
                );
                let response = ui.add(
                    egui::TextEdit::singleline(&mut self.vault_master)
                        .password(true)
                        .desired_width(220.0),
                );
                let submitted =
                    response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                if submitted || ui.button("Unlock").clicked() {
                    self.unlock_vault();
                }
            });
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Encrypted on disk with Argon2id + XChaCha20; the master password is never stored.").size(11.5).color(theme.text_muted));
            });
            return;
        }

        ui.horizontal(|ui| {
            ui.add_space(6.0);
            if ui.button("Save this page").clicked() {
                self.vault_save_open = !self.vault_save_open;
            }
        });
        if self.vault_save_open {
            ui.horizontal(|ui| {
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new("User")
                        .size(12.0)
                        .color(theme.text_muted),
                );
                ui.add(egui::TextEdit::singleline(&mut self.vault_username).desired_width(160.0));
                ui.label(
                    egui::RichText::new("Password")
                        .size(12.0)
                        .color(theme.text_muted),
                );
                ui.add(egui::TextEdit::singleline(&mut self.vault_password).password(true));
                if ui.button("Save").clicked() {
                    self.save_credential();
                }
            });
        }

        let mut remove = None;
        if self.vault_rows.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("No logins saved yet.")
                        .size(12.0)
                        .color(theme.text_muted),
                );
            });
        } else {
            egui::ScrollArea::vertical()
                .max_height(150.0)
                .id_salt("nexus-vault")
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for summary in &self.vault_rows {
                        ui.horizontal(|ui| {
                            let origin = summary.origin.as_str();
                            let row = self.panel_row(
                                ui,
                                Icon::Vault,
                                &summary.username,
                                origin,
                                "",
                                theme.text_muted,
                            );
                            let _ = row;
                            if ui.small_button("x").clicked() {
                                remove = Some(summary.id);
                            }
                        });
                    }
                });
        }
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
        self.media.remove(&tab);
        self.external_proxy_tabs.remove(&tab);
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
        let pressure =
            crate::memory::memory_pressure_mb().is_some_and(|rss| rss > self.config.limits.ram_mb);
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

    /// A transient note: shown in the status bar and cleared after four
    /// seconds. Errors keep using `self.status` directly so they stay.
    fn note(&mut self, message: impl Into<String>) {
        self.status = message.into();
        self.status_until = Some(std::time::Instant::now() + std::time::Duration::from_secs(4));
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
        // An external proxy (HTTP or SOCKS5) cannot be chained behind the
        // loopback filter proxy, so a view routed through one is unfiltered
        // and the status bar says so.
        let scope = ProxyScope {
            container: Some(entry.container),
            private,
        };
        let route = self.proxy_router.route(&scope).unwrap_or(ProxyMode::Direct);
        let (proxy, external) = match route {
            ProxyMode::Direct => (self.proxy_url.clone().map(ViewProxy::Http), false),
            ProxyMode::Http { url } => (
                Url::parse(&format!("http://{url}"))
                    .ok()
                    .map(ViewProxy::Http),
                true,
            ),
            ProxyMode::Socks5 { url } => (
                Url::parse(&format!("socks5://{url}"))
                    .ok()
                    .map(ViewProxy::Socks5),
                true,
            ),
            ProxyMode::Tor => (
                Url::parse("socks5://127.0.0.1:9050")
                    .ok()
                    .map(ViewProxy::Socks5),
                true,
            ),
        };
        if external {
            self.external_proxy_tabs.insert(tab);
        } else {
            self.external_proxy_tabs.remove(&tab);
        }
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
            proxy,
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
                let loaded = self.plugins.list();
                self.status = if let Some(problem) = &self.plugin_problem {
                    format!("plugins: {problem}")
                } else if loaded.is_empty() {
                    "extensions: 0 loaded (drop WASM plugins in <profile>/plugins)".to_owned()
                } else {
                    let names: Vec<String> = loaded
                        .iter()
                        .map(|info| format!("{} {}", info.name, info.version))
                        .collect();
                    format!("extensions: {}", names.join(", "))
                };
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
                HostEvent::MediaFound { tab, stream } => {
                    let list = self.media.entry(tab).or_default();
                    if !list.iter().any(|existing| existing.url == stream.url) {
                        let what = match stream.kind {
                            nexus_engine::MediaKind::Video => "video",
                            nexus_engine::MediaKind::Audio => "audio",
                        };
                        list.push(stream);
                        self.note(format!("{what} detected  ·  :pip or the PiP button"));
                    }
                }
                HostEvent::Favicon { host, bytes } => {
                    self.favicon_inflight.remove(&host);
                    if let Ok(image) = image::load_from_memory(&bytes) {
                        let small = image
                            .resize_exact(16, 16, image::imageops::FilterType::Triangle)
                            .to_rgba8();
                        let color =
                            egui::ColorImage::from_rgba_unmultiplied([16, 16], small.as_raw());
                        let texture = self.ctx.load_texture(
                            format!("favicon:{host}"),
                            color,
                            egui::TextureOptions::LINEAR,
                        );
                        self.favicons.insert(host, texture);
                    }
                }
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
                self.notify_plugins(tab);
                self.request_favicon(tab);
                self.scan_media(tab);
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
        ui.painter().rect_filled(area, 0.0, self.theme.bg_window);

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
            ui.painter().text(
                area.center(),
                egui::Align2::CENTER_CENTER,
                "No tabs open. Press Ctrl+T for a new tab.",
                egui::FontId::proportional(14.0),
                self.theme.text_muted,
            );
        } else if self.split.is_some() && self.panes.len() >= 2 {
            // A 1px divider between panes, in the border colour.
            let gap = self.pane_rects(area);
            if let (Some((_, left)), Some((_, right))) = (gap.first(), gap.get(1)) {
                let x = (left.max.x + right.min.x) / 2.0;
                ui.painter().line_segment(
                    [egui::pos2(x, area.min.y), egui::pos2(x, area.max.y)],
                    egui::Stroke::new(1.0, self.theme.border),
                );
            }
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
            // Escape closes the topmost panel; the page keeps its own Escape
            // because the shortcut script does not capture it.
            if self.find_open {
                self.find_open = false;
                self.find_matches = None;
            } else if self.containers_open {
                self.containers_open = false;
            } else if self.split_chooser_open {
                self.split_chooser_open = false;
            } else if self.history_open {
                self.history_open = false;
            } else if self.bookmarks_open {
                self.bookmarks_open = false;
            } else if self.downloads_open {
                self.downloads_open = false;
            } else if self.vault_open {
                self.vault_open = false;
            }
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

    fn tab_strip(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let active = self.tabs.active();
        let vertical = self.config.tabs.layout == TabLayout::Vertical;
        let tabs: Vec<Tab> = self.tabs.tabs().to_vec();
        #[cfg(target_os = "macos")]
        {
            // Room for the native traffic lights in the transparent title bar.
            ui.add_space(26.0);
        }
        if vertical {
            ui.add_space(2.0);
        }
        let scroll = if vertical {
            egui::ScrollArea::vertical().auto_shrink([false, true])
        } else {
            egui::ScrollArea::horizontal().auto_shrink([false, true])
        };
        scroll.id_salt("nexus-tabs").show(ui, |ui| {
            if vertical {
                ui.vertical(|ui| {
                    for tab in &tabs {
                        self.tab_row(ui, tab, active, actions);
                    }
                    self.new_tab_button(ui, actions);
                });
            } else {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    #[cfg(target_os = "macos")]
                    ui.add_space(66.0);
                    for tab in &tabs {
                        self.tab_row(ui, tab, active, actions);
                    }
                    self.new_tab_button(ui, actions);
                });
            }
        });
    }

    /// One tab: favicon slot with a host monogram, title, container stripe and
    /// an underline on the active tab. The whole row is painted by hand so its
    /// hit area is exact and nothing depends on glyph availability.
    /// One tab: favicon slot with a host monogram, title, container stripe and
    /// an underline on the active tab. Painted by hand so the hit area is exact
    /// and nothing depends on glyph availability.
    fn tab_row(
        &mut self,
        ui: &mut egui::Ui,
        tab: &Tab,
        active: Option<TabId>,
        actions: &mut Vec<ShellAction>,
    ) {
        let theme = self.theme;
        let vertical = self.config.tabs.layout == TabLayout::Vertical;
        let sleeping = tab.state == TabState::Suspended;
        let private = self.private_tabs.contains(&tab.id);
        let is_active = Some(tab.id) == active;
        let width = if vertical {
            ui.available_width().max(150.0)
        } else {
            196.0
        };
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::click());
        let close_rect = egui::Rect::from_min_size(
            egui::pos2(rect.max.x - 26.0, rect.center().y - 10.0),
            egui::vec2(20.0, 20.0),
        );
        let painter = ui.painter().clone();

        let hover_t = ui
            .ctx()
            .animate_bool(response.id.with("hover"), response.hovered());
        let fill = if is_active {
            theme.bg_chrome
        } else if hover_t > 0.0 {
            theme.bg_hover.gamma_multiply(hover_t)
        } else {
            egui::Color32::TRANSPARENT
        };
        let body = rect.shrink2(egui::vec2(1.0, 2.0));
        painter.rect_filled(body, 7.0, fill);
        if is_active {
            let underline = if vertical {
                egui::Rect::from_min_size(
                    egui::pos2(body.min.x, body.min.y + 4.0),
                    egui::vec2(3.0, body.height() - 8.0),
                )
            } else {
                egui::Rect::from_min_size(
                    egui::pos2(body.min.x + 8.0, body.max.y - 2.0),
                    egui::vec2(body.width() - 16.0, 2.0),
                )
            };
            painter.rect_filled(underline, 1.0, theme.accent);
        }
        // Container stripe: colour on the edge, title stays readable text.
        if let Some(color) = self.container_color(tab.container) {
            let stripe = egui::Rect::from_min_size(
                body.min + egui::vec2(0.0, 5.0),
                egui::vec2(3.0, body.height() - 10.0),
            );
            painter.rect_filled(stripe, 1.5, color);
        }

        // Favicon slot: monogram of the host on a tinted rounded square.
        let favicon = egui::Rect::from_min_size(
            egui::pos2(body.min.x + 10.0, body.center().y - 8.0),
            egui::vec2(16.0, 16.0),
        );
        if private {
            painter.rect_filled(favicon, 4.0, theme.bg_hover);
            icons::paint(
                &painter,
                favicon.shrink(2.0),
                Icon::Private,
                egui::Color32::from_rgb(0xa8, 0x55, 0xf7),
                theme.bg_hover,
            );
        } else {
            let host = tab.url.as_ref().and_then(Url::host_str).unwrap_or("");
            if let Some(texture) = self.favicons.get(host) {
                painter.image(
                    texture.id(),
                    favicon.shrink(1.0),
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );
            } else {
                let (letter, tint) = monogram(host, theme);
                painter.rect_filled(favicon, 4.0, tint);
                painter.text(
                    favicon.center(),
                    egui::Align2::CENTER_CENTER,
                    letter,
                    egui::FontId::proportional(10.0),
                    egui::Color32::from_white_alpha(235),
                );
            }
        }

        // Title, truncated with an ellipsis that fits the tab.
        let label = tab_label(tab);
        let title_left = favicon.max.x + 7.0;
        let title_right = close_rect.min.x - 4.0;
        let available = (title_right - title_left).max(20.0);
        let max_chars = ((available / 6.4) as usize).max(4);
        let title = fit_title(&label, max_chars);
        let title_color = if sleeping {
            theme.text_muted
        } else {
            theme.text
        };
        let galley = painter.layout_no_wrap(title, egui::FontId::proportional(12.5), title_color);
        let clipped = painter.with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(title_left, body.min.y),
            egui::pos2(title_right, body.max.y),
        ));
        if sleeping {
            let moon = egui::Rect::from_min_size(
                egui::pos2(title_left, body.center().y - 6.0),
                egui::vec2(12.0, 12.0),
            );
            icons::paint(
                &clipped,
                moon,
                Icon::Dark,
                theme.text_muted,
                theme.bg_chrome,
            );
            clipped.galley(
                egui::pos2(title_left + 15.0, body.center().y - galley.size().y / 2.0),
                galley,
                title_color,
            );
        } else {
            clipped.galley(
                egui::pos2(title_left, body.center().y - galley.size().y / 2.0),
                galley,
                title_color,
            );
        }

        // Close button: visible on the active tab or on hover.
        if response.hovered() || is_active {
            let close_hover = ui.rect_contains_pointer(close_rect);
            if close_hover {
                painter.rect_filled(close_rect, 5.0, theme.bg_hover);
            }
            icons::paint(
                &painter,
                close_rect.shrink(5.0),
                Icon::Close,
                if close_hover {
                    theme.text
                } else {
                    theme.text_muted
                },
                theme.bg_chrome,
            );
        }
        if response.clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            if close_rect.contains(pos) {
                actions.push(ShellAction::CloseTab(tab.id));
            } else {
                actions.push(ShellAction::ActivateTab(tab.id));
            }
        }
    }

    /// The round + button after the last tab.
    fn new_tab_button(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let (rect, response) = ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
        let theme = self.theme;
        if response.hovered() {
            ui.painter()
                .rect_filled(rect.shrink(3.0), 6.0, theme.bg_hover);
        }
        icons::paint(
            ui.painter(),
            rect.shrink(8.0),
            Icon::Plus,
            if response.hovered() {
                theme.text
            } else {
                theme.text_muted
            },
            theme.bg_chrome,
        );
        if response.hovered() {
            self.hover_hint = Some("New tab  ·  Ctrl+T".to_owned());
        }
        if response.clicked() {
            actions.push(ShellAction::NewTab);
        }
    }

    /// A 30x30 icon button. `selected` draws the accent-tinted state.
    fn icon_button(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        hint: &str,
        enabled: bool,
        selected: bool,
    ) -> egui::Response {
        let theme = self.theme;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
        let hovered = enabled && response.hovered();
        if hovered || selected {
            ui.painter().rect_filled(
                rect.shrink(2.0),
                7.0,
                if selected {
                    theme.accent.gamma_multiply(0.22)
                } else {
                    theme.bg_hover
                },
            );
        }
        let color = if !enabled {
            theme.text_muted.gamma_multiply(0.45)
        } else if selected {
            theme.accent
        } else if hovered {
            theme.text
        } else {
            theme.text_muted
        };
        icons::paint(ui.painter(), rect.shrink(7.0), icon, color, theme.bg_chrome);
        if hovered {
            self.hover_hint = Some(hint.to_owned());
        }
        response
    }

    /// Leading icon of the omnibox: what the active page's transport is.
    fn security_icon(&self, active: Option<TabId>) -> (Icon, egui::Color32) {
        let theme = self.theme;
        let url = active
            .and_then(|tab| self.tabs.get(tab))
            .and_then(|tab| tab.url.clone());
        match url {
            Some(url) if url.scheme() == "https" => (Icon::Lock, theme.success),
            Some(url) if url.scheme() == "http" => {
                if url.host_str().is_some_and(nexus_core::is_local_host) {
                    (Icon::Globe, theme.text_muted)
                } else {
                    (Icon::Warning, theme.warning)
                }
            }
            _ => (Icon::Globe, theme.text_muted),
        }
    }

    /// A small 22x22 icon button for use inside the omnibox pill.
    fn mini_icon_button(
        &mut self,
        ui: &mut egui::Ui,
        icon: Icon,
        hint: &str,
        selected: bool,
    ) -> egui::Response {
        let theme = self.theme;
        let (rect, response) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), egui::Sense::click());
        if response.hovered() || selected {
            ui.painter().rect_filled(
                rect.shrink(1.0),
                5.0,
                if selected {
                    theme.accent.gamma_multiply(0.22)
                } else {
                    theme.bg_hover
                },
            );
        }
        let color = if selected {
            theme.accent
        } else if response.hovered() {
            theme.text
        } else {
            theme.text_muted
        };
        icons::paint(ui.painter(), rect.shrink(4.0), icon, color, theme.bg_window);
        if response.hovered() {
            self.hover_hint = Some(hint.to_owned());
        }
        response
    }

    /// Toolbar: navigation cluster, omnibox pill with page actions, then the
    /// chrome controls (dark, tabs, split, containers).
    fn toolbar(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let theme = self.theme;
        let active = self.tabs.active();
        let history = active
            .and_then(|tab| self.views.get(&tab))
            .and_then(|view| view.history_state().ok())
            .unwrap_or_default();
        let is_loading = active.is_some_and(|tab| self.loading.contains(&tab));
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.add_space(6.0);
            if self
                .icon_button(
                    ui,
                    Icon::Back,
                    "Back  ·  Alt+Left",
                    history.can_go_back,
                    false,
                )
                .clicked()
                && let Some(tab) = active
            {
                actions.push(ShellAction::Back(tab));
            }
            if self
                .icon_button(
                    ui,
                    Icon::Forward,
                    "Forward  ·  Alt+Right",
                    history.can_go_forward,
                    false,
                )
                .clicked()
                && let Some(tab) = active
            {
                actions.push(ShellAction::Forward(tab));
            }
            let (reload_icon, reload_hint) = if is_loading {
                (Icon::Stop, "Stop loading")
            } else {
                (Icon::Reload, "Reload  ·  Ctrl+R")
            };
            if self
                .icon_button(ui, reload_icon, reload_hint, true, false)
                .clicked()
                && let Some(tab) = active
            {
                if is_loading {
                    actions.push(ShellAction::Stop(tab));
                } else {
                    actions.push(ShellAction::Reload { tab, hard: false });
                }
            }
            ui.add_space(4.0);

            // Omnibox pill.
            let reserved = 268.0;
            let pill_width = (ui.available_width() - reserved).max(200.0);
            let (security, security_color) = self.security_icon(active);
            let border = if self.omnibox_focused {
                theme.accent
            } else {
                theme.border
            };
            egui::Frame::new()
                .fill(theme.bg_window)
                .stroke(egui::Stroke::new(1.0, border))
                .corner_radius(egui::CornerRadius::same(15))
                .inner_margin(egui::Margin::symmetric(10, 4))
                .show(ui, |ui| {
                    ui.set_width(pill_width);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let (slot, _) =
                            ui.allocate_exact_size(egui::vec2(18.0, 22.0), egui::Sense::hover());
                        icons::paint(
                            ui.painter(),
                            egui::Rect::from_center_size(slot.center(), egui::vec2(15.0, 15.0)),
                            security,
                            security_color,
                            theme.bg_window,
                        );
                        let actions_width = 48.0;
                        let text_width = (ui.available_width() - actions_width).max(80.0);
                        let response = ui.add_sized(
                            [text_width, 22.0],
                            egui::TextEdit::singleline(&mut self.omnibox)
                                .frame(egui::Frame::NONE)
                                .hint_text(
                                    egui::RichText::new("Search or enter address")
                                        .color(theme.text_muted),
                                )
                                .text_color(theme.text),
                        );

                        // Arrow keys move through the suggestions; Enter takes the
                        // selected one, or the typed text when none is selected.
                        if !self.suggestions.is_empty() {
                            let (up, down) = ui.input_mut(|input| {
                                (
                                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                                )
                            });
                            let count = self.suggestions.len();
                            if down {
                                self.suggestion_index = Some(match self.suggestion_index {
                                    Some(index) => (index + 1) % count,
                                    None => 0,
                                });
                            }
                            if up {
                                self.suggestion_index = Some(match self.suggestion_index {
                                    Some(0) | None => count - 1,
                                    Some(index) => index - 1,
                                });
                            }
                        }

                        let enter = ui.input(|input| input.key_pressed(egui::Key::Enter));
                        if response.has_focus() {
                            self.omnibox_focused = true;
                        } else if response.lost_focus() {
                            self.omnibox_focused = false;
                        }
                        if response.changed() {
                            self.suggestion_index = None;
                            self.refresh_suggestions();
                        }
                        if enter && (response.has_focus() || response.lost_focus()) {
                            if let Some(index) = self.suggestion_index
                                && let Some(suggestion) = self.suggestions.get(index).cloned()
                            {
                                self.omnibox = suggestion_input(&suggestion);
                                self.suggestion_index = None;
                            }
                            self.submit_omnibox(actions);
                        }

                        if self
                            .mini_icon_button(ui, Icon::Reader, "Reader mode  ·  :reader", false)
                            .clicked()
                            && let Some(tab) = active
                        {
                            self.toggle_reader(tab);
                        }
                        let has_media = active.is_some_and(|tab| {
                            self.media.get(&tab).is_some_and(|list| !list.is_empty())
                        });
                        let pip_hint = if has_media {
                            "Picture-in-picture (media detected)  ·  :pip"
                        } else {
                            "Picture-in-picture  ·  :pip"
                        };
                        if self
                            .mini_icon_button(ui, Icon::Pip, pip_hint, has_media)
                            .clicked()
                            && let Some(tab) = active
                        {
                            self.toggle_pip(tab);
                        }
                    });
                });

            ui.add_space(4.0);
            if self
                .icon_button(
                    ui,
                    Icon::Dark,
                    "Force dark on pages",
                    true,
                    self.config.appearance.force_dark,
                )
                .clicked()
            {
                actions.push(ShellAction::SetForceDark(
                    !self.config.appearance.force_dark,
                ));
            }
            let vertical = self.config.tabs.layout == TabLayout::Vertical;
            if self
                .icon_button(ui, Icon::Tabs, "Vertical tab strip", true, vertical)
                .clicked()
            {
                actions.push(ShellAction::SetLayout(if vertical {
                    TabLayout::Horizontal
                } else {
                    TabLayout::Vertical
                }));
            }
            let split = self.split.is_some();
            if self
                .icon_button(ui, Icon::Split, "Split view", true, split)
                .clicked()
            {
                match active {
                    Some(tab) if split => actions.push(ShellAction::CloseSplit(tab)),
                    Some(_) => self.split_chooser_open = !self.split_chooser_open,
                    None => self.status = "no tab to split".to_owned(),
                }
            }
            self.container_button(ui, active);
        });
    }

    /// Container chip: a dot in the container's colour plus its name.
    fn container_button(&mut self, ui: &mut egui::Ui, active: Option<TabId>) {
        let theme = self.theme;
        let current = active
            .and_then(|tab| self.container_of(tab))
            .unwrap_or(DEFAULT_CONTAINER);
        let name = self
            .containers
            .iter()
            .find(|container| container.id == current)
            .map_or_else(|| "Default".to_owned(), |container| container.name.clone());
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(104.0, 30.0), egui::Sense::click());
        if response.hovered() || self.containers_open {
            ui.painter()
                .rect_filled(rect.shrink(2.0), 7.0, theme.bg_hover);
        }
        let dot_color = self.container_color(current).unwrap_or(theme.text_muted);
        icons::paint(
            ui.painter(),
            egui::Rect::from_center_size(
                egui::pos2(rect.min.x + 14.0, rect.center().y),
                egui::vec2(14.0, 14.0),
            ),
            Icon::Container,
            dot_color,
            theme.bg_chrome,
        );
        let short = fit_title(&name, 9);
        ui.painter().text(
            egui::pos2(rect.min.x + 26.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            short,
            egui::FontId::proportional(12.5),
            theme.text,
        );
        if response.hovered() {
            self.hover_hint = Some(format!("Containers  ·  {name}"));
        }
        if response.clicked() {
            self.containers_open = !self.containers_open;
        }
    }

    fn refresh_suggestions(&mut self) {
        let candidates = self.omnibox_candidates();
        self.suggestions = rank_suggestions(&self.omnibox, candidates, 6);
        self.suggestion_index = None;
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
        self.suggestion_index = None;
        actions.push(ShellAction::Navigate { tab, input });
    }

    /// Suggestions, drawn as a panel rather than a floating area: a native view
    /// paints over anything that overlaps it, so an area under the toolbar would
    /// simply be invisible.
    /// Suggestions under the toolbar. A panel, not a floating list: the native
    /// view would paint over anything overlapping the page.
    fn suggestion_panel(&mut self, ui: &mut egui::Ui, actions: &mut Vec<ShellAction>) {
        let theme = self.theme;
        let mut chosen = None;
        egui::ScrollArea::vertical()
            .max_height(184.0)
            .id_salt("nexus-suggestions")
            .show(ui, |ui| {
                let count = self.suggestions.len();
                for (index, suggestion) in self.suggestions.iter().enumerate() {
                    let selected = self.suggestion_index == Some(index)
                        || (count == 1 && self.suggestion_index.is_none() && false);
                    let (rect, response) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 30.0),
                        egui::Sense::click(),
                    );
                    let hovered = response.hovered();
                    if hovered || selected {
                        ui.painter().rect_filled(
                            rect.shrink2(egui::vec2(0.0, 1.0)),
                            6.0,
                            theme.bg_hover,
                        );
                    }
                    let icon = match suggestion.kind {
                        SuggestionKind::Command => Icon::Find,
                        SuggestionKind::Bookmark => Icon::Bookmark,
                        _ => Icon::Globe,
                    };
                    icons::paint(
                        ui.painter(),
                        egui::Rect::from_center_size(
                            egui::pos2(rect.min.x + 18.0, rect.center().y),
                            egui::vec2(14.0, 14.0),
                        ),
                        icon,
                        if selected {
                            theme.accent
                        } else {
                            theme.text_muted
                        },
                        theme.bg_chrome,
                    );
                    ui.painter().text(
                        egui::pos2(rect.min.x + 34.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &suggestion.title,
                        egui::FontId::proportional(13.0),
                        theme.text,
                    );
                    ui.painter().text(
                        egui::pos2(rect.min.x + 250.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        &suggestion.subtitle,
                        egui::FontId::proportional(12.0),
                        theme.text_muted,
                    );
                    if response.clicked() {
                        chosen = Some(suggestion_input(suggestion));
                    }
                }
            });
        if let Some(text) = chosen {
            self.omnibox = text.clone();
            self.suggestions.clear();
            self.suggestion_index = None;
            if let Some(tab) = self.tabs.active() {
                actions.push(ShellAction::Navigate { tab, input: text });
            }
        }
    }

    /// Container switcher, also a panel: opening a tab is a tab action, and the
    /// menu machinery would be hidden behind the view anyway.
    /// Container switcher: chips for Default, each container, a private tab and
    /// a new container.
    fn container_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let entries: Vec<(ContainerId, String, egui::Color32)> = self
            .containers
            .iter()
            .map(|container| {
                (
                    container.id,
                    container.name.clone(),
                    self.container_color(container.id)
                        .unwrap_or(theme.text_muted),
                )
            })
            .collect();
        let mut chosen = None;
        let mut create = false;
        let mut close = false;
        let mut private = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(4.0);
            if ui.button("Default").clicked() {
                chosen = Some(DEFAULT_CONTAINER);
            }
            for (id, name, color) in &entries {
                let text = egui::RichText::new(format!("● {name}"))
                    .color(*color)
                    .strong();
                if ui.button(text).clicked() {
                    chosen = Some(*id);
                }
            }
            let private_text = egui::RichText::new("◐ Private tab");
            let _ = private_text;
            if ui.button("Private tab").clicked() {
                private = true;
            }
            if ui.button("+ New container").clicked() {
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

    /// Chooses the second pane of a split from the open tabs.
    fn split_chooser_panel(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let active = self.tabs.active();
        let candidates: Vec<(TabId, String)> = self
            .tabs
            .tabs()
            .iter()
            .filter(|tab| Some(tab.id) != active)
            .map(|tab| (tab.id, tab_label(tab)))
            .collect();
        let mut chosen = None;
        let mut close = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Split with:")
                    .size(12.0)
                    .color(theme.text_muted),
            );
            if candidates.is_empty() {
                ui.label(
                    egui::RichText::new("open a second tab first")
                        .size(12.0)
                        .color(theme.text_muted),
                );
            }
            for (id, label) in &candidates {
                if ui.button(fit_title(label, 22)).clicked() {
                    chosen = Some(*id);
                }
            }
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        if let Some(secondary) = chosen
            && let Some(primary) = active
        {
            self.split_chooser_open = false;
            self.apply(nexus_ui::ShellAction::SplitWith {
                primary,
                secondary,
                axis: SplitAxis::Columns,
            });
        } else if close {
            self.split_chooser_open = false;
        }
    }

    /// One row in a panel: icon, title, muted detail, muted trailing text.
    fn panel_row(
        &self,
        ui: &mut egui::Ui,
        icon: Icon,
        title: &str,
        detail: &str,
        trailing: &str,
        color: egui::Color32,
    ) -> egui::Response {
        let theme = self.theme;
        let (rect, response) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
        if response.hovered() {
            ui.painter()
                .rect_filled(rect.shrink2(egui::vec2(2.0, 1.0)), 6.0, theme.bg_hover);
        }
        let painter = ui.painter().clone();
        icons::paint(
            &painter,
            egui::Rect::from_center_size(
                egui::pos2(rect.min.x + 18.0, rect.center().y),
                egui::vec2(14.0, 14.0),
            ),
            icon,
            color,
            theme.bg_chrome,
        );
        let clipped = painter.with_clip_rect(egui::Rect::from_min_max(
            egui::pos2(rect.min.x + 34.0, rect.min.y),
            egui::pos2(rect.max.x - 120.0, rect.max.y),
        ));
        clipped.text(
            egui::pos2(rect.min.x + 34.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            title,
            egui::FontId::proportional(13.0),
            theme.text,
        );
        if !detail.is_empty() {
            painter.text(
                egui::pos2(
                    rect.min.x + (rect.width() * 0.55).max(280.0),
                    rect.center().y,
                ),
                egui::Align2::LEFT_CENTER,
                detail,
                egui::FontId::proportional(12.0),
                theme.text_muted,
            );
        }
        if !trailing.is_empty() {
            painter.text(
                egui::pos2(rect.max.x - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                trailing,
                egui::FontId::proportional(11.0),
                theme.text_muted,
            );
        }
        response
    }

    /// Find bar: field, match count, previous/next and close.
    fn find_bar(&mut self, ui: &mut egui::Ui, _actions: &mut Vec<ShellAction>) {
        let theme = self.theme;
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Find")
                    .size(12.0)
                    .color(theme.text_muted),
            );
            let response = ui.add(
                egui::TextEdit::singleline(&mut self.find_query)
                    .hint_text(egui::RichText::new("text on this page").color(theme.text_muted))
                    .desired_width(260.0),
            );
            let submitted =
                response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            if submitted && let Some(tab) = self.tabs.active() {
                let query = self.find_query.clone();
                self.run_find(tab, &query, false, false);
            }
            match self.find_matches {
                Some(0) => {
                    ui.label(
                        egui::RichText::new("no matches")
                            .size(12.0)
                            .color(theme.danger),
                    );
                }
                Some(count) => {
                    ui.label(
                        egui::RichText::new(format!("{count} matches"))
                            .size(12.0)
                            .color(theme.text_muted),
                    );
                }
                None => {}
            }
            if self
                .icon_button(ui, Icon::ChevronLeft, "Previous match", true, false)
                .clicked()
                && let Some(tab) = self.tabs.active()
            {
                let query = self.find_query.clone();
                self.run_find(tab, &query, true, false);
            }
            if self
                .icon_button(ui, Icon::ChevronRight, "Next match", true, false)
                .clicked()
                && let Some(tab) = self.tabs.active()
            {
                let query = self.find_query.clone();
                self.run_find(tab, &query, false, false);
            }
            if self
                .icon_button(ui, Icon::Close, "Close find  ·  Esc", true, false)
                .clicked()
            {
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

    /// Status bar: transient note or hint on the left, filter pill and engine
    /// name on the right.
    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let capabilities = nexus_engine::wry_backend::capabilities();
        let stats = self.filter.stats();
        let blocked = self.proxy.as_ref().map_or(0, FilteringProxy::blocked);
        let left = if let Some(hint) = &self.hover_hint {
            (hint.clone(), theme.text_muted)
        } else {
            (self.status.clone(), theme.text_muted)
        };
        ui.horizontal(|ui| {
            ui.add_space(4.0);
            ui.label(egui::RichText::new(&left.0).size(11.5).color(left.1));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(capabilities.name)
                        .size(11.0)
                        .color(theme.text_muted.gamma_multiply(0.8)),
                );
                let (text, color) = match (&self.filter_problem, self.proxy.is_some()) {
                    (Some(problem), _) => (format!("filter off: {problem}"), theme.warning),
                    (None, true) if capabilities.request_interception => (
                        format!("in-engine filter · {} rules", stats.rules),
                        theme.success,
                    ),
                    (None, true) => (
                        format!("{} rules · {blocked} blocked", stats.rules),
                        theme.text_muted,
                    ),
                    (None, false) => ("filtering off".to_owned(), theme.warning),
                };
                egui::Frame::new()
                    .fill(theme.bg_hover)
                    .corner_radius(egui::CornerRadius::same(9))
                    .inner_margin(egui::Margin::symmetric(8, 2))
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new(text).size(11.0).color(color));
                    });
            });
        });
    }
}

impl eframe::App for Browser {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(target_os = "macos")]
        frame.set_traffic_lights_position(&ctx, egui::Rangef::new(0.0, 30.0), 14.0);
        #[cfg(not(target_os = "macos"))]
        let _ = &frame;
        self.hover_hint = None;
        if let Some(until) = self.status_until
            && std::time::Instant::now() >= until
        {
            self.status.clear();
            self.status_until = None;
        }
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
        let theme = self.theme;
        let chrome = egui::Frame::new()
            .fill(theme.bg_chrome)
            .inner_margin(egui::Margin::symmetric(6, 3));

        let vertical = self.config.tabs.layout == TabLayout::Vertical;
        if vertical {
            egui::Panel::left("nexus-tabs")
                .resizable(true)
                .default_size(220.0)
                .frame(chrome)
                .show(ui, |ui| self.tab_strip(ui, &mut actions));
        } else {
            egui::Panel::top("nexus-tabs")
                .frame(
                    egui::Frame::new()
                        .fill(theme.bg_chrome)
                        .inner_margin(egui::Margin::symmetric(6, 2)),
                )
                .show(ui, |ui| self.tab_strip(ui, &mut actions));
        }
        egui::Panel::top("nexus-toolbar")
            .frame(chrome)
            .show(ui, |ui| self.toolbar(ui, &mut actions));
        if self.containers_open {
            egui::Panel::top("nexus-containers")
                .frame(chrome)
                .show(ui, |ui| self.container_panel(ui));
        }
        if self.split_chooser_open {
            egui::Panel::top("nexus-split")
                .frame(chrome)
                .show(ui, |ui| self.split_chooser_panel(ui));
        }
        if !self.suggestions.is_empty() {
            egui::Panel::top("nexus-suggestions")
                .frame(chrome)
                .show(ui, |ui| self.suggestion_panel(ui, &mut actions));
        }
        if self.history_open {
            egui::Panel::top("nexus-history")
                .frame(chrome)
                .show(ui, |ui| self.history_panel(ui, &mut actions));
        }
        if self.bookmarks_open {
            egui::Panel::top("nexus-bookmarks")
                .frame(chrome)
                .show(ui, |ui| self.bookmarks_panel(ui, &mut actions));
        }
        if self.downloads_open {
            egui::Panel::top("nexus-downloads")
                .frame(chrome)
                .show(ui, |ui| self.downloads_panel(ui));
        }
        if self.vault_open {
            egui::Panel::top("nexus-vault")
                .frame(chrome)
                .show(ui, |ui| self.vault_panel(ui));
        }
        if self.find_open {
            egui::Panel::top("nexus-find")
                .frame(chrome)
                .show(ui, |ui| self.find_bar(ui, &mut actions));
        }
        egui::Panel::bottom("nexus-status")
            .frame(
                egui::Frame::new()
                    .fill(theme.bg_chrome)
                    .inner_margin(egui::Margin::symmetric(6, 2)),
            )
            .show(ui, |ui| self.status_bar(ui));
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

/// Monogram and tint for a tab's favicon slot, derived from its host.
fn monogram(host: &str, _theme: Theme) -> (String, egui::Color32) {
    const PALETTE: [(u8, u8, u8); 8] = [
        (0x3B, 0x82, 0xF6),
        (0x8B, 0x5C, 0xF6),
        (0xEC, 0x48, 0x99),
        (0xEF, 0x44, 0x44),
        (0xF5, 0x9E, 0x0B),
        (0x10, 0xB9, 0x81),
        (0x14, 0xB8, 0xA6),
        (0x06, 0xB6, 0xD4),
    ];
    let host = host.strip_prefix("www.").unwrap_or(host);
    let letter = host
        .chars()
        .find(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase().to_string())
        .unwrap_or_else(|| "·".to_owned());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in host.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let (r, g, b) = PALETTE[(hash as usize) % PALETTE.len()];
    (letter, egui::Color32::from_rgb(r, g, b))
}

/// Truncates a title to `max_chars`, marking the cut with an ellipsis.
fn fit_title(label: &str, max_chars: usize) -> String {
    let count = label.chars().count();
    if count <= max_chars {
        return label.to_owned();
    }
    let keep = max_chars.saturating_sub(1).max(1);
    let mut short: String = label.chars().take(keep).collect();
    short.push('…');
    short
}

/// What to put in the omnibox when a suggestion is chosen: commands are typed
/// as commands, everything else is a URL.
fn suggestion_input(suggestion: &Suggestion) -> String {
    match suggestion.kind {
        SuggestionKind::Command => suggestion.title.clone(),
        _ => suggestion.subtitle.clone(),
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// History section label: Today, Yesterday or Earlier.
fn history_bucket(visited_ms: u64, now_ms: u64) -> &'static str {
    let age_hours = now_ms.saturating_sub(visited_ms) / 3_600_000;
    match age_hours {
        0..=23 => "Today",
        24..=47 => "Yesterday",
        _ => "Earlier",
    }
}

/// `HH:MM` local-ish time for a history row, or the date for older visits.
fn short_time(visited_ms: u64) -> String {
    let now = now_ms();
    let age = now.saturating_sub(visited_ms);
    let minutes = age / 60_000;
    if minutes < 1 {
        "just now".to_owned()
    } else if minutes < 60 {
        format!("{minutes} min ago")
    } else if minutes < 60 * 24 {
        format!("{} h ago", minutes / 60)
    } else {
        format!("{} d ago", minutes / (60 * 24))
    }
}

/// Human readable throughput: `512 B/s`, `14 KiB/s`, `2.1 MiB/s`.
fn human_speed(bytes_per_second: u64) -> String {
    if bytes_per_second < 1024 {
        format!("{bytes_per_second} B/s")
    } else if bytes_per_second < 1024 * 1024 {
        format!("{} KiB/s", bytes_per_second / 1024)
    } else {
        format!("{:.1} MiB/s", bytes_per_second as f64 / (1024.0 * 1024.0))
    }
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
    fn chrome_helpers_behave() {
        assert_eq!(fit_title("NexusRust browser", 8), "NexusRu…");
        assert_eq!(fit_title("short", 8), "short");
        assert_eq!(human_speed(512), "512 B/s");
        assert_eq!(human_speed(2048), "2 KiB/s");
        assert_eq!(human_speed(3 * 1024 * 1024), "3.0 MiB/s");
        let now = 100_000_000_000u64;
        assert_eq!(history_bucket(now - 3_600_000, now), "Today");
        assert_eq!(history_bucket(now - 30 * 3_600_000, now), "Yesterday");
        assert_eq!(history_bucket(now - 100 * 3_600_000, now), "Earlier");
        let command = Suggestion::new(SuggestionKind::Command, ":history", "Visit history");
        assert_eq!(suggestion_input(&command), ":history");
        let page = Suggestion::new(SuggestionKind::OpenTab, "Example", "https://example.com/");
        assert_eq!(suggestion_input(&page), "https://example.com/");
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
