//! Chrome design tokens: calm graphite with one accent.
//!
//! Every colour the browser chrome paints comes from here. The page is the
//! brightest thing on screen; chrome is neutral except for the active tab,
//! focus rings and the single accent button.

use eframe::egui::style::{Selection, WidgetVisuals, Widgets};
use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};
use nexus_core::ThemePreference;

/// Design tokens for one colour scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Around panes, gaps.
    pub bg_window: Color32,
    /// Tab strip, toolbar, panels.
    pub bg_chrome: Color32,
    /// Hover and selected rows.
    pub bg_hover: Color32,
    /// 1px separators.
    pub border: Color32,
    /// Primary text.
    pub text: Color32,
    /// Hints and secondary rows.
    pub text_muted: Color32,
    /// Active tab, focus ring, primary action.
    pub accent: Color32,
    /// Accent on hover.
    pub accent_hover: Color32,
    /// Completed / secure states.
    pub success: Color32,
    /// Degraded states.
    pub warning: Color32,
    /// Errors, refused schemes.
    pub danger: Color32,
    /// Whether this is a dark scheme.
    pub dark: bool,
}

impl Theme {
    /// Graphite dark scheme.
    #[must_use]
    pub const fn dark() -> Self {
        Self {
            bg_window: rgb(0x0F, 0x11, 0x15),
            bg_chrome: rgb(0x16, 0x1A, 0x20),
            bg_hover: rgb(0x1E, 0x24, 0x2C),
            border: rgb(0x2A, 0x32, 0x3C),
            text: rgb(0xE6, 0xEA, 0xF0),
            text_muted: rgb(0x9A, 0xA5, 0xB1),
            accent: rgb(0x4C, 0x8D, 0xFF),
            accent_hover: rgb(0x6A, 0xA1, 0xFF),
            success: rgb(0x34, 0xC7, 0x7B),
            warning: rgb(0xF5, 0xA5, 0x24),
            danger: rgb(0xF0, 0x52, 0x52),
            dark: true,
        }
    }

    /// Light scheme.
    #[must_use]
    pub const fn light() -> Self {
        Self {
            bg_window: rgb(0xF5, 0xF7, 0xFA),
            bg_chrome: rgb(0xFF, 0xFF, 0xFF),
            bg_hover: rgb(0xED, 0xF1, 0xF6),
            border: rgb(0xD5, 0xDC, 0xE6),
            text: rgb(0x1A, 0x22, 0x30),
            text_muted: rgb(0x5B, 0x66, 0x75),
            accent: rgb(0x25, 0x63, 0xEB),
            accent_hover: rgb(0x3B, 0x76, 0xF0),
            success: rgb(0x1E, 0x9E, 0x5A),
            warning: rgb(0xB2, 0x6A, 0x00),
            danger: rgb(0xD0, 0x3B, 0x3B),
            dark: false,
        }
    }

    /// Builds the theme from the config preference and optional `#rrggbb`
    /// accent. A malformed accent falls back to the scheme's own accent; the
    /// config validator has already rejected bad values.
    #[must_use]
    pub fn for_config(preference: ThemePreference, accent: Option<&str>) -> Self {
        let mut theme = match preference {
            ThemePreference::Dark => Self::dark(),
            ThemePreference::Light => Self::light(),
        };
        if let Some(color) = accent.and_then(parse_hex) {
            theme.accent = color;
            theme.accent_hover = color;
        }
        theme
    }

    /// Applies the tokens to an egui context. `reduce_motion` removes the
    /// transitions instead of animating them.
    pub fn apply(&self, ctx: &egui::Context, reduce_motion: bool) {
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        visuals.dark_mode = self.dark;
        visuals.panel_fill = self.bg_chrome;
        visuals.window_fill = self.bg_chrome;
        visuals.extreme_bg_color = self.bg_window;
        visuals.faint_bg_color = self.bg_hover;
        visuals.window_stroke = Stroke::new(1.0, self.border);
        visuals.hyperlink_color = self.accent;
        visuals.warn_fg_color = self.warning;
        visuals.error_fg_color = self.danger;
        visuals.weak_text_color = Some(self.text_muted);
        visuals.selection = Selection {
            bg_fill: self.accent.gamma_multiply(0.35),
            stroke: Stroke::new(1.0, self.accent),
        };

        let base = |fill: Color32, stroke: Stroke, fg: Color32| WidgetVisuals {
            bg_fill: fill,
            weak_bg_fill: fill,
            bg_stroke: stroke,
            corner_radius: CornerRadius::same(8),
            fg_stroke: Stroke::new(1.0, fg),
            expansion: 0.0,
        };
        visuals.widgets = Widgets {
            noninteractive: base(self.bg_chrome, Stroke::new(1.0, self.border), self.text),
            inactive: base(self.bg_chrome, Stroke::new(1.0, self.border), self.text),
            hovered: base(self.bg_hover, Stroke::new(1.0, self.accent), self.text),
            active: base(
                self.accent.gamma_multiply(0.28),
                Stroke::new(1.0, self.accent),
                self.text,
            ),
            open: base(self.bg_hover, Stroke::new(1.0, self.border), self.text),
        };
        ctx.set_visuals(visuals);

        ctx.all_styles_mut(|style| {
            style.animation_time = if reduce_motion { 0.0 } else { 0.12 };
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(8.0, 4.0);
            style.spacing.interact_size.y = 28.0;
            style.spacing.scroll.bar_width = 8.0;
            style.spacing.scroll.floating = false;
        });
    }

    /// WCAG contrast ratio between two colours, 1..21. Used by the tests that
    /// guard the palette.
    #[cfg(test)]
    #[must_use]
    pub fn contrast_ratio(a: Color32, b: Color32) -> f64 {
        let la = relative_luminance(a);
        let lb = relative_luminance(b);
        let (light, dark) = if la > lb { (la, lb) } else { (lb, la) };
        (light + 0.05) / (dark + 0.05)
    }
}

const fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

fn parse_hex(text: &str) -> Option<Color32> {
    let text = text.trim();
    let hex = text.strip_prefix('#')?;
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    Some(Color32::from_rgb(
        ((value >> 16) & 0xFF) as u8,
        ((value >> 8) & 0xFF) as u8,
        (value & 0xFF) as u8,
    ))
}

#[cfg(test)]
fn relative_luminance(color: Color32) -> f64 {
    fn channel(value: u8) -> f64 {
        let c = f64::from(value) / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_schemes_pass_contrast_gates() {
        for theme in [Theme::dark(), Theme::light()] {
            let body = Theme::contrast_ratio(theme.text, theme.bg_chrome);
            let muted = Theme::contrast_ratio(theme.text_muted, theme.bg_chrome);
            assert!(body >= 7.0, "body contrast {body:.2}");
            assert!(muted >= 4.5, "muted contrast {muted:.2}");
        }
    }

    #[test]
    fn accent_is_configurable_and_hex_parsed() {
        let theme = Theme::for_config(ThemePreference::Dark, Some("#123456"));
        assert_eq!(theme.accent, Color32::from_rgb(0x12, 0x34, 0x56));
        assert_eq!(theme.accent_hover, theme.accent);
        let fallback = Theme::for_config(ThemePreference::Light, Some("not-a-colour"));
        assert_eq!(fallback.accent, Theme::light().accent);
    }
}
