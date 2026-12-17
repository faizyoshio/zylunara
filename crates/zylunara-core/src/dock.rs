//! Dock item model and magnification math.
//!
//! Pure geometry: given a pointer position, how big is each icon and where
//! does it sit? The Windows layer feeds real pointer coordinates in and
//! draws the result; it contains no layout decisions of its own.
//!
//! 0.20.0 layout (logical px): the glass pill is `base_size + 16` thick
//! (64 at the 48 default) with tiles anchored 11px above its bottom
//! edge — they grow *away* from the screen edge under magnification
//! (up to [`DOCK_MAGNIFICATION`]x), overflowing into a transparent
//! tooltip strip above/beside the pill instead of pushing the pill
//! taller. There are no text labels under tiles; the hovered tile's
//! name shows as a tooltip in that strip, and a 5px running-indicator
//! dot sits under each tile inside the pill (at the outer edge for
//! vertical Docks). The pill hugs the current row via
//! [`DockWindowMetrics::pill_rect_for_slots`].

use crate::geometry::Rect;

/// Transparent strip above a bottom Dock pill that holds the hover
/// tooltip (and the top of magnified tiles). Never clickable.
pub const DOCK_TOOLTIP_STRIP: f32 = 40.0;
/// Strip inside the pill under the tiles that holds the running dot.
pub const DOCK_INDICATOR_STRIP: f32 = 7.0;
/// Width of the transparent tooltip strip beside a vertical Dock pill.
pub const VERTICAL_TOOLTIP_WIDTH: f32 = 150.0;
/// Extra gap between the pinned group and the trailing built-ins.
pub const DOCK_SEPARATOR_WIDTH: f32 = 10.0;
/// Default gap between neighbouring Dock tiles (logical px).
pub const DOCK_SPACING: f32 = 6.0;
/// Default magnification factor: a fully magnified tile is
/// `base_size * DOCK_MAGNIFICATION` (66 at the 48 default).
pub const DOCK_MAGNIFICATION: f32 = 1.375;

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
    layout_into_sep(
        count,
        base_size,
        max_size,
        spacing,
        cursor,
        None,
        DOCK_SEPARATOR_WIDTH,
        out,
    );
}

/// [`layout_into`] with a separator gap: an extra `separator_width`
/// (on top of the normal `spacing`) is inserted *after* index
/// `separator_after`, in both the base centers the magnification
/// falloff measures from and the re-flowed centers.
#[allow(clippy::too_many_arguments)]
pub fn layout_into_sep(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    cursor: Option<f32>,
    separator_after: Option<usize>,
    separator_width: f32,
    out: &mut Vec<DockSlot>,
) {
    out.clear();
    if count == 0 {
        return;
    }
    let step = base_size + spacing;
    let influence = step * 2.5;
    for i in 0..count {
        let sep_shift = match separator_after {
            Some(sep) if i > sep => separator_width,
            _ => 0.0,
        };
        let base_center = step * i as f32 + base_size / 2.0 + sep_shift;
        let size = match cursor {
            Some(c) => magnified_size(c - base_center, base_size, max_size, influence),
            None => base_size,
        };
        out.push(DockSlot { center: 0.0, size });
    }
    let mut edge = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        slot.center = edge + slot.size / 2.0;
        edge += slot.size + spacing;
        if separator_after == Some(i) {
            edge += separator_width;
        }
    }
}

/// Total length of the un-magnified row, arithmetic form of
/// `total_length(&layout(count, base, base, spacing, None))`.
pub fn base_total_length(count: usize, base_size: f32, spacing: f32) -> f32 {
    base_total_length_sep(count, base_size, spacing, None, DOCK_SEPARATOR_WIDTH)
}

/// [`base_total_length`] including the separator gap (only when the
/// separator actually sits between two tiles).
pub fn base_total_length_sep(
    count: usize,
    base_size: f32,
    spacing: f32,
    separator_after: Option<usize>,
    separator_width: f32,
) -> f32 {
    if count == 0 {
        return 0.0;
    }
    let mut total = count as f32 * base_size + (count - 1) as f32 * spacing;
    if let Some(sep) = separator_after {
        if sep + 1 < count {
            total += separator_width;
        }
    }
    total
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
    /// Length along the Dock axis (window width for a bottom Dock,
    /// window height for a vertical one): widest magnified layout
    /// plus `2 * padding`.
    pub width: f32,
    /// Bottom-Dock window height: `tooltip_strip + pill_thickness`
    /// (104 at the 48 default). Vertical Docks transpose; see
    /// [`DockWindowMetrics::window_size`].
    pub height: f32,
    /// Padding between the glass edge and the icon row, along the axis.
    pub padding: f32,
    pub base_size: f32,
    pub max_size: f32,
    pub spacing: f32,
    /// Separator gap sits after this tile index, if any.
    pub separator_after: Option<usize>,
    pub separator_width: f32,
    /// Transparent tooltip strip thickness (bottom Dock).
    pub tooltip_strip: f32,
    /// Glass pill thickness across the axis: `base_size + 16`
    /// (64 at the 48 default).
    pub pill_thickness: f32,
    /// Running-dot strip inside the pill, under the tiles.
    pub indicator_strip: f32,
}

pub fn dock_window_metrics(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    magnification: bool,
) -> DockWindowMetrics {
    dock_window_metrics_with_separator(count, base_size, max_size, spacing, magnification, None)
}

/// [`dock_window_metrics`] with a separator gap after
/// `separator_after` (see [`layout_into_sep`]).
pub fn dock_window_metrics_with_separator(
    count: usize,
    base_size: f32,
    max_size: f32,
    spacing: f32,
    magnification: bool,
    separator_after: Option<usize>,
) -> DockWindowMetrics {
    let padding = 6.0;
    let separator_width = DOCK_SEPARATOR_WIDTH;
    let tooltip_strip = DOCK_TOOLTIP_STRIP;
    let pill_thickness = base_size + 16.0;
    let effective_max = if magnification {
        max_size.max(base_size)
    } else {
        base_size
    };
    // Worst-case width: try the pointer over each icon's base center and
    // keep the widest resulting layout.
    let step = base_size + spacing;
    let mut widest =
        base_total_length_sep(count, base_size, spacing, separator_after, separator_width);
    let mut slots = Vec::new();
    for i in 0..count {
        let sep_shift = match separator_after {
            Some(sep) if i > sep => separator_width,
            _ => 0.0,
        };
        let cursor = step * i as f32 + base_size / 2.0 + sep_shift;
        layout_into_sep(
            count,
            base_size,
            effective_max,
            spacing,
            Some(cursor),
            separator_after,
            separator_width,
            &mut slots,
        );
        widest = widest.max(total_length(&slots));
    }
    DockWindowMetrics {
        width: widest + padding * 2.0,
        height: tooltip_strip + pill_thickness,
        padding,
        base_size,
        max_size: effective_max,
        spacing,
        separator_after,
        separator_width,
        tooltip_strip,
        pill_thickness,
        indicator_strip: DOCK_INDICATOR_STRIP,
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
        let base_total = base_total_length_sep(
            count,
            self.base_size,
            self.spacing,
            self.separator_after,
            self.separator_width,
        );
        let row_left = (self.width - base_total) / 2.0;
        let cursor = cursor_x.map(|x| x - row_left);
        layout_into_sep(
            count,
            self.base_size,
            effective_max,
            self.spacing,
            cursor,
            self.separator_after,
            self.separator_width,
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

    /// Offset of the unscaled badge layer (badge rect at local
    /// `(pad, pad)`, 18x18) anchored to the tile's top-right.
    pub fn badge_layer_offset(&self, slot: &DockSlot, pad: f32) -> (f32, f32) {
        let tile = self.tile_rect(slot);
        (tile.right() - 9.0 - pad, tile.y - 5.0 - pad)
    }

    /// Vertical center of an un-magnified tile in a bottom Dock
    /// (window-relative): tiles anchor to the pill's bottom edge,
    /// 11px above the window bottom (indicator strip + gap).
    pub fn icon_center_y(&self) -> f32 {
        self.height - 11.0 - self.base_size / 2.0
    }

    /// Tile rectangle for a slot in a bottom Dock (window-relative).
    /// The tile's bottom edge is anchored 11px above the window
    /// bottom, so a magnified tile grows upward and may overflow
    /// into the tooltip strip above the pill.
    pub fn tile_rect(&self, slot: &DockSlot) -> Rect {
        Rect::new(
            slot.center - slot.size / 2.0,
            self.height - 11.0 - slot.size,
            slot.size,
            slot.size,
        )
    }

    /// Glass pill rectangle for a position (window-relative). The
    /// rest of the window is the transparent tooltip strip.
    pub fn pill_rect(&self, position: DockPosition) -> Rect {
        match position {
            DockPosition::Bottom => {
                Rect::new(0.0, self.tooltip_strip, self.width, self.pill_thickness)
            }
            DockPosition::Left => Rect::new(0.0, 0.0, self.pill_thickness, self.width),
            DockPosition::Right => {
                Rect::new(VERTICAL_TOOLTIP_WIDTH, 0.0, self.pill_thickness, self.width)
            }
        }
    }

    /// Glass pill rectangle hugging the current row of `slots`
    /// (0.20.0): the pill's axis length is
    /// `total_length(slots) + 2 * padding`, centered in the window
    /// along the axis, so the glass tracks the magnified row
    /// instead of always spanning the fixed window. Empty slots
    /// fall back to the full-window [`Self::pill_rect`].
    pub fn pill_rect_for_slots(&self, slots: &[DockSlot], position: DockPosition) -> Rect {
        if slots.is_empty() {
            return self.pill_rect(position);
        }
        let len = total_length(slots) + 2.0 * self.padding;
        match position {
            DockPosition::Bottom => Rect::new(
                (self.width - len) / 2.0,
                self.tooltip_strip,
                len,
                self.pill_thickness,
            ),
            DockPosition::Left => {
                Rect::new(0.0, (self.width - len) / 2.0, self.pill_thickness, len)
            }
            DockPosition::Right => Rect::new(
                VERTICAL_TOOLTIP_WIDTH,
                (self.width - len) / 2.0,
                self.pill_thickness,
                len,
            ),
        }
    }

    /// Top-left corner of the 5x5 running-indicator dot for a slot.
    /// Bottom: centered under the tile, inside the indicator strip.
    /// Vertical: at the pill's outer edge (3px in from the screen
    /// side), centered on the tile along the axis.
    pub fn indicator_offset(&self, slot: &DockSlot, position: DockPosition) -> (f32, f32) {
        match position {
            DockPosition::Bottom => (slot.center - 2.5, self.height - self.indicator_strip),
            DockPosition::Left => (3.0, slot.center - 2.5),
            DockPosition::Right => (
                VERTICAL_TOOLTIP_WIDTH + self.pill_thickness - 8.0,
                slot.center - 2.5,
            ),
        }
    }

    /// Tooltip bubble rectangle for a hovered slot, given the
    /// measured label text width. The bubble is `text_width + 16`
    /// wide and 24 tall, centered on the tile and clamped inside
    /// the window (2px margins).
    pub fn tooltip_rect(&self, slot: &DockSlot, position: DockPosition, text_width: f32) -> Rect {
        let text_width = if text_width.is_finite() {
            text_width.max(0.0)
        } else {
            0.0
        };
        match position {
            DockPosition::Bottom => {
                let w = (text_width + 16.0).min(self.width);
                let x = (slot.center - w / 2.0).clamp(2.0, (self.width - w - 2.0).max(2.0));
                Rect::new(x, 2.0, w, 24.0)
            }
            DockPosition::Left | DockPosition::Right => {
                // Remaining strip beside the pill, minus the 8px gap
                // to the pill and a 2px window-edge margin.
                let w = (text_width + 16.0).min(VERTICAL_TOOLTIP_WIDTH - 10.0);
                let x = match position {
                    DockPosition::Left => self.pill_thickness + 8.0,
                    _ => VERTICAL_TOOLTIP_WIDTH - 8.0 - w,
                };
                let y = (slot.center - 12.0).clamp(2.0, (self.width - 26.0).max(2.0));
                Rect::new(x, y, w, 24.0)
            }
        }
    }

    /// Separator hairline rectangle between the pinned group and
    /// the trailing group, or `None` when there is no separator
    /// between two tiles. `slots` must be the current layout (base
    /// sizes decide the gap midpoint, so the line does not wander
    /// under magnification).
    pub fn separator_rect(&self, slots: &[DockSlot], position: DockPosition) -> Option<Rect> {
        let sep = self.separator_after?;
        if sep + 1 >= slots.len() {
            return None;
        }
        let gap_mid = (slots[sep].center + self.base_size / 2.0 + slots[sep + 1].center
            - self.base_size / 2.0)
            / 2.0;
        Some(match position {
            DockPosition::Bottom => Rect::new(
                gap_mid - 0.75,
                self.tooltip_strip + 10.0,
                1.5,
                self.pill_thickness - 20.0,
            ),
            DockPosition::Left => Rect::new(10.0, gap_mid - 0.75, self.pill_thickness - 20.0, 1.5),
            DockPosition::Right => Rect::new(
                VERTICAL_TOOLTIP_WIDTH + 10.0,
                gap_mid - 0.75,
                self.pill_thickness - 20.0,
                1.5,
            ),
        })
    }

    /// Which tile the pointer is *hovering* (magnification +
    /// tooltip target), if any. More generous than [`Self::hit_test`]:
    /// the bottom Dock hovers from 14px into the tooltip strip
    /// (where magnified tiles overflow), and along the axis the
    /// nearest center wins within the row's span expanded by
    /// `base_size / 2 + spacing` at both ends — so the separator
    /// gap still hovers its nearest tile.
    pub fn hover_index(
        &self,
        slots: &[DockSlot],
        position: DockPosition,
        px: f32,
        py: f32,
    ) -> Option<usize> {
        if slots.is_empty() || !px.is_finite() || !py.is_finite() {
            return None;
        }
        // Reach covers a fully magnified end tile plus pill
        // padding, or the pill ends become a hover dead zone
        // that drops magnification under the cursor (audit M4).
        let reach = (self.max_size / 2.0 + self.padding).max(self.base_size / 2.0 + self.spacing);
        let first = slots.first().unwrap().center;
        let last = slots.last().unwrap().center;
        let axis = match position {
            DockPosition::Bottom => {
                if py < self.tooltip_strip - 14.0 || py > self.height {
                    return None;
                }
                if px < first - reach || px > last + reach {
                    return None;
                }
                px
            }
            DockPosition::Left | DockPosition::Right => {
                let pill = self.pill_rect(position);
                if px < pill.x - 8.0 || px > pill.right() + 8.0 {
                    return None;
                }
                if py < first - reach || py > last + reach {
                    return None;
                }
                py
            }
        };
        slots
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                (axis - a.center)
                    .abs()
                    .partial_cmp(&(axis - b.center).abs())
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
    }

    /// Which tile a *click* lands on in a bottom Dock, if any.
    /// Stricter than hover: the pointer must be inside the pill
    /// (`py >= tooltip_strip` — the tooltip strip is never
    /// clickable, even where a magnified tile overflows into it;
    /// that overflow still hovers via [`Self::hover_index`]) and
    /// within `slot.size / 2 + 2` of the tile center along the
    /// axis, so the separator gap is a dead zone.
    pub fn hit_test(&self, slots: &[DockSlot], px: f32, py: f32) -> Option<usize> {
        self.hit_test_position(slots, DockPosition::Bottom, px, py)
    }

    /// [`Self::hit_test`] for any position. Vertical Docks require
    /// the pointer inside the pill across the axis.
    pub fn hit_test_position(
        &self,
        slots: &[DockSlot],
        position: DockPosition,
        px: f32,
        py: f32,
    ) -> Option<usize> {
        let index = self.hover_index(slots, position, px, py)?;
        let slot = &slots[index];
        let (axis, inside_pill) = match position {
            DockPosition::Bottom => (px, py >= self.tooltip_strip),
            DockPosition::Left | DockPosition::Right => {
                let pill = self.pill_rect(position);
                (py, px >= pill.x && px <= pill.right())
            }
        };
        if inside_pill && (axis - slot.center).abs() <= slot.size / 2.0 + 2.0 {
            Some(index)
        } else {
            None
        }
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

/// Visible reveal strip when auto-hidden (logical px).
pub const AUTO_HIDE_REVEAL_PX: f32 = 4.0;

impl DockWindowMetrics {
    /// Window size for a position: bottom = (width, height);
    /// left/right transpose, with the tooltip strip beside the pill.
    pub fn window_size(&self, position: DockPosition) -> (f32, f32) {
        match position {
            DockPosition::Bottom => (self.width, self.height),
            DockPosition::Left | DockPosition::Right => {
                (VERTICAL_TOOLTIP_WIDTH + self.pill_thickness, self.width)
            }
        }
    }

    /// Tile rectangle for any position. Slot centers run along
    /// the Dock axis (x for bottom, y for left/right); vertical
    /// tiles center across the pill, so magnification overflows
    /// symmetrically into the tooltip strip / past the pill edge.
    pub fn tile_rect_position(&self, slot: &DockSlot, position: DockPosition) -> Rect {
        match position {
            DockPosition::Bottom => self.tile_rect(slot),
            DockPosition::Left => Rect::new(
                self.pill_thickness / 2.0 - slot.size / 2.0,
                slot.center - slot.size / 2.0,
                slot.size,
                slot.size,
            ),
            DockPosition::Right => Rect::new(
                VERTICAL_TOOLTIP_WIDTH + self.pill_thickness / 2.0 - slot.size / 2.0,
                slot.center - slot.size / 2.0,
                slot.size,
                slot.size,
            ),
        }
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

/// Auto-hide slide offset at progress 0 (shown) .. 1 (hidden).
///
/// The distance is based on the *pill* thickness, not the window
/// size: the window also carries a transparent tooltip strip, and
/// sliding by the full window size would leave only that invisible
/// strip at the work-area edge — nothing visible to hover, so the
/// Dock could never be revealed. Sliding by
/// `pill_thickness + margin - AUTO_HIDE_REVEAL_PX` leaves exactly
/// `AUTO_HIDE_REVEAL_PX` of the pill itself visible at the edge.
pub fn auto_hide_offset(
    position: DockPosition,
    pill_thickness: f32,
    margin: f32,
    progress: f32,
) -> (f32, f32) {
    let p = if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let distance = (pill_thickness + margin - AUTO_HIDE_REVEAL_PX).max(0.0) * p;
    match position {
        DockPosition::Bottom => (0.0, distance),
        DockPosition::Left => (-distance, 0.0),
        DockPosition::Right => (distance, 0.0),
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
        // 0.20.0 pill: 48 + 16 = 64 thick, 40 tooltip strip on top.
        assert_eq!(metrics.padding, 6.0);
        assert_eq!(metrics.pill_thickness, 64.0);
        assert_eq!(DOCK_TOOLTIP_STRIP, 40.0);
        assert_eq!(DOCK_INDICATOR_STRIP, 7.0);
        assert_eq!(DOCK_SEPARATOR_WIDTH, 10.0);
        assert_eq!(DOCK_SPACING, 6.0);
        assert_eq!(DOCK_MAGNIFICATION, 1.375);
        assert_eq!(metrics.tooltip_strip, DOCK_TOOLTIP_STRIP);
        assert_eq!(metrics.indicator_strip, DOCK_INDICATOR_STRIP);
        assert_eq!(metrics.height, 104.0);
        assert_eq!(metrics.separator_after, None);
        assert_eq!(
            metrics.pill_rect(DockPosition::Bottom),
            Rect::new(0.0, 40.0, metrics.width, 64.0)
        );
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
        // Indicator strip below the tile still hits (inside the pill).
        assert_eq!(
            metrics.hit_test(&slots, first.center_x(), metrics.height - 2.0),
            Some(0)
        );
        // Tooltip strip: hovers (magnified tiles overflow there)
        // but never clicks.
        assert_eq!(
            metrics.hover_index(&slots, DockPosition::Bottom, first.center_x(), 30.0),
            Some(0)
        );
        assert_eq!(metrics.hit_test(&slots, first.center_x(), 30.0), None);
        // Above the hover band nothing hovers either.
        assert_eq!(
            metrics.hover_index(&slots, DockPosition::Bottom, first.center_x(), 10.0),
            None
        );
        assert_eq!(metrics.hit_test(&slots, 1.0, 1.0), None);
        // Far past the row ends: no hover.
        assert_eq!(
            metrics.hover_index(
                &slots,
                DockPosition::Bottom,
                metrics.width + 100.0,
                metrics.icon_center_y()
            ),
            None
        );
    }

    #[test]
    fn separator_shifts_centers_and_widens_window() {
        // Layout level: centers after the separator move by exactly
        // the extra gap; centers before it do not move.
        let mut plain = Vec::new();
        layout_into(5, 48.0, 48.0, 8.0, None, &mut plain);
        let mut sep = Vec::new();
        layout_into_sep(5, 48.0, 48.0, 8.0, None, Some(1), 12.0, &mut sep);
        assert_eq!(sep[0].center, plain[0].center);
        assert_eq!(sep[1].center, plain[1].center);
        for i in 2..5 {
            assert_eq!(sep[i].center, plain[i].center + 12.0, "slot {i}");
        }
        assert_eq!(
            base_total_length_sep(5, 48.0, 8.0, Some(1), 12.0),
            base_total_length(5, 48.0, 8.0) + 12.0
        );
        // Separator after the last tile (or past the end) adds nothing.
        assert_eq!(
            base_total_length_sep(5, 48.0, 8.0, Some(4), 12.0),
            base_total_length(5, 48.0, 8.0)
        );
        // Window level: wider by (at most) the separator gap —
        // neighbours across the gap magnify slightly less, so the
        // widest magnified layout grows by a hair under 12. Flat
        // (no magnification) it is exactly separator_width wider.
        let plain_m = dock_window_metrics(5, 48.0, 72.0, 8.0, true);
        let sep_m = dock_window_metrics_with_separator(5, 48.0, 72.0, 8.0, true, Some(1));
        assert!(sep_m.width > plain_m.width);
        assert!(sep_m.width <= plain_m.width + DOCK_SEPARATOR_WIDTH);
        let plain_flat = dock_window_metrics(5, 48.0, 72.0, 8.0, false);
        let sep_flat = dock_window_metrics_with_separator(5, 48.0, 72.0, 8.0, false, Some(1));
        assert_eq!(sep_flat.width, plain_flat.width + DOCK_SEPARATOR_WIDTH);
        assert_eq!(sep_m.height, plain_m.height);
        assert_eq!(sep_m.separator_after, Some(1));
        assert_eq!(sep_m.separator_width, DOCK_SEPARATOR_WIDTH);
        // Slots from the metrics carry the gap (centered, so the
        // pre-separator group shifts left, the rest right).
        let plain_slots = plain_m.slots(5, None);
        let sep_slots = sep_m.slots(5, None);
        assert!(sep_slots[1].center < plain_slots[1].center);
        assert!(sep_slots[2].center > plain_slots[2].center);
        let gap = (sep_slots[2].center - 24.0) - (sep_slots[1].center + 24.0);
        assert_eq!(gap, 8.0 + DOCK_SEPARATOR_WIDTH);
    }

    #[test]
    fn separator_rect_and_dead_zone() {
        let m = dock_window_metrics_with_separator(5, 48.0, 72.0, 8.0, true, Some(1));
        let slots = m.slots(5, None);
        let rect = m.separator_rect(&slots, DockPosition::Bottom).unwrap();
        let gap_mid = (slots[1].center + 24.0 + slots[2].center - 24.0) / 2.0;
        assert_eq!(rect.x, gap_mid - 0.75);
        assert_eq!(rect.width, 1.5);
        assert_eq!(rect.y, m.tooltip_strip + 10.0);
        assert_eq!(rect.height, m.pill_thickness - 20.0);
        // No separator configured / separator past the end: None.
        let plain = dock_window_metrics(5, 48.0, 72.0, 8.0, true);
        assert_eq!(plain.separator_rect(&slots, DockPosition::Bottom), None);
        let past = dock_window_metrics_with_separator(5, 48.0, 72.0, 8.0, true, Some(4));
        assert_eq!(past.separator_rect(&slots, DockPosition::Bottom), None);
        // The separator gap hovers its nearest tile but clicks
        // nothing (dead zone).
        let y = m.icon_center_y();
        assert!(m
            .hover_index(&slots, DockPosition::Bottom, gap_mid, y)
            .is_some());
        assert_eq!(m.hit_test(&slots, gap_mid, y), None);
        // Tiles on both sides still click.
        assert_eq!(m.hit_test(&slots, slots[1].center, y), Some(1));
        assert_eq!(m.hit_test(&slots, slots[2].center, y), Some(2));
    }

    #[test]
    fn tooltip_clamps_at_edges() {
        let m = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let slots = m.slots(4, None);
        // First tile: bubble would overflow left, clamped to 2.
        let tip = m.tooltip_rect(&slots[0], DockPosition::Bottom, 120.0);
        assert_eq!(tip.x, 2.0);
        assert_eq!(tip.y, 2.0);
        assert_eq!(tip.height, 24.0);
        assert_eq!(tip.width, 136.0);
        // Last tile: clamped to the right margin.
        let tip = m.tooltip_rect(&slots[3], DockPosition::Bottom, 120.0);
        assert_eq!(tip.right(), m.width - 2.0);
        // Middle tile: centered on the tile.
        let tip = m.tooltip_rect(&slots[1], DockPosition::Bottom, 40.0);
        assert!((tip.center_x() - slots[1].center).abs() < 0.01);
        // Absurd text width clamps to the window.
        let tip = m.tooltip_rect(&slots[1], DockPosition::Bottom, 100_000.0);
        assert!(tip.width <= m.width);
        assert!(tip.x >= 0.0 && tip.right() <= m.width + 2.0);
    }

    #[test]
    fn indicator_sits_below_base_tile() {
        let m = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let slots = m.slots(4, None);
        let tile = m.tile_rect(&slots[0]);
        // Base tile bottom anchored 11 above the window bottom.
        assert_eq!(tile.bottom(), m.height - 11.0);
        assert_eq!(tile.y, m.tooltip_strip + 5.0);
        let (dx, dy) = m.indicator_offset(&slots[0], DockPosition::Bottom);
        assert_eq!(dx, slots[0].center - 2.5);
        assert_eq!(dy, m.height - 7.0);
        assert!(dy >= tile.bottom(), "dot below tile");
        assert!(dy + 5.0 <= m.height, "dot inside pill");
        assert_eq!(m.icon_center_y(), tile.y + 24.0);
    }

    #[test]
    fn magnified_tile_overflows_up_but_stays_in_window() {
        let m = dock_window_metrics(4, 48.0, 72.0, 8.0, true);
        let slots = m.slots(4, None);
        let cursor = slots[1].center;
        let slots = m.slots(4, Some(cursor));
        let big = slots
            .iter()
            .max_by(|a, b| a.size.partial_cmp(&b.size).unwrap())
            .unwrap();
        let tile = m.tile_rect(big);
        assert!(big.size > 48.0);
        // Grows up into the tooltip strip, bottom edge anchored.
        assert!(
            tile.y < m.tooltip_strip,
            "tile {tile:?} should overflow pill"
        );
        assert!(tile.y >= 0.0, "tile {tile:?} escapes window top");
        assert_eq!(tile.bottom(), m.height - 11.0);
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
                    // Tile bottom is anchored; the indicator dot
                    // below it never overlaps the tile.
                    assert_eq!(tile.bottom(), m.height - 11.0);
                    let (_, dy) = m.indicator_offset(&slot, DockPosition::Bottom);
                    assert!(dy >= tile.bottom());
                    let (bx, by) = m.badge_layer_offset(&slot, pad);
                    assert!((bx + pad - (tile.right() - 9.0)).abs() < 0.001);
                    assert!((by + pad - (tile.y - 5.0)).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn vertical_placement_and_hit_test() {
        let m = dock_window_metrics_with_separator(4, 48.0, 72.0, 8.0, true, Some(2));
        let work = crate::geometry::Rect::new(0.0, 0.0, 1920.0, 1032.0);
        let left = dock_placement_position(work, &m, DockPosition::Left, 8.0);
        assert_eq!(left.x, 8.0);
        // Window = tooltip strip + pill across, axis length down.
        assert_eq!(left.width, VERTICAL_TOOLTIP_WIDTH + m.pill_thickness);
        assert_eq!(left.height, m.width);
        assert_eq!(
            m.window_size(DockPosition::Left),
            (VERTICAL_TOOLTIP_WIDTH + 64.0, m.width)
        );
        assert_eq!(
            m.pill_rect(DockPosition::Left),
            Rect::new(0.0, 0.0, 64.0, m.width)
        );
        assert_eq!(
            m.pill_rect(DockPosition::Right),
            Rect::new(VERTICAL_TOOLTIP_WIDTH, 0.0, 64.0, m.width)
        );
        let right = dock_placement_position(work, &m, DockPosition::Right, 8.0);
        assert_eq!(right.right(), 1920.0 - 8.0);
        let slots = m.slots(4, None);
        // Tiles center across the pill.
        let tile = m.tile_rect_position(&slots[1], DockPosition::Left);
        assert_eq!(tile.center_x(), m.pill_thickness / 2.0);
        assert_eq!(
            m.hit_test_position(&slots, DockPosition::Left, tile.center_x(), slots[1].center),
            Some(1)
        );
        let tile_r = m.tile_rect_position(&slots[1], DockPosition::Right);
        assert_eq!(
            tile_r.center_x(),
            VERTICAL_TOOLTIP_WIDTH + m.pill_thickness / 2.0
        );
        assert_eq!(
            m.hit_test_position(
                &slots,
                DockPosition::Right,
                tile_r.center_x(),
                slots[1].center
            ),
            Some(1)
        );
        // Tooltip strip beside the pill hovers but never clicks.
        assert_eq!(
            m.hover_index(
                &slots,
                DockPosition::Left,
                left.width - 4.0,
                slots[1].center
            ),
            None,
            "far side of tooltip strip is outside hover reach"
        );
        assert_eq!(
            m.hover_index(
                &slots,
                DockPosition::Left,
                m.pill_thickness + 4.0,
                slots[1].center
            ),
            Some(1)
        );
        assert_eq!(
            m.hit_test_position(
                &slots,
                DockPosition::Left,
                m.pill_thickness + 4.0,
                slots[1].center
            ),
            None
        );
        // Tooltip bubble sits beside the pill, clamped in-window.
        let tip = m.tooltip_rect(&slots[0], DockPosition::Left, 60.0);
        assert_eq!(tip.x, m.pill_thickness + 8.0);
        assert_eq!(tip.width, 76.0);
        assert!(tip.y >= 2.0 && tip.bottom() <= m.width - 2.0);
        let tip = m.tooltip_rect(&slots[3], DockPosition::Right, 60.0);
        assert_eq!(tip.right(), VERTICAL_TOOLTIP_WIDTH - 8.0);
        assert!(tip.y >= 2.0 && tip.bottom() <= m.width - 2.0);
        // Over-wide tooltip clamps to the strip.
        let tip = m.tooltip_rect(&slots[1], DockPosition::Left, 10_000.0);
        assert!(tip.right() <= left.width - 2.0);
        // Indicator dot: outer pill edge, centered on the tile.
        let (dx, dy) = m.indicator_offset(&slots[1], DockPosition::Left);
        assert_eq!(dx, 3.0);
        assert_eq!(dy, slots[1].center - 2.5);
        let (dx, dy) = m.indicator_offset(&slots[1], DockPosition::Right);
        assert_eq!(dx, VERTICAL_TOOLTIP_WIDTH + m.pill_thickness - 8.0);
        assert_eq!(dy, slots[1].center - 2.5);
        // Separator hairline runs across the pill.
        let sep = m.separator_rect(&slots, DockPosition::Left).unwrap();
        assert_eq!(sep.x, 10.0);
        assert_eq!(sep.width, m.pill_thickness - 20.0);
        assert_eq!(sep.height, 1.5);
        let sep_r = m.separator_rect(&slots, DockPosition::Right).unwrap();
        assert_eq!(sep_r.x, VERTICAL_TOOLTIP_WIDTH + 10.0);
        assert_eq!(sep_r.y, sep.y);
        assert_eq!(sep_r.width, sep.width);
        assert_eq!(sep_r.height, 1.5);
    }

    #[test]
    fn pill_rect_for_slots_hugs_row_and_falls_back_when_empty() {
        let m = dock_window_metrics(4, 48.0, 66.0, DOCK_SPACING, true);
        let slots = m.slots(4, None);
        let len = total_length(&slots) + 2.0 * m.padding;
        assert_eq!(
            m.pill_rect_for_slots(&slots, DockPosition::Bottom),
            Rect::new(
                (m.width - len) / 2.0,
                m.tooltip_strip,
                len,
                m.pill_thickness
            )
        );
        assert_eq!(
            m.pill_rect_for_slots(&slots, DockPosition::Left),
            Rect::new(0.0, (m.width - len) / 2.0, m.pill_thickness, len)
        );
        assert_eq!(
            m.pill_rect_for_slots(&slots, DockPosition::Right),
            Rect::new(
                VERTICAL_TOOLTIP_WIDTH,
                (m.width - len) / 2.0,
                m.pill_thickness,
                len
            )
        );
        // Centered on the window axis in every position.
        let pill = m.pill_rect_for_slots(&slots, DockPosition::Bottom);
        assert!((pill.center_x() - m.width / 2.0).abs() < 0.01);
        // Empty slots: full-window pill_rect fallback.
        for position in [
            DockPosition::Bottom,
            DockPosition::Left,
            DockPosition::Right,
        ] {
            assert_eq!(m.pill_rect_for_slots(&[], position), m.pill_rect(position));
        }
    }

    #[test]
    fn auto_hide_leaves_reveal_strip() {
        // Pill thickness 72, margin 8: fully hidden slides by
        // 72 + 8 - 4 = 76, leaving 4px of the *pill* (not the
        // transparent tooltip strip) at the work-area edge.
        assert_eq!(
            auto_hide_offset(DockPosition::Bottom, 72.0, 8.0, 0.0),
            (0.0, 0.0)
        );
        let (_, dy) = auto_hide_offset(DockPosition::Bottom, 72.0, 8.0, 1.0);
        assert_eq!(dy, 72.0 + 8.0 - AUTO_HIDE_REVEAL_PX);
        let (dx, _) = auto_hide_offset(DockPosition::Left, 72.0, 8.0, 1.0);
        assert_eq!(dx, -(72.0 + 8.0 - AUTO_HIDE_REVEAL_PX));
        let (dx, _) = auto_hide_offset(DockPosition::Right, 72.0, 8.0, 1.0);
        assert_eq!(dx, 72.0 + 8.0 - AUTO_HIDE_REVEAL_PX);
        // Half progress slides half the distance; NaN shows.
        let (_, dy) = auto_hide_offset(DockPosition::Bottom, 72.0, 8.0, 0.5);
        assert_eq!(dy, (72.0 + 8.0 - AUTO_HIDE_REVEAL_PX) / 2.0);
        assert_eq!(
            auto_hide_offset(DockPosition::Right, 72.0, 8.0, f32::NAN),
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
