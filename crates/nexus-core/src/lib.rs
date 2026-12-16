#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Core of NexusRust: identifiers, the event bus, configuration, profiles and
//! the pure tab state machine.
//!
//! This crate has no platform or GUI dependency on purpose. Every other crate
//! may depend on it; it depends on nothing else in the workspace.

pub mod clock;
pub mod config;
pub mod error;
pub mod event;
pub mod ids;
pub mod policy;
pub mod profile;
pub mod tab;

pub use clock::{Clock, SystemClock};
pub use config::{
    AppearanceConfig, Config, ConfigStore, DownloadConfig, LiteModeConfig, NetworkConfig,
    PrivacyConfig, ProxyMode, ReaderTheme, ResourceLimits, SleepingTabConfig, TabConfig, TabLayout,
    ThemePreference,
};
pub use error::{ConfigError, IdError, IdParseError, ProfileError, TabError};
pub use event::{BrowserEvent, EventBus, EventListener, NavigationOutcome};
pub use ids::{
    BookmarkId, ContainerId, CredentialId, DownloadId, GroupId, IdAllocator, PluginId, ProfileId,
    TabId, VisitId,
};
pub use policy::{BlockReason, ResourceKind, is_local_host};
pub use profile::{Profile, ProfileStore};
pub use tab::{Tab, TabIsland, TabManager, TabState};
