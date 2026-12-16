#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Browser chrome: layout geometry, omnibox parsing and ranking, user intents
//! and the floating PiP state.
//!
//! Phase 0 keeps the testable logic here; Phase 1 draws it with `egui` and
//! `wgpu` and hosts the `wry` views.

pub mod action;
pub mod calculator;
pub mod error;
pub mod layout;
pub mod omnibox;
pub mod pip;
pub mod reader;
pub mod sidebar;

pub use action::{ActionSink, ShellAction};
pub use calculator::{CalcError, evaluate, format_result};
pub use error::UiError;
pub use layout::{Rect, SplitAxis, SplitLayout};
pub use omnibox::{
    OmniboxCommand, OmniboxInput, Suggestion, SuggestionKind, parse_omnibox, rank_suggestions,
};
pub use pip::PipState;
pub use reader::{
    READER_ROOT_ID, clamp_rate, lite_mode_css, lite_mode_script, media_scan_script, pip_script,
    place_pip, reader_css, reader_script,
};
pub use sidebar::SidebarPanel;
