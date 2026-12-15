//! User intents from the chrome.
//!
//! The UI never mutates core state directly: it emits a [`ShellAction`] and the
//! application controller applies it. That keeps every state change in one
//! place and makes the chrome replayable in tests.

use nexus_core::{TabId, TabLayout};
use nexus_engine::MediaStream;

use crate::layout::SplitAxis;
use crate::sidebar::SidebarPanel;

/// One user intent.
#[derive(Debug, Clone, PartialEq)]
pub enum ShellAction {
    /// Open a new tab in the active container.
    NewTab,
    /// Open a new private tab.
    NewPrivateTab,
    /// Close a tab.
    CloseTab(TabId),
    /// Switch to a tab.
    ActivateTab(TabId),
    /// Navigate the omnibox input of a tab.
    Navigate {
        /// Target tab.
        tab: TabId,
        /// Raw omnibox text, classified by `nexus-ui`.
        input: String,
    },
    /// Go back.
    Back(TabId),
    /// Go forward.
    Forward(TabId),
    /// Reload, bypassing the cache when `hard`.
    Reload {
        /// Target tab.
        tab: TabId,
        /// Ignore the cache.
        hard: bool,
    },
    /// Stop loading.
    Stop(TabId),
    /// Switch the tab strip orientation.
    SetLayout(TabLayout),
    /// Split the viewport with another tab.
    SplitWith {
        /// Tab that keeps the left/top pane.
        primary: TabId,
        /// Tab added as a second pane.
        secondary: TabId,
        /// Split direction.
        axis: SplitAxis,
    },
    /// Leave split view.
    CloseSplit(TabId),
    /// Show or hide a sidebar panel.
    ToggleSidebar(Option<SidebarPanel>),
    /// Turn force-dark on or off.
    SetForceDark(bool),
    /// Enter or leave reader mode.
    ToggleReader(TabId),
    /// Open the download panel.
    OpenDownloads,
    /// Open the history page.
    OpenHistory,
    /// Open settings.
    OpenSettings,
    /// Suspend a tab now.
    SleepTab(TabId),
    /// Restore a suspended tab.
    WakeTab(TabId),
    /// Set page zoom.
    SetZoom {
        /// Target tab.
        tab: TabId,
        /// Percent, 25 to 500.
        percent: u16,
    },
    /// Show a media stream in the floating window.
    OpenPip(MediaStream),
    /// Close the floating window.
    ClosePip,
}

/// Receives intents from widgets.
pub trait ActionSink: Send + Sync {
    /// Applies or queues one intent.
    fn dispatch(&self, action: ShellAction);
}
