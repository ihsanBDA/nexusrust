//! Floating picture-in-picture state.

use nexus_core::TabId;
use nexus_engine::MediaStream;

use crate::error::UiError;
use crate::layout::Rect;

/// Smallest accepted playback rate.
pub const MIN_RATE: f32 = 0.25;
/// Largest accepted playback rate.
pub const MAX_RATE: f32 = 4.0;

/// The always-on-top media window.
#[derive(Debug, Clone, PartialEq)]
pub struct PipState {
    /// Tab the stream came from.
    pub tab: TabId,
    /// Stream being played.
    pub stream: MediaStream,
    /// Keep above other windows.
    pub always_on_top: bool,
    /// Playback speed, 0.25 to 4.0.
    pub playback_rate: f32,
    /// Muted.
    pub muted: bool,
    /// Subtitles enabled.
    pub subtitles: bool,
    /// Window rectangle on screen.
    pub bounds: Rect,
}

impl PipState {
    /// Creates the window state with normal speed and sound on.
    pub fn new(tab: TabId, stream: MediaStream, bounds: Rect) -> Self {
        Self {
            tab,
            stream,
            always_on_top: true,
            playback_rate: 1.0,
            muted: false,
            subtitles: false,
            bounds,
        }
    }

    /// Changes the playback rate, rejecting values outside 0.25 to 4.0.
    pub fn set_playback_rate(&mut self, rate: f32) -> Result<(), UiError> {
        if !rate.is_finite() || !(MIN_RATE..=MAX_RATE).contains(&rate) {
            return Err(UiError::InvalidPlaybackRate(rate));
        }
        self.playback_rate = rate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_engine::{MediaKind, MediaStream};
    use url::Url;

    fn state() -> PipState {
        PipState::new(
            TabId::new(1),
            MediaStream {
                url: Url::parse("https://cdn.example/v.mp4").expect("test url"),
                mime: "video/mp4".to_owned(),
                kind: MediaKind::Video,
            },
            Rect::default(),
        )
    }

    #[test]
    fn default_rate_is_normal_speed() {
        assert_eq!(state().playback_rate, 1.0);
    }

    #[test]
    fn rate_within_range_is_accepted() {
        let mut pip = state();
        assert_eq!(pip.set_playback_rate(2.0), Ok(()));
        assert_eq!(pip.playback_rate, 2.0);
    }

    #[test]
    fn rate_outside_range_is_rejected() {
        let mut pip = state();
        assert!(pip.set_playback_rate(0.1).is_err());
        assert!(pip.set_playback_rate(5.0).is_err());
        assert!(pip.set_playback_rate(f32::NAN).is_err());
        assert_eq!(pip.playback_rate, 1.0);
    }
}
