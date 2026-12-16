//! Dock item model and magnification math.
//!
//! Pure geometry: given a pointer position, how big is each icon and where
//! does it sit? The Windows layer feeds real pointer coordinates in and
//! draws the result; it contains no layout decisions of its own.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DockPosition {
    #[default]
    Bottom,
    Left,
    Right,
}

impl DockPosition {
    pub fn is_vertical(self) -> bool {
        matches!(self, DockPosition::Left | DockPosition::Right)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockItemKind {
    App,
    Folder,
    Separator,
    /// Recycle-bin-like drop target at the end of the dock.
    Bin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DockItem {
    /// Stable identifier (e.g. an app id), never a display string.
    pub id: String,
    pub label: String,
    pub kind: DockItemKind,
    pub pinned: bool,
    pub running: bool,
    pub badge: Option<u32>,
}

impl DockItem {
    pub fn app(id: impl Into<String>, label: impl Into<String>) -> Self {
        DockItem {
            id: id.into(),
            label: label.into(),
            kind: DockItemKind::App,
            pinned: true,
            running: false,
            badge: None,
        }
    }

    pub fn separator() -> Self {
        DockItem {
            id: "separator".to_string(),
            label: String::new(),
            kind: DockItemKind::Separator,
            pinned: true,
            running: false,
            badge: None,
        }
    }

    pub fn is_interactive(&self) -> bool {
        self.kind != DockItemKind::Separator
    }
}

/// Magnified icon size for an item whose center is `distance` logical pixels
/// from the pointer, along the dock's main axis.
///
/// Uses a raised-cosine falloff: full `max_size` at distance 0, smoothly
/// back to `base_size` at `influence` pixels, flat beyond that. The curve
/// has zero slope at both ends, so icons do not "pop" while the pointer
/// moves — that smoothness is the whole point of the effect.
pub fn magnified_size(distance: f32, base_size: f32, max_size: f32, influence: f32) -> f32 {
    if influence <= 0.0 || max_size <= base_size {
        return base_size;
    }
    let t = (distance.abs() / influence).clamp(0.0, 1.0);
    let falloff = 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
    base_size + (max_size - base_size) * falloff
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockSlot {
    /// Center offset along the dock axis, from the dock's start edge.
    pub center: f32,
    pub size: f32,
}

/// Lay out `count` icons. `cursor` is the pointer position along the dock
/// axis in the same coordinate space as the returned centers, or `None`
/// when the pointer is not over the dock (everything at base size).
///
/// Layout is computed in two passes: sizes first (from the un-magnified
/// centers, which is what the pointer is actually over), then centers are
/// re-flowed so magnified icons push their neighbours instead of
/// overlapping them.
pub fn layout(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    cursor: Option<f32>,
) -> Vec<DockSlot> {
    let mut out = Vec::new();
    layout_into(count, base_size, max_size, spacing, cursor, &mut out);
    out
}

/// Zero-allocation (after warm-up) [`layout`]: reuses `out`'s
/// capacity. Sizes are computed in place, then centers re-flowed.
pub fn layout_into(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    cursor: Option<f32>,
    out: &mut Vec<DockSlot>,
) {
    out.clear();
    if count == 0 {
        return;
    }
    let step = base_size + spacing;
    let influence = step * 2.5;
    for i in 0..count {
        let base_center = step * i as f32 + base_size / 2.0;
        let size = match cursor {
            Some(c) => magnified_size(c - base_center, base_size, max_size, influence),
            None => base_size,
        };
        out.push(DockSlot { center: 0.0, size });
    }
    let mut edge = 0.0f32;
    for slot in out.iter_mut() {
        slot.center = edge + slot.size / 2.0;
        edge += slot.size + spacing;
    }
}

/// Total length of the un-magnified row, arithmetic form of
/// `total_length(&layout(count, base, base, spacing, None))`.
pub fn base_total_length(count: usize, base_size: f32, spacing: f32) -> f32 {
    if count == 0 {
        0.0
    } else {
        count as f32 * base_size + (count - 1) as f32 * spacing
    }
}

/// Total length of the dock along its axis for a laid-out set of slots
/// (padding around the dock is the renderer's business, not counted here).
pub fn total_length(slots: &[DockSlot]) -> f32 {
    match slots.last() {
        None => 0.0,
        Some(last) => last.center + last.size / 2.0,
    }
}

/// Fixed window metrics for a bottom Dock.
///
/// The window is sized once for the *most magnified* layout, so the
/// window itself never resizes while the pointer moves — only the tiles
/// re-flow inside it. That avoids flicker and keeps the window's bottom
/// edge glued above the taskbar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DockWindowMetrics {
    pub width: f32,
    pub height: f32,
    /// Padding between the glass edge and the icon row.
    pub padding: f32,
    /// Height reserved under the icons for text labels.
    pub label_height: f32,
    pub base_size: f32,
    pub max_size: f32,
    pub spacing: f32,
}

pub fn dock_window_metrics(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    magnification: bool,
) -> DockWindowMetrics {
    let padding = 10.0;
    let label_height = 16.0;
    let effective_max = if magnification {
        max_size.max(base_size)
    } else {
        base_size
    };
    // Worst-case width: try the pointer over each icon's base center and
    // keep the widest resulting layout.
    let step = base_size + spacing;
    let mut widest = total_length(&layout(count, base_size, effective_max, spacing, None));
    for i in 0..count {
        let cursor = step * i as f32 + base_size / 2.0;
        let slots = layout(count, base_size, effective_max, spacing, Some(cursor));
        widest = widest.max(total_length(&slots));
    }
    DockWindowMetrics {
        width: widest + padding * 2.0,
        height: effective_max + label_height + padding * 2.0,
        padding,
        label_height,
        base_size,
        max_size: effective_max,
        spacing,
    }
}

impl DockWindowMetrics {
    /// Icon slots for a pointer at window-relative `cursor_x`
    /// (`None` = pointer not over the Dock). Slots are centered
    /// horizontally in the window, so magnification grows symmetrically
    /// instead of pushing the row against one edge.
    pub fn slots(&self, count: usize, cursor_x: Option<f32>) -> Vec<DockSlot> {
        let mut out = Vec::new();
        self.slots_into(count, cursor_x, &mut out);
        out
    }

    pub fn slots_into(&self, count: usize, cursor_x: Option<f32>, out: &mut Vec<DockSlot>) {
        self.slots_animated_into(count, cursor_x, 1.0, out);
        // slots_animated with strength 1 is exactly slots(); but the
        // historical slots() used max_size directly even when the
        // cursor is absent (sizes all base either way), so this is
        // identical. Keep one code path.
    }

    /// Slots with magnification strength scaled by `strength`
    /// (0 = flat, 1 = full). The platform layer animates strength
    /// with a spring so magnification grows/shrinks smoothly as the
    /// pointer enters and leaves, instead of popping. `cursor_x` is
    /// the (also smoothed) window-relative pointer position.
    pub fn slots_animated(
        &self,
        count: usize,
        cursor_x: Option<f32>,
        strength: f32,
    ) -> Vec<DockSlot> {
        let mut out = Vec::new();
        self.slots_animated_into(count, cursor_x, strength, &mut out);
        out
    }

    /// Zero-allocation (after warm-up) [`DockWindowMetrics::slots_animated`].
    pub fn slots_animated_into(
        &self,
        count: usize,
        cursor_x: Option<f32>,
        strength: f32,
        out: &mut Vec<DockSlot>,
    ) {
        let strength = if strength.is_nan() {
            0.0
        } else {
            strength.clamp(0.0, 1.0)
        };
        let effective_max = self.base_size + (self.max_size - self.base_size) * strength;
        let base_total = base_total_length(count, self.base_size, self.spacing);
        let row_left = (self.width - base_total) / 2.0;
        let cursor = cursor_x.map(|x| x - row_left);
        layout_into(
            count,
            self.base_size,
            effective_max,
            self.spacing,
            cursor,
            out,
        );
        let total = total_length(out);
        let shift = (self.width - total) / 2.0;
        for slot in out.iter_mut() {
            slot.center += shift;
        }
    }

    /// Transform-only Dock magnification (Phase 9.1): tile content is
    /// rasterized once at `raster` (= max size, downscale-only) in a
    /// `(raster + 2*pad)` layer with the tile rect at `(pad, pad)`;
    /// per frame only this (offset_x, offset_y, scale) changes.
    /// Invariant: `offset + pad*scale == tile_rect(slot).x/y` and
    /// `scale * raster == slot.size`.
    pub fn tile_layer_transform(&self, slot: &DockSlot, raster: f32, pad: f32) -> (f32, f32, f32) {
        let raster = if raster.is_finite() && raster > 0.0 {
            raster
        } else {
            self.max_size.max(1.0)
        };
        let scale = slot.size / raster;
        let tile = self.tile_rect(slot);
        (tile.x - pad * scale, tile.y - pad * scale, scale)
    }

    /// Offset of the unscaled label+dot layer (80 wide, label at
    /// local origin, dot below it). Never scaled: label text and
    /// the 5px dot keep their size at any magnification.
    pub fn label_layer_offset(&self, slot: &DockSlot) -> (f32, f32) {
        (slot.center - 40.0, self.height - self.label_height - 9.0)
    }

    /// Offset of the unscaled badge layer (badge rect at local
    /// `(pad, pad)`, 18x18) anchored to the tile's top-right.
    pub fn badge_layer_offset(&self, slot: &DockSlot, pad: f32) -> (f32, f32) {
        let tile = self.tile_rect(slot);
        (tile.right() - 9.0 - pad, tile.y - 5.0 - pad)
    }

    /// Vertical center of the icon row (window-relative). Icons grow
    /// around this line; labels sit below it.
    pub fn icon_center_y(&self) -> f32 {
        self.padding + self.max_size / 2.0
    }

    /// Tile rectangle for a slot (window-relative).
    pub fn tile_rect(&self, slot: &DockSlot) -> crate::geometry::Rect {
        crate::geometry::Rect::new(
            slot.center - slot.size / 2.0,
            self.icon_center_y() - slot.size / 2.0,
            slot.size,
            slot.size,
        )
    }

    /// Which tile is under a window-relative pointer position, if any.
    /// The label strip under each tile counts as part of its hit area.
    pub fn hit_test(&self, slots: &[DockSlot], px: f32, py: f32) -> Option<usize> {
        slots.iter().position(|slot| {
            let tile = self.tile_rect(slot);
            let hit = crate::geometry::Rect::new(tile.x, tile.y, tile.width, self.height - tile.y);
            hit.contains(px, py)
        })
    }
}

/// Place the Dock window inside a monitor work area (the area not
/// covered by the taskbar): horizontally centered, bottom edge
/// `margin` above the work area's bottom, so it floats over the
/// desktop without covering the taskbar. Width is clamped to the
/// work area on very narrow screens.
pub fn dock_placement(
    work_area: crate::geometry::Rect,
    metrics: &DockWindowMetrics,
    margin: f32,
) -> crate::geometry::Rect {
    let width = metrics.width.min(work_area.width);
    crate::geometry::Rect::new(
        work_area.x + (work_area.width - width) / 2.0,
        work_area.bottom() - margin - metrics.height,
        width,
        metrics.height,
    )
}

/// Label strip width beside a vertical Dock tile.
pub const VERTICAL_LABEL_WIDTH: f32 = 80.0;
/// Visible reveal strip when auto-hidden (logical px).
pub const AUTO_HIDE_REVEAL_PX: f32 = 4.0;

impl DockWindowMetrics {
    /// Window size for a position: bottom = (width, height);
    /// left/right transpose with a label strip beside the tiles.
    pub fn window_size(&self, position: DockPosition) -> (f32, f32) {
        match position {
            DockPosition::Bottom => (self.width, self.height),
            DockPosition::Left | DockPosition::Right => (
                self.padding * 2.0 + self.max_size + VERTICAL_LABEL_WIDTH,
                self.width,
            ),
        }
    }

    /// Tile rectangle for any position. Slot centers run along
    /// the Dock axis (x for bottom, y for left/right).
    pub fn tile_rect_position(
        &self,
        slot: &DockSlot,
        position: DockPosition,
    ) -> crate::geometry::Rect {
        match position {
            DockPosition::Bottom => self.tile_rect(slot),
            DockPosition::Left => crate::geometry::Rect::new(
                self.padding + (self.max_size - slot.size) / 2.0,
                slot.center - slot.size / 2.0,
                slot.size,
                slot.size,
            ),
            DockPosition::Right => {
                let (w, _) = self.window_size(position);
                crate::geometry::Rect::new(
                    w - self.padding - self.max_size + (self.max_size - slot.size) / 2.0,
                    slot.center - slot.size / 2.0,
                    slot.size,
                    slot.size,
                )
            }
        }
    }

    /// Label+dot layer offset for any position (unscaled layer,
    /// 80 wide; vertical: label beside tile, dot under label).
    pub fn label_layer_offset_position(
        &self,
        slot: &DockSlot,
        position: DockPosition,
    ) -> (f32, f32) {
        match position {
            DockPosition::Bottom => self.label_layer_offset(slot),
            DockPosition::Left => (
                self.padding + self.max_size + 4.0,
                slot.center - self.label_height / 2.0,
            ),
            DockPosition::Right => (4.0, slot.center - self.label_height / 2.0),
        }
    }

    /// Hit test for any position (tile + label strip).
    pub fn hit_test_position(
        &self,
        slots: &[DockSlot],
        position: DockPosition,
        px: f32,
        py: f32,
    ) -> Option<usize> {
        let (w, h) = self.window_size(position);
        slots.iter().position(|slot| {
            let tile = self.tile_rect_position(slot, position);
            let hit = match position {
                DockPosition::Bottom => {
                    crate::geometry::Rect::new(tile.x, tile.y, tile.width, h - tile.y)
                }
                DockPosition::Left | DockPosition::Right => {
                    crate::geometry::Rect::new(0.0, tile.y, w, tile.height)
                }
            };
            hit.contains(px, py)
        })
    }
}

/// Place the Dock window for a position inside a work area.
pub fn dock_placement_position(
    work_area: crate::geometry::Rect,
    metrics: &DockWindowMetrics,
    position: DockPosition,
    margin: f32,
) -> crate::geometry::Rect {
    let (w, h) = metrics.window_size(position);
    match position {
        DockPosition::Bottom => dock_placement(work_area, metrics, margin),
        DockPosition::Left => crate::geometry::Rect::new(
            work_area.x + margin,
            work_area.y + (work_area.height - h.min(work_area.height)) / 2.0,
            w,
            h.min(work_area.height),
        ),
        DockPosition::Right => crate::geometry::Rect::new(
            work_area.right() - margin - w,
            work_area.y + (work_area.height - h.min(work_area.height)) / 2.0,
            w,
            h.min(work_area.height),
        ),
    }
}

/// Auto-hide slide offset at progress 0 (shown) .. 1 (hidden,
/// only the reveal strip remains inside the work area edge).
pub fn auto_hide_offset(
    position: DockPosition,
    window_width: f32,
    window_height: f32,
    margin: f32,
    progress: f32,
) -> (f32, f32) {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    match position {
        DockPosition::Bottom => (0.0, (window_height + margin - AUTO_HIDE_REVEAL_PX) * p),
        DockPosition::Left => (-(window_width + margin - AUTO_HIDE_REVEAL_PX) * p, 0.0),
        DockPosition::Right => ((window_width + margin - AUTO_HIDE_REVEAL_PX) * p, 0.0),
    }
}

/// One monitor's geometry in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorGeometry {
    pub screen: crate::geometry::Rect,
    pub work_area: crate::geometry::Rect,
    pub primary: bool,
}

/// Which monitor the shell follows: the one containing the
/// foreground window center; primary (or first) as fallback.
/// The shell relocates as one unit (bar+Dock), like macOS's
/// active-display menu bar — it is not duplicated per monitor.
pub fn choose_active_monitor(
    monitors: &[MonitorGeometry],
    foreground_center: Option<(f32, f32)>,
) -> Option<usize> {
    if monitors.is_empty() {
        return None;
    }
    if let Some((x, y)) = foreground_center {
        if let Some(index) = monitors.iter().position(|m| m.screen.contains(x, y)) {
            return Some(index);
        }
    }
    Some(monitors.iter().position(|m| m.primary).unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnification_peaks_at_pointer_and_fades_out() {
        assert_eq!(magnified_size(0.0, 48.0, 96.0, 120.0), 96.0);
        assert_eq!(magnified_size(120.0, 48.0, 96.0, 120.0), 48.0);
        assert_eq!(magnified_size(999.0, 48.0, 96.0, 120.0), 48.0);
        let mid = magnified_size(60.0, 48.0, 96.0, 120.0);
        assert!(mid > 48.0 && mid < 96.0);
        // Symmetric.
        assert_eq!(
            magnified_size(-60.0, 48.0, 96.0, 120.0),
            magnified_size(60.0, 48.0, 96.0, 120.0)
        );
    }

    #[test]
    fn magnification_disabled_when_max_not_above_base() {
        assert_eq!(magnified_size(0.0, 48.0, 48.0, 120.0), 48.0);
    }

    #[test]
    fn layout_without_cursor_is_uniform() {
        let slots = layout(4, 48.0, 96.0, 8.0, None);
        assert_eq!(slots.len(), 4);
        assert!(slots.iter().all(|s| s.size == 48.0));
        assert_eq!(slots[0].center, 24.0);
        assert_eq!(slots[1].center, 80.0);
        assert_eq!(total_length(&slots), 4.0 * 48.0 + 3.0 * 8.0);
    }

    #[test]
    fn layout_with_cursor_grows_nearest_and_never_overlaps() {
        let slots = layout(5, 48.0, 96.0, 8.0, Some(24.0));
        assert!(slots[0].size > 90.0);
        assert!(slots[0].size > slots[1].size);
        assert!(slots[1].size > slots[4].size);
        for pair in slots.windows(2) {
            let gap = (pair[1].center - pair[1].size / 2.0) - (pair[0].center + pair[0].size / 2.0);
            assert!(gap >= 7.9, "icons overlap, gap={gap}");
        }
    }

    #[test]
    fn empty_dock_lays_out_empty() {
        assert!(layout(0, 48.0, 96.0, 8.0, Some(0.0)).is_empty());
        assert_eq!(total_length(&[]), 0.0);
    }

    #[test]
    fn window_metrics_fit_magnified_row() {
        let metrics = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        // Height leaves room for the largest icon plus its label.
        assert_eq!(metrics.height, 72.0 + 16.0 + 20.0);
        for i in 0..4 {
            let cursor = metrics.padding + i as f32 * 56.0 + 24.0;
            let slots = metrics.slots(4, Some(cursor));
            for slot in &slots {
                let tile = metrics.tile_rect(slot);
                assert!(tile.x >= 0.0, "tile escapes left: {tile:?}");
                assert!(
                    tile.right() <= metrics.width,
                    "tile escapes right: {tile:?}"
                );
                assert!(tile.y >= 0.0, "tile escapes top: {tile:?}");
            }
        }
        // Without magnification the window is smaller.
        let flat = dock_window_metrics(4, 48.0, 72.0, 8.0, false);
        assert!(flat.width < metrics.width);
        assert_eq!(flat.max_size, 48.0);
    }

    #[test]
    fn slots_are_centered_in_window() {
        let metrics = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let slots = metrics.slots(4, None);
        let left = slots.first().unwrap().center - slots.first().unwrap().size / 2.0;
        let right = slots.last().unwrap().center + slots.last().unwrap().size / 2.0;
        assert!((left - (metrics.width - right)).abs() < 0.01);
    }

    #[test]
    fn placement_centers_above_taskbar() {
        // 1920x1080 screen, taskbar eating the bottom 48px of work area.
        let work = crate::geometry::Rect::new(0.0, 0.0, 1920.0, 1032.0);
        let metrics = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let placed = dock_placement(work, &metrics, 8.0);
        assert_eq!(placed.bottom(), 1032.0 - 8.0);
        assert!((placed.center_x() - 960.0).abs() < 0.01);
        // Narrow work area clamps the width instead of overflowing.
        let narrow = crate::geometry::Rect::new(0.0, 0.0, 200.0, 600.0);
        assert_eq!(dock_placement(narrow, &metrics, 8.0).width, 200.0);
    }

    #[test]
    fn dock_hit_test() {
        let metrics = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let slots = metrics.slots(4, None);
        let first = metrics.tile_rect(&slots[0]);
        assert_eq!(
            metrics.hit_test(&slots, first.center_x(), metrics.icon_center_y()),
            Some(0)
        );
        // Label strip below the tile still hits.
        assert_eq!(
            metrics.hit_test(&slots, first.center_x(), metrics.height - 2.0),
            Some(0)
        );
        assert_eq!(metrics.hit_test(&slots, 1.0, 1.0), None);
    }

    #[test]
    fn animated_slots_scale_magnification_by_strength() {
        let metrics = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let cursor = metrics.width / 2.0;
        let flat = metrics.slots_animated(4, Some(cursor), 0.0);
        assert!(flat.iter().all(|slot| slot.size == 48.0));
        let half = metrics.slots_animated(4, Some(cursor), 0.5);
        let full = metrics.slots_animated(4, Some(cursor), 1.0);
        let half_max = half.iter().map(|s| s.size).fold(0.0f32, f32::max);
        let full_max = full.iter().map(|s| s.size).fold(0.0f32, f32::max);
        assert!(half_max > 48.0 && half_max < full_max);
        // Strength is clamped; NaN means flat, never a panic.
        assert_eq!(metrics.slots_animated(4, Some(cursor), 5.0), full);
        assert_eq!(metrics.slots_animated(4, Some(cursor), f32::NAN), flat);
        // Animated row stays inside the fixed window at any strength.
        for strength in [0.25, 0.5, 0.75, 1.0] {
            for slot in metrics.slots_animated(4, Some(cursor), strength) {
                let tile = metrics.tile_rect(&slot);
                assert!(tile.x >= 0.0 && tile.right() <= metrics.width);
            }
        }
    }

    #[test]
    fn layout_into_and_slots_into_match_allocating() {
        for count in [0usize, 1, 4, 16] {
            for cursor in [None, Some(0.0), Some(80.0), Some(500.0)] {
                let want = layout(count, 48.0, 72.0, 8.0, cursor);
                let mut out = Vec::with_capacity(32);
                let ptr = out.as_ptr();
                layout_into(count, 48.0, 72.0, 8.0, cursor, &mut out);
                assert_eq!(out, want);
                assert_eq!(out.as_ptr(), ptr, "capacity reused");
            }
            assert_eq!(
                base_total_length(count, 48.0, 8.0),
                total_length(&layout(count, 48.0, 48.0, 8.0, None))
            );
        }
        for base in [24.0f32, 48.0, 96.0] {
            let m = dock_window_metrics(4, base, base * 1.5, 8.0, true);
            for strength in [0.0f32, 0.5, 1.0] {
                for cursor in [None, Some(m.width / 2.0), Some(10.0)] {
                    let want = m.slots_animated(4, cursor, strength);
                    let mut out = Vec::with_capacity(8);
                    let ptr = out.as_ptr();
                    m.slots_animated_into(4, cursor, strength, &mut out);
                    assert_eq!(out, want);
                    assert_eq!(out.as_ptr(), ptr);
                }
            }
            assert_eq!(m.slots(4, Some(50.0)), {
                let mut v = Vec::new();
                m.slots_into(4, Some(50.0), &mut v);
                v
            });
        }
    }

    #[test]
    fn tile_transform_reproduces_tile_rect_downscale_only() {
        for base in [24.0f32, 48.0, 96.0] {
            let m = dock_window_metrics(4, base, base * 1.5, 8.0, true);
            let raster = m.max_size;
            let pad = 2.0;
            for strength in [0.0f32, 0.5, 1.0] {
                for slot in m.slots_animated(4, Some(m.width / 2.0), strength) {
                    let (ox, oy, scale) = m.tile_layer_transform(&slot, raster, pad);
                    let tile = m.tile_rect(&slot);
                    assert!(scale <= 1.0 + f32::EPSILON, "downscale only: {scale}");
                    assert!((ox + pad * scale - tile.x).abs() < 0.001);
                    assert!((oy + pad * scale - tile.y).abs() < 0.001);
                    assert!((scale * raster - slot.size).abs() < 0.001);
                    // Label layer never overlaps the tile layer:
                    // tile bottom <= label top (1px gap by construction).
                    let (_, ly) = m.label_layer_offset(&slot);
                    assert!(tile.bottom() <= ly + 0.001, "{tile:?} label_y={ly}");
                    let (bx, by) = m.badge_layer_offset(&slot, pad);
                    assert!((bx + pad - (tile.right() - 9.0)).abs() < 0.001);
                    assert!((by + pad - (tile.y - 5.0)).abs() < 0.001);
                    assert!(by + pad >= 0.0 || base < 48.0);
                }
            }
        }
    }

    #[test]
    fn vertical_placement_and_hit_test() {
        let m = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let work = crate::geometry::Rect::new(0.0, 0.0, 1920.0, 1032.0);
        let left = dock_placement_position(work, &m, DockPosition::Left, 8.0);
        assert_eq!(left.x, 8.0);
        assert!(left.width > m.max_size);
        assert_eq!(left.height, m.width);
        let right = dock_placement_position(work, &m, DockPosition::Right, 8.0);
        assert_eq!(right.right(), 1920.0 - 8.0);
        let slots = m.slots(4, None);
        let tile = m.tile_rect_position(&slots[1], DockPosition::Left);
        assert_eq!(
            m.hit_test_position(&slots, DockPosition::Left, tile.center_x(), slots[1].center),
            Some(1)
        );
        // Label strip beside tile also hits.
        assert_eq!(
            m.hit_test_position(
                &slots,
                DockPosition::Left,
                left.width - 4.0,
                slots[1].center
            ),
            Some(1)
        );
        let (lx, _) = m.label_layer_offset_position(&slots[0], DockPosition::Left);
        assert!(lx + VERTICAL_LABEL_WIDTH <= left.width);
        let (rx, _) = m.label_layer_offset_position(&slots[0], DockPosition::Right);
        assert_eq!(rx, 4.0);
    }

    #[test]
    fn auto_hide_leaves_reveal_strip() {
        assert_eq!(
            auto_hide_offset(DockPosition::Bottom, 300.0, 108.0, 8.0, 0.0),
            (0.0, 0.0)
        );
        let (_, dy) = auto_hide_offset(DockPosition::Bottom, 300.0, 108.0, 8.0, 1.0);
        assert_eq!(dy, 108.0 + 8.0 - AUTO_HIDE_REVEAL_PX);
        let (dx, _) = auto_hide_offset(DockPosition::Left, 172.0, 300.0, 8.0, 1.0);
        assert_eq!(dx, -(172.0 + 8.0 - AUTO_HIDE_REVEAL_PX));
        assert_eq!(
            auto_hide_offset(DockPosition::Right, 172.0, 300.0, 8.0, f32::NAN),
            (0.0, 0.0)
        );
    }

    #[test]
    fn active_monitor_follows_foreground() {
        let monitors = [
            MonitorGeometry {
                screen: crate::geometry::Rect::new(0.0, 0.0, 1920.0, 1080.0),
                work_area: crate::geometry::Rect::new(0.0, 0.0, 1920.0, 1032.0),
                primary: true,
            },
            MonitorGeometry {
                screen: crate::geometry::Rect::new(1920.0, 0.0, 1920.0, 1080.0),
                work_area: crate::geometry::Rect::new(1920.0, 0.0, 1920.0, 1032.0),
                primary: false,
            },
        ];
        assert_eq!(
            choose_active_monitor(&monitors, Some((2500.0, 500.0))),
            Some(1)
        );
        assert_eq!(
            choose_active_monitor(&monitors, Some((100.0, 500.0))),
            Some(0)
        );
        assert_eq!(choose_active_monitor(&monitors, None), Some(0));
        assert_eq!(choose_active_monitor(&[], Some((0.0, 0.0))), None);
    }
}
