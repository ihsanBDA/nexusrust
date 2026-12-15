//! Pure tab state machine: opening, closing, activating, grouping and
//! suspending tabs.
//!
//! The manager holds no engine handle and does no I/O, so every rule here is
//! testable without a window. `nexus-engine` maps a [`TabId`] to a live web
//! view; `nexus-ui` renders what this type reports.

use std::time::Duration;

use url::Url;

use crate::error::TabError;
use crate::ids::{ContainerId, GroupId, IdAllocator, ProfileId, TabId};

/// Lifecycle state of one tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabState {
    /// The visible tab.
    Active,
    /// Loaded and running in the background.
    Background,
    /// Process released; the engine must restore it before use.
    Suspended,
}

/// One tab.
#[derive(Debug, Clone, PartialEq)]
pub struct Tab {
    /// Stable identifier.
    pub id: TabId,
    /// Owning profile.
    pub profile: ProfileId,
    /// Storage partition; tabs in different containers never share cookies.
    pub container: ContainerId,
    /// Tab group, if any.
    pub group: Option<GroupId>,
    /// Document title, empty until the engine reports one.
    pub title: String,
    /// Current document, `None` for a new tab page.
    pub url: Option<Url>,
    /// Lifecycle state.
    pub state: TabState,
    /// Pinned tabs are never suspended by default.
    pub pinned: bool,
    /// Audible tabs are never suspended: silencing is a user action.
    pub audible: bool,
    /// Monotonic milliseconds of the last activation.
    pub last_active_ms: u64,
}

/// A run of adjacent tabs on the same host, Safari/Opera style.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TabIsland {
    /// Host key, `None` for new tab pages and other hostless tabs.
    pub host: Option<String>,
    /// Tabs in strip order.
    pub tabs: Vec<TabId>,
}

/// Owns tab order, the active tab and suspension decisions.
#[derive(Debug)]
pub struct TabManager {
    tabs: Vec<Tab>,
    active: Option<TabId>,
    ids: IdAllocator,
    capacity: usize,
}

impl TabManager {
    /// Builds an empty manager with a hard tab cap.
    pub fn new(capacity: usize) -> Result<Self, TabError> {
        if capacity == 0 {
            return Err(TabError::ZeroCapacity);
        }
        Ok(Self {
            tabs: Vec::new(),
            active: None,
            ids: IdAllocator::default(),
            capacity,
        })
    }

    /// Opens a tab at the end of the strip and activates it.
    ///
    /// The previously active tab becomes [`TabState::Background`].
    pub fn open(
        &mut self,
        profile: ProfileId,
        container: ContainerId,
        url: Option<Url>,
        now_ms: u64,
    ) -> Result<TabId, TabError> {
        if self.tabs.len() >= self.capacity {
            return Err(TabError::Limit(self.capacity));
        }
        let raw = self
            .ids
            .allocate()
            .map_err(|_| TabError::Limit(self.capacity))?;
        let id = TabId::new(raw);
        self.deactivate_current();
        self.tabs.push(Tab {
            id,
            profile,
            container,
            group: None,
            title: String::new(),
            url,
            state: TabState::Active,
            pinned: false,
            audible: false,
            last_active_ms: now_ms,
        });
        self.active = Some(id);
        Ok(id)
    }

    /// Closes a tab. If it was active, the neighbour at the same index (else
    /// the previous one) becomes active.
    pub fn close(&mut self, id: TabId) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs.remove(index);
        if self.active == Some(id) {
            self.active = None;
            if !self.tabs.is_empty() {
                let next = index.min(self.tabs.len() - 1);
                let tab = &mut self.tabs[next];
                tab.state = TabState::Active;
                self.active = Some(tab.id);
            }
        }
        Ok(())
    }

    /// Activates a tab and stamps its last-active time. A suspended tab is
    /// resumed by the caller through the engine.
    pub fn activate(&mut self, id: TabId, now_ms: u64) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        if self.active == Some(id) {
            self.tabs[index].last_active_ms = now_ms;
            return Ok(());
        }
        self.deactivate_current();
        let tab = &mut self.tabs[index];
        tab.state = TabState::Active;
        tab.last_active_ms = now_ms;
        self.active = Some(id);
        Ok(())
    }

    /// Marks a tab suspended after the engine released it.
    pub fn mark_suspended(&mut self, id: TabId) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        if self.active == Some(id) {
            // Suspending the visible tab is a caller bug, not a user action.
            return Err(TabError::Unknown(id));
        }
        self.tabs[index].state = TabState::Suspended;
        Ok(())
    }

    /// Marks a suspended tab live again.
    pub fn mark_resumed(&mut self, id: TabId, now_ms: u64) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        let tab = &mut self.tabs[index];
        if tab.state == TabState::Suspended {
            tab.state = TabState::Background;
            tab.last_active_ms = now_ms;
        }
        Ok(())
    }

    /// Tabs that may be suspended now: background, not pinned, not audible,
    /// not already suspended, and idle for at least `idle`.
    ///
    /// Pure: it does not change state. The caller suspends the engine views,
    /// then calls [`Self::mark_suspended`].
    #[must_use]
    pub fn suspend_candidates(
        &self,
        now_ms: u64,
        idle: Duration,
        suspend_pinned: bool,
    ) -> Vec<TabId> {
        let idle_ms = u64::try_from(idle.as_millis()).unwrap_or(u64::MAX);
        self.tabs
            .iter()
            .filter(|tab| {
                tab.state == TabState::Background
                    && (suspend_pinned || !tab.pinned)
                    && !tab.audible
                    && now_ms.saturating_sub(tab.last_active_ms) >= idle_ms
            })
            .map(|tab| tab.id)
            .collect()
    }

    /// Moves a tab to `index`, clamped to the last position.
    pub fn move_to(&mut self, id: TabId, index: usize) -> Result<(), TabError> {
        let from = self.position(id).ok_or(TabError::Unknown(id))?;
        let to = index.min(self.tabs.len() - 1);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        Ok(())
    }

    /// Assigns or clears a tab group.
    pub fn set_group(&mut self, id: TabId, group: Option<GroupId>) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs[index].group = group;
        Ok(())
    }

    /// Sets the document title.
    pub fn set_title(&mut self, id: TabId, title: String) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs[index].title = title;
        Ok(())
    }

    /// Sets the current document after a navigation commits.
    pub fn set_url(&mut self, id: TabId, url: Url) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs[index].url = Some(url);
        Ok(())
    }

    /// Toggles the pin flag.
    pub fn set_pinned(&mut self, id: TabId, pinned: bool) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs[index].pinned = pinned;
        Ok(())
    }

    /// Reports whether a tab is making sound; audible tabs are not suspended.
    pub fn set_audible(&mut self, id: TabId, audible: bool) -> Result<(), TabError> {
        let index = self.position(id).ok_or(TabError::Unknown(id))?;
        self.tabs[index].audible = audible;
        Ok(())
    }

    /// All tabs in strip order.
    #[must_use]
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The active tab, if any.
    #[must_use]
    pub fn active(&self) -> Option<TabId> {
        self.active
    }

    /// Looks a tab up.
    #[must_use]
    pub fn get(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    /// Groups adjacent tabs by host. A hostless tab forms its own island.
    #[must_use]
    pub fn islands(&self) -> Vec<TabIsland> {
        let mut islands: Vec<TabIsland> = Vec::new();
        for tab in &self.tabs {
            let host = tab
                .url
                .as_ref()
                .and_then(Url::host_str)
                .map(str::to_ascii_lowercase);
            match islands.last_mut() {
                Some(last) if last.host == host && host.is_some() => last.tabs.push(tab.id),
                _ => islands.push(TabIsland {
                    host,
                    tabs: vec![tab.id],
                }),
            }
        }
        islands
    }

    fn deactivate_current(&mut self) {
        if let Some(active) = self.active {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == active) {
                if tab.state == TabState::Active {
                    tab.state = TabState::Background;
                }
            }
        }
    }

    fn position(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manager() -> TabManager {
        TabManager::new(8).expect("capacity 8 is valid")
    }

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    fn profile() -> ProfileId {
        ProfileId::new(1)
    }

    fn container() -> ContainerId {
        ContainerId::new(1)
    }

    #[test]
    fn zero_capacity_is_rejected() {
        assert_eq!(
            TabManager::new(0).expect_err("zero is invalid"),
            TabError::ZeroCapacity
        );
    }

    #[test]
    fn opening_activates_the_new_tab_and_backgrounds_the_old() {
        let mut tabs = manager();
        let first = tabs.open(profile(), container(), None, 0).expect("open");
        let second = tabs.open(profile(), container(), None, 10).expect("open");

        assert_eq!(tabs.active(), Some(second));
        assert_eq!(tabs.get(first).map(|t| t.state), Some(TabState::Background));
        assert_eq!(tabs.get(second).map(|t| t.state), Some(TabState::Active));
    }

    #[test]
    fn capacity_is_enforced() {
        let mut tabs = TabManager::new(2).expect("valid");
        tabs.open(profile(), container(), None, 0).expect("first");
        tabs.open(profile(), container(), None, 0).expect("second");
        assert_eq!(
            tabs.open(profile(), container(), None, 0)
                .expect_err("cap reached"),
            TabError::Limit(2)
        );
    }

    #[test]
    fn closing_the_active_tab_activates_its_neighbour() {
        let mut tabs = manager();
        let first = tabs.open(profile(), container(), None, 0).expect("open");
        let second = tabs.open(profile(), container(), None, 0).expect("open");
        let third = tabs.open(profile(), container(), None, 0).expect("open");
        assert_eq!(tabs.active(), Some(third));

        tabs.close(third).expect("close");
        assert_eq!(tabs.active(), Some(second));
        assert_eq!(tabs.get(second).map(|t| t.state), Some(TabState::Active));
        assert_eq!(tabs.tabs().len(), 2);
        assert!(tabs.get(first).is_some());
    }

    #[test]
    fn closing_the_last_tab_leaves_no_active_tab() {
        let mut tabs = manager();
        let only = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.close(only).expect("close");
        assert_eq!(tabs.active(), None);
        assert!(tabs.tabs().is_empty());
    }

    #[test]
    fn closing_an_unknown_tab_is_an_error() {
        let mut tabs = manager();
        assert_eq!(
            tabs.close(TabId::new(99)).expect_err("unknown tab"),
            TabError::Unknown(TabId::new(99))
        );
    }

    #[test]
    fn only_idle_background_tabs_are_suspend_candidates() {
        let mut tabs = manager();
        let idle = tabs.open(profile(), container(), None, 0).expect("open");
        let _active = tabs
            .open(profile(), container(), None, 20_000)
            .expect("open");

        let candidates = tabs.suspend_candidates(20_000, Duration::from_secs(15), false);
        assert_eq!(candidates, vec![idle]);
    }

    #[test]
    fn pinned_and_audible_tabs_are_not_suspended() {
        let mut tabs = manager();
        let pinned = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.set_pinned(pinned, true).expect("pin");
        let audible = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.set_audible(audible, true).expect("audible");
        let _active = tabs
            .open(profile(), container(), None, 60_000)
            .expect("open");

        assert!(
            tabs.suspend_candidates(60_000, Duration::from_secs(1), false)
                .is_empty()
        );
        assert_eq!(
            tabs.suspend_candidates(60_000, Duration::from_secs(1), true),
            vec![pinned]
        );
    }

    #[test]
    fn suspended_tab_is_not_a_candidate_twice() {
        let mut tabs = manager();
        let idle = tabs.open(profile(), container(), None, 0).expect("open");
        let _active = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.mark_suspended(idle).expect("suspend");
        assert!(
            tabs.suspend_candidates(60_000, Duration::from_secs(1), false)
                .is_empty()
        );
    }

    #[test]
    fn active_tab_cannot_be_marked_suspended() {
        let mut tabs = manager();
        let active = tabs.open(profile(), container(), None, 0).expect("open");
        assert!(tabs.mark_suspended(active).is_err());
    }

    #[test]
    fn resuming_returns_a_tab_to_background() {
        let mut tabs = manager();
        let idle = tabs.open(profile(), container(), None, 0).expect("open");
        let _active = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.mark_suspended(idle).expect("suspend");
        tabs.mark_resumed(idle, 5_000).expect("resume");
        assert_eq!(tabs.get(idle).map(|t| t.state), Some(TabState::Background));
        assert_eq!(tabs.get(idle).map(|t| t.last_active_ms), Some(5_000));
    }

    #[test]
    fn moving_a_tab_clamps_to_the_end() {
        let mut tabs = manager();
        let first = tabs.open(profile(), container(), None, 0).expect("open");
        let second = tabs.open(profile(), container(), None, 0).expect("open");
        tabs.move_to(first, 99).expect("move");
        assert_eq!(
            tabs.tabs().iter().map(|t| t.id).collect::<Vec<_>>(),
            vec![second, first]
        );
    }

    #[test]
    fn islands_group_adjacent_same_host_tabs() {
        let mut tabs = manager();
        let a1 = tabs
            .open(profile(), container(), Some(url("https://a.example/1")), 0)
            .expect("open");
        let a2 = tabs
            .open(profile(), container(), Some(url("https://a.example/2")), 0)
            .expect("open");
        let b1 = tabs
            .open(profile(), container(), Some(url("https://b.example/")), 0)
            .expect("open");
        let blank = tabs.open(profile(), container(), None, 0).expect("open");

        let islands = tabs.islands();
        assert_eq!(islands.len(), 3);
        assert_eq!(islands[0].tabs, vec![a1, a2]);
        assert_eq!(islands[0].host.as_deref(), Some("a.example"));
        assert_eq!(islands[1].tabs, vec![b1]);
        assert_eq!(islands[2].tabs, vec![blank]);
        assert_eq!(islands[2].host, None);
    }

    #[test]
    fn hostless_tabs_do_not_merge_into_one_island() {
        let mut tabs = manager();
        let one = tabs.open(profile(), container(), None, 0).expect("open");
        let two = tabs.open(profile(), container(), None, 0).expect("open");
        let islands = tabs.islands();
        assert_eq!(islands.len(), 2);
        assert_eq!(islands[0].tabs, vec![one]);
        assert_eq!(islands[1].tabs, vec![two]);
    }
}
