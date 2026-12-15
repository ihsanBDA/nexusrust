//! Browser-wide event bus.
//!
//! Producers (engine, network, storage, extensions) emit events; consumers (UI,
//! session persistence, resource limiter) subscribe. The bus is synchronous and
//! must not block: a listener that needs async work hands it to its own worker.

use std::sync::{Arc, Mutex};

use url::Url;

use crate::ids::{ContainerId, DownloadId, ProfileId, TabId};
use crate::policy::{BlockReason, ResourceKind};

/// Terminal state of one navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationOutcome {
    /// The document loaded.
    Loaded,
    /// The request was refused before it reached the network.
    Blocked(BlockReason),
    /// The engine reported an error, for example a TLS failure.
    Failed(String),
}

/// Something that happened in the browser.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserEvent {
    /// A tab was created and is now the active tab.
    TabOpened {
        tab: TabId,
        profile: ProfileId,
        container: ContainerId,
    },
    /// A tab was closed.
    TabClosed { tab: TabId },
    /// The active tab changed.
    TabActivated { tab: TabId },
    /// A tab's process and memory were released.
    TabSuspended { tab: TabId },
    /// A suspended tab was restored.
    TabResumed { tab: TabId },
    /// A tab changed position in the tab strip.
    TabMoved { tab: TabId, index: usize },
    /// A tab was assigned to a group, or removed from one with `None`.
    TabGrouped {
        tab: TabId,
        group: Option<crate::ids::GroupId>,
    },
    /// A navigation started.
    NavigationStarted { tab: TabId, url: Url },
    /// A navigation finished, successfully or not.
    NavigationFinished {
        tab: TabId,
        url: Url,
        outcome: NavigationOutcome,
    },
    /// A request was blocked before it was sent.
    RequestBlocked {
        tab: Option<TabId>,
        url: Url,
        kind: ResourceKind,
        reason: BlockReason,
    },
    /// The document title changed.
    TitleChanged { tab: TabId, title: String },
    /// A download was created.
    DownloadStarted { download: DownloadId },
    /// A download made progress.
    DownloadProgress {
        download: DownloadId,
        downloaded: u64,
        total: Option<u64>,
    },
    /// A download reached a terminal state.
    DownloadFinished {
        download: DownloadId,
        outcome: NavigationOutcome,
    },
    /// A container was created, renamed or deleted.
    ContainerChanged { container: ContainerId },
    /// Configuration was reloaded from disk or changed in the UI.
    ConfigChanged,
    /// A configured resource budget is nearly used up.
    LimitWarning {
        resource: ResourceKind,
        used: u64,
        limit: u64,
    },
}

/// Receives every event emitted after it subscribed.
pub trait EventListener: Send + Sync {
    /// Handles one event. Must return quickly.
    fn on_event(&self, event: &BrowserEvent);
}

/// Fan-out bus. Listeners are held in subscription order and never removed;
/// a listener that must stop unsubscribes itself by ignoring events.
#[derive(Default)]
pub struct EventBus {
    listeners: Mutex<Vec<Arc<dyn EventListener>>>,
}

impl std::fmt::Debug for EventBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventBus")
            .field("listeners", &self.listeners_inner().len())
            .finish()
    }
}

impl EventBus {
    /// Creates an empty bus.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a listener. It receives events emitted after this call.
    pub fn subscribe(&self, listener: Arc<dyn EventListener>) {
        self.listeners_inner().push(listener);
    }

    /// Emits one event to every listener.
    ///
    /// A poisoned lock is recovered instead of panicking: one panicking
    /// listener must not take the browser down with it.
    pub fn emit(&self, event: BrowserEvent) {
        for listener in self.listeners_inner().iter() {
            listener.on_event(&event);
        }
    }

    fn listeners_inner(&self) -> std::sync::MutexGuard<'_, Vec<Arc<dyn EventListener>>> {
        self.listeners
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    #[derive(Debug, Default)]
    struct Counter(AtomicUsize);

    impl EventListener for Counter {
        fn on_event(&self, _event: &BrowserEvent) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[test]
    fn every_listener_sees_every_event() {
        let bus = EventBus::new();
        let first = Arc::new(Counter::default());
        let second = Arc::new(Counter::default());
        bus.subscribe(first.clone());
        bus.subscribe(second.clone());

        bus.emit(BrowserEvent::TabClosed { tab: TabId::new(1) });

        assert_eq!(first.0.load(Ordering::Relaxed), 1);
        assert_eq!(second.0.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn listener_added_later_misses_earlier_events() {
        let bus = EventBus::new();
        bus.emit(BrowserEvent::ConfigChanged);
        let counter = Arc::new(Counter::default());
        bus.subscribe(counter.clone());
        assert_eq!(counter.0.load(Ordering::Relaxed), 0);
    }
}
