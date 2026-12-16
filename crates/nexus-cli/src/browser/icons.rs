//! Vector icons drawn with the egui painter.
//!
//! The bundled egui fonts carry no icon glyphs (the first build rendered tofu
//! boxes), and one option font asset is heavier than these few strokes. Every
//! icon is drawn inside the square `rect` with a 1.8px stroke, so it scales with
//! the display instead of depending on a font.

use eframe::egui::{Color32, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2, vec2};

/// Which glyph to draw.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    /// Back arrow.
    Back,
    /// Forward arrow.
    Forward,
    /// Reload.
    Reload,
    /// Stop loading.
    Stop,
    /// Find in page.
    Find,
    /// Force dark (half-filled circle).
    Dark,
    /// Tab strip layout.
    Tabs,
    /// Split view.
    Split,
    /// Containers.
    Container,
    /// New tab / add.
    Plus,
    /// Close.
    Close,
    /// Secure connection.
    Lock,
    /// Plain connection.
    Globe,
    /// Warning (HTTPS-only or degraded state).
    Warning,
    /// Download.
    Download,
    /// History.
    History,
    /// Bookmarks.
    Bookmark,
    /// Password vault.
    Vault,
    /// Reader mode.
    Reader,
    /// Picture-in-picture.
    Pip,
    /// Pause.
    Pause,
    /// Play / resume.
    Play,
    /// Done.
    Check,
    /// Private tab.
    Private,
    /// Chevron pointing left (scroll).
    ChevronLeft,
    /// Chevron pointing right (scroll).
    ChevronRight,
}

/// Paints `icon` centred in `rect`. `color` is the stroke, `bg` fills parts of
/// the glyph that must erase (the loaded half of a half-circle).
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32, bg: Color32) {
    let size = rect.width().min(rect.height());
    let origin = rect.center() - Vec2::splat(size / 2.0);
    let p = |x: f32, y: f32| origin + vec2(x * size, y * size);
    let stroke = Stroke::new((size * 0.095).clamp(1.4, 2.0), color);
    let thin = Stroke::new((size * 0.08).clamp(1.1, 1.6), color);

    match icon {
        Icon::Back => {
            line(
                painter,
                &[p(0.62, 0.18), p(0.32, 0.5), p(0.62, 0.82)],
                stroke,
            );
        }
        Icon::Forward => {
            line(
                painter,
                &[p(0.38, 0.18), p(0.68, 0.5), p(0.38, 0.82)],
                stroke,
            );
        }
        Icon::Reload => {
            let points = arc(p(0.5, 0.52), size * 0.3, -50.0, 250.0, 20);
            line(painter, &points, stroke);
            // Arrow head at the start of the arc.
            let tip = p(0.5, 0.52)
                + Vec2::new(50f32.to_radians().cos(), 50f32.to_radians().sin()) * size * 0.3;
            line(
                painter,
                &[
                    tip + vec2(-0.16, 0.0) * size,
                    tip,
                    tip + vec2(0.05, 0.15) * size,
                ],
                stroke,
            );
        }
        Icon::Stop => {
            line(painter, &[p(0.26, 0.26), p(0.74, 0.74)], stroke);
            line(painter, &[p(0.74, 0.26), p(0.26, 0.74)], stroke);
        }
        Icon::Find => {
            painter.circle_stroke(p(0.43, 0.43), size * 0.24, stroke);
            line(painter, &[p(0.61, 0.61), p(0.82, 0.82)], stroke);
        }
        Icon::Dark => {
            painter.circle_stroke(p(0.5, 0.5), size * 0.29, stroke);
            // Right half filled: the dark side of the circle.
            let mut points = vec![p(0.5, 0.21)];
            for step in 0..=12 {
                let angle = (-90.0 + 18.0 * step as f32).to_radians();
                points.push(p(0.5, 0.5) + Vec2::new(angle.cos(), angle.sin()) * size * 0.29);
            }
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Tabs => {
            rounded_rect(
                painter,
                Rect::from_min_max(p(0.2, 0.17), p(0.8, 0.83)),
                3.0,
                stroke,
            );
            line(painter, &[p(0.42, 0.17), p(0.42, 0.83)], thin);
        }
        Icon::Split => {
            rounded_rect(
                painter,
                Rect::from_min_max(p(0.17, 0.2), p(0.83, 0.8)),
                3.0,
                stroke,
            );
            line(painter, &[p(0.5, 0.2), p(0.5, 0.8)], thin);
        }
        Icon::Container => {
            // A box with an open lid.
            line(
                painter,
                &[p(0.2, 0.36), p(0.2, 0.82), p(0.8, 0.82), p(0.8, 0.36)],
                stroke,
            );
            line(
                painter,
                &[p(0.12, 0.36), p(0.5, 0.16), p(0.88, 0.36)],
                stroke,
            );
            line(painter, &[p(0.38, 0.58), p(0.62, 0.58)], thin);
        }
        Icon::Plus => {
            line(painter, &[p(0.22, 0.5), p(0.78, 0.5)], stroke);
            line(painter, &[p(0.5, 0.22), p(0.5, 0.78)], stroke);
        }
        Icon::Close => {
            line(painter, &[p(0.26, 0.26), p(0.74, 0.74)], stroke);
            line(painter, &[p(0.74, 0.26), p(0.26, 0.74)], stroke);
        }
        Icon::Lock => {
            rounded_rect(
                painter,
                Rect::from_min_max(p(0.25, 0.46), p(0.75, 0.84)),
                3.0,
                thin,
            );
            let arc = arc_prefix(p(0.5, 0.46), size * 0.17, 180.0, 360.0, 10);
            line(painter, &arc, thin);
            painter.circle_filled(p(0.5, 0.64), size * 0.05, color);
        }
        Icon::Globe => {
            painter.circle_stroke(p(0.5, 0.5), size * 0.3, thin);
            line(painter, &[p(0.2, 0.5), p(0.8, 0.5)], thin);
            let upper = arc_prefix(p(0.5, 0.5), size * 0.19, 200.0, 340.0, 8);
            line(painter, &upper, thin);
            let lower = arc_prefix(p(0.5, 0.5), size * 0.19, 20.0, 160.0, 8);
            line(painter, &lower, thin);
        }
        Icon::Warning => {
            line(
                painter,
                &[p(0.5, 0.18), p(0.86, 0.8), p(0.14, 0.8), p(0.5, 0.18)],
                stroke,
            );
            line(painter, &[p(0.5, 0.38), p(0.5, 0.58)], thin);
            painter.circle_filled(p(0.5, 0.69), size * 0.045, color);
        }
        Icon::Download => {
            line(painter, &[p(0.5, 0.18), p(0.5, 0.62)], stroke);
            line(
                painter,
                &[p(0.34, 0.48), p(0.5, 0.64), p(0.66, 0.48)],
                stroke,
            );
            line(
                painter,
                &[p(0.22, 0.76), p(0.22, 0.82), p(0.78, 0.82), p(0.78, 0.76)],
                thin,
            );
        }
        Icon::History => {
            painter.circle_stroke(p(0.5, 0.5), size * 0.3, stroke);
            line(painter, &[p(0.5, 0.3), p(0.5, 0.5), p(0.66, 0.6)], stroke);
        }
        Icon::Bookmark => {
            line(
                painter,
                &[
                    p(0.28, 0.16),
                    p(0.72, 0.16),
                    p(0.72, 0.84),
                    p(0.5, 0.68),
                    p(0.28, 0.84),
                    p(0.28, 0.16),
                ],
                stroke,
            );
        }
        Icon::Vault => {
            painter.circle_stroke(p(0.34, 0.5), size * 0.17, stroke);
            line(painter, &[p(0.51, 0.5), p(0.86, 0.5)], stroke);
            line(painter, &[p(0.72, 0.5), p(0.72, 0.64)], stroke);
            line(painter, &[p(0.82, 0.5), p(0.82, 0.62)], stroke);
        }
        Icon::Reader => {
            rounded_rect(
                painter,
                Rect::from_min_max(p(0.2, 0.16), p(0.8, 0.84)),
                3.0,
                thin,
            );
            line(painter, &[p(0.34, 0.36), p(0.66, 0.36)], thin);
            line(painter, &[p(0.34, 0.5), p(0.66, 0.5)], thin);
            line(painter, &[p(0.34, 0.64), p(0.56, 0.64)], thin);
        }
        Icon::Pip => {
            rounded_rect(
                painter,
                Rect::from_min_max(p(0.16, 0.2), p(0.84, 0.8)),
                3.0,
                thin,
            );
            let small = Rect::from_min_max(p(0.5, 0.52), p(0.78, 0.74));
            painter.rect_filled(small, 2.0, color);
        }
        Icon::Pause => {
            let bar = |x: f32| Rect::from_min_max(p(x - 0.07, 0.22), p(x + 0.07, 0.78));
            painter.rect_filled(bar(0.38), 1.5, color);
            painter.rect_filled(bar(0.62), 1.5, color);
        }
        Icon::Play => {
            painter.add(Shape::convex_polygon(
                vec![p(0.3, 0.2), p(0.8, 0.5), p(0.3, 0.8)],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Check => {
            line(
                painter,
                &[p(0.22, 0.52), p(0.42, 0.72), p(0.8, 0.3)],
                stroke,
            );
        }
        Icon::Private => {
            // A mask: eye-shaped outline with two dots.
            let top = arc_prefix(p(0.5, 0.58), size * 0.33, 200.0, 340.0, 10);
            let bottom = arc_prefix(p(0.5, 0.42), size * 0.33, 20.0, 160.0, 10);
            line(painter, &top, thin);
            line(painter, &bottom, thin);
            painter.circle_filled(p(0.36, 0.52), size * 0.05, color);
            painter.circle_filled(p(0.64, 0.52), size * 0.05, color);
        }
        Icon::ChevronLeft => {
            line(painter, &[p(0.6, 0.22), p(0.34, 0.5), p(0.6, 0.78)], stroke);
        }
        Icon::ChevronRight => {
            line(painter, &[p(0.4, 0.22), p(0.66, 0.5), p(0.4, 0.78)], stroke);
        }
    }
    let _ = bg;
}

fn line(painter: &Painter, points: &[Pos2], stroke: Stroke) {
    painter.add(Shape::line(points.to_vec(), stroke));
}

fn rounded_rect(painter: &Painter, rect: Rect, radius: f32, stroke: Stroke) {
    painter.rect_stroke(
        rect,
        eframe::egui::CornerRadius::same(radius as u8),
        stroke,
        StrokeKind::Middle,
    );
}

fn arc(center: Pos2, radius: f32, from_deg: f32, to_deg: f32, steps: usize) -> Vec<Pos2> {
    arc_prefix(center, radius, from_deg, to_deg, steps)
}

fn arc_prefix(center: Pos2, radius: f32, from_deg: f32, to_deg: f32, steps: usize) -> Vec<Pos2> {
    let mut points = Vec::with_capacity(steps + 1);
    for step in 0..=steps {
        let t = step as f32 / steps as f32;
        let angle = (from_deg + (to_deg - from_deg) * t).to_radians();
        points.push(center + Vec2::new(angle.cos(), angle.sin()) * radius);
    }
    points
}
