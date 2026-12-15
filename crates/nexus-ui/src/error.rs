//! UI failures.

/// Failure from the chrome layer.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum UiError {
    /// The omnibox was submitted empty; the UI ignores it.
    #[error("omnibox input is empty")]
    EmptyInput,
    /// A `:command` that does not exist.
    #[error("unknown command: :{0}")]
    UnknownCommand(String),
    /// Split view supports two to four panes.
    #[error("split view supports 2 to 4 panes, got {0}")]
    InvalidPaneCount(u8),
    /// A pane ratio was zero, negative or not finite.
    #[error("invalid pane ratio: {0}")]
    InvalidRatio(String),
    /// Playback rate outside 0.25 to 4.0.
    #[error("invalid playback rate: {0}")]
    InvalidPlaybackRate(f32),
    /// The GPU surface or a widget failed.
    #[error("render error: {0}")]
    Render(String),
}
