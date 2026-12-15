//! Split viewport geometry.
//!
//! Two to four panes share one tab's content area, Edge style. The geometry is
//! computed from ratios so a dragged divider only changes numbers, never the
//! engine views.

use crate::error::UiError;

/// Smallest share a pane may take, so a pane can never be dragged to nothing.
pub const MIN_RATIO: f32 = 0.1;

/// Axis the panes are laid out along.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitAxis {
    /// Side by side, separated by a vertical divider.
    Columns,
    /// Stacked, separated by a horizontal divider.
    Rows,
}

/// Axis-aligned rectangle in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

/// Ratios of the panes inside a split viewport.
#[derive(Debug, Clone, PartialEq)]
pub struct SplitLayout {
    axis: SplitAxis,
    ratios: Vec<f32>,
}

impl SplitLayout {
    /// Creates an even split of `panes` panes.
    pub fn new(panes: u8, axis: SplitAxis) -> Result<Self, UiError> {
        if !(2..=4).contains(&panes) {
            return Err(UiError::InvalidPaneCount(panes));
        }
        let share = 1.0 / f32::from(panes);
        Ok(Self {
            axis,
            ratios: vec![share; usize::from(panes)],
        })
    }

    /// Replaces the ratios. They are normalised, so any positive values work.
    pub fn with_ratios(mut self, ratios: Vec<f32>) -> Result<Self, UiError> {
        if ratios.len() != self.ratios.len() {
            return Err(UiError::InvalidRatio(format!(
                "expected {} ratios, got {}",
                self.ratios.len(),
                ratios.len()
            )));
        }
        if let Some(bad) = ratios.iter().find(|r| !r.is_finite() || **r <= 0.0) {
            return Err(UiError::InvalidRatio(bad.to_string()));
        }
        self.ratios = ratios;
        Ok(self)
    }

    /// Number of panes.
    #[must_use]
    pub fn len(&self) -> usize {
        self.ratios.len()
    }

    /// Whether the layout has no panes. Always false for a constructed layout.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.ratios.is_empty()
    }

    /// Layout axis.
    #[must_use]
    pub fn axis(&self) -> SplitAxis {
        self.axis
    }

    /// Ratios, normalised to sum to one.
    #[must_use]
    pub fn ratios(&self) -> Vec<f32> {
        let sum: f32 = self.ratios.iter().sum();
        self.ratios.iter().map(|ratio| ratio / sum).collect()
    }

    /// Moves a divider by `delta` in ratio units, keeping both neighbours at
    /// or above [`MIN_RATIO`].
    pub fn drag_divider(&mut self, index: usize, delta: f32) -> Result<(), UiError> {
        if index + 1 >= self.ratios.len() {
            return Err(UiError::InvalidRatio(format!(
                "divider {index} does not exist in a {}-pane layout",
                self.ratios.len()
            )));
        }
        if !delta.is_finite() {
            return Err(UiError::InvalidRatio(delta.to_string()));
        }
        let left = self.ratios[index] + delta;
        let right = self.ratios[index + 1] - delta;
        if left < MIN_RATIO || right < MIN_RATIO {
            return Err(UiError::InvalidRatio(format!(
                "pane would fall below the minimum of {MIN_RATIO}"
            )));
        }
        self.ratios[index] = left;
        self.ratios[index + 1] = right;
        Ok(())
    }

    /// Rectangles for every pane inside `area`, separated by `gap` pixels.
    ///
    /// The last pane absorbs float rounding, so the panes always tile `area`
    /// exactly and never overlap.
    #[must_use]
    pub fn panes(&self, area: Rect, gap: f32) -> Vec<Rect> {
        let count = self.ratios.len();
        let gap = gap.max(0.0);
        let total_gap = gap * (count.saturating_sub(1)) as f32;
        let usable = match self.axis {
            SplitAxis::Columns => (area.width - total_gap).max(0.0),
            SplitAxis::Rows => (area.height - total_gap).max(0.0),
        };
        let ratios = self.ratios();
        let mut panes = Vec::with_capacity(count);
        let mut offset = 0.0_f32;
        for (index, ratio) in ratios.iter().enumerate() {
            let size = if index + 1 == count {
                usable - offset
            } else {
                (usable * ratio).round()
            };
            let size = size.max(0.0);
            panes.push(match self.axis {
                SplitAxis::Columns => Rect {
                    x: area.x + offset + gap * index as f32,
                    y: area.y,
                    width: size,
                    height: area.height,
                },
                SplitAxis::Rows => Rect {
                    x: area.x,
                    y: area.y + offset + gap * index as f32,
                    width: area.width,
                    height: size,
                },
            });
            offset += size;
        }
        panes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area() -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            width: 1_000.0,
            height: 600.0,
        }
    }

    #[test]
    fn pane_count_is_limited_to_two_through_four() {
        assert!(SplitLayout::new(1, SplitAxis::Columns).is_err());
        assert!(SplitLayout::new(5, SplitAxis::Columns).is_err());
        assert!(SplitLayout::new(2, SplitAxis::Columns).is_ok());
        assert!(SplitLayout::new(4, SplitAxis::Rows).is_ok());
    }

    #[test]
    fn two_columns_tile_the_area_exactly() {
        let layout = SplitLayout::new(2, SplitAxis::Columns).expect("valid layout");
        let panes = layout.panes(area(), 10.0);
        assert_eq!(panes.len(), 2);
        assert_eq!(panes[0].width, 495.0);
        assert_eq!(panes[1].x, 505.0);
        assert_eq!(panes[1].width, 495.0);
        assert_eq!(panes[1].x + panes[1].width, area().width);
    }

    #[test]
    fn rows_tile_the_height() {
        let layout = SplitLayout::new(3, SplitAxis::Rows).expect("valid layout");
        let panes = layout.panes(area(), 0.0);
        assert_eq!(panes.len(), 3);
        let bottom = panes[2].y + panes[2].height;
        assert!((bottom - area().height).abs() < 0.01);
    }

    #[test]
    fn unequal_ratios_are_honoured() {
        let layout = SplitLayout::new(2, SplitAxis::Columns)
            .expect("valid layout")
            .with_ratios(vec![1.0, 3.0])
            .expect("valid ratios");
        let panes = layout.panes(area(), 0.0);
        assert_eq!(panes[0].width, 250.0);
        assert_eq!(panes[1].width, 750.0);
    }

    #[test]
    fn dragging_a_divider_moves_the_boundary() {
        let mut layout = SplitLayout::new(2, SplitAxis::Columns).expect("valid layout");
        layout.drag_divider(0, 0.2).expect("drag");
        let panes = layout.panes(area(), 0.0);
        assert_eq!(panes[0].width, 700.0);
        assert_eq!(panes[1].width, 300.0);
    }

    #[test]
    fn dragging_below_the_minimum_is_rejected() {
        let mut layout = SplitLayout::new(2, SplitAxis::Columns).expect("valid layout");
        assert!(layout.drag_divider(0, -0.5).is_err());
    }

    #[test]
    fn dragging_a_missing_divider_is_rejected() {
        let mut layout = SplitLayout::new(2, SplitAxis::Columns).expect("valid layout");
        assert!(layout.drag_divider(1, 0.1).is_err());
    }

    #[test]
    fn zero_or_negative_ratios_are_rejected() {
        assert!(
            SplitLayout::new(2, SplitAxis::Columns)
                .expect("valid layout")
                .with_ratios(vec![0.0, 1.0])
                .is_err()
        );
        assert!(
            SplitLayout::new(2, SplitAxis::Columns)
                .expect("valid layout")
                .with_ratios(vec![f32::NAN, 1.0])
                .is_err()
        );
    }

    #[test]
    fn wrong_ratio_count_is_rejected() {
        assert!(
            SplitLayout::new(2, SplitAxis::Columns)
                .expect("valid layout")
                .with_ratios(vec![1.0, 1.0, 1.0])
                .is_err()
        );
    }
}
