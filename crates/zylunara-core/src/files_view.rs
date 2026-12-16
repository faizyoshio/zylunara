//! Layout math and selection state for the file-manager content area.
//!
//! [`ViewLayout`] answers the virtualization questions — how tall is the
//! content, which indices are visible for a scroll offset, where does an
//! index sit, what index is under a point — without knowing about
//! windows or drawing. Coordinates are content coordinates in logical
//! pixels: the caller subtracts its scroll offset before hit-testing
//! and adds it back (or translates) when drawing.

use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMode {
    Grid,
    List,
}

/// Target grid cell size; actual cell width stretches so columns fill
/// the viewport exactly.
pub const GRID_CELL_WIDTH: f32 = 104.0;
pub const GRID_CELL_HEIGHT: f32 = 96.0;
pub const LIST_ROW_HEIGHT: f32 = 28.0;

/// A cell's rectangle in content coordinates. Local to this module so
/// the view math does not depend on the shared geometry types.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CellRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewLayout {
    pub mode: ViewMode,
    pub columns: usize,
    pub cell_width: f32,
    pub cell_height: f32,
    pub total_height: f32,
    /// First index to render (includes one overscan row above).
    pub visible_start: usize,
    /// One past the last index to render (includes one overscan row
    /// below), clamped to the item count.
    pub visible_end: usize,
}

fn sane(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        fallback
    }
}

impl ViewLayout {
    /// Compute layout for `count` items in a viewport of the given size
    /// scrolled to `scroll_y`. Scroll is clamped to the content, so an
    /// out-of-range offset (shrinking folder, huge fling) still yields
    /// a valid visible window. Degenerate viewport sizes fall back to
    /// one column rather than dividing by zero.
    pub fn compute(
        count: usize,
        viewport_width: f32,
        viewport_height: f32,
        mode: ViewMode,
        scroll_y: f32,
    ) -> ViewLayout {
        let width = sane(viewport_width, GRID_CELL_WIDTH);
        let height = if viewport_height.is_finite() && viewport_height > 0.0 {
            viewport_height
        } else {
            0.0
        };
        let (columns, cell_width, cell_height) = match mode {
            ViewMode::Grid => {
                let columns = ((width / GRID_CELL_WIDTH).floor() as usize).max(1);
                (columns, width / columns as f32, GRID_CELL_HEIGHT)
            }
            ViewMode::List => (1, width, LIST_ROW_HEIGHT),
        };
        let rows = count.div_ceil(columns);
        let total_height = rows as f32 * cell_height;
        let max_scroll = (total_height - height).max(0.0);
        let scroll = if scroll_y.is_finite() {
            scroll_y.clamp(0.0, max_scroll)
        } else {
            0.0
        };
        let (visible_start, visible_end) = if count == 0 {
            (0, 0)
        } else {
            let first_row = (scroll / cell_height).floor() as usize;
            let start_row = first_row.saturating_sub(1); // overscan above
            let end_row = (((scroll + height) / cell_height).ceil() as usize)
                .saturating_add(1) // overscan below
                .min(rows);
            (
                (start_row * columns).min(count),
                (end_row * columns).min(count),
            )
        };
        ViewLayout {
            mode,
            columns,
            cell_width,
            cell_height,
            total_height,
            visible_start,
            visible_end,
        }
    }

    /// Rectangle of `index` in content coordinates (scroll not applied).
    pub fn rect_of(&self, index: usize) -> CellRect {
        let columns = self.columns.max(1);
        let column = index % columns;
        let row = index / columns;
        CellRect {
            x: column as f32 * self.cell_width,
            y: row as f32 * self.cell_height,
            width: self.cell_width,
            height: self.cell_height,
        }
    }

    /// Index under a content-coordinate point, or `None` for points
    /// outside the grid, past the last item, or in the empty tail of a
    /// partially filled last row.
    pub fn index_at(&self, count: usize, x: f32, y: f32) -> Option<usize> {
        if count == 0 || !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 {
            return None;
        }
        if self.cell_width <= 0.0 || self.cell_height <= 0.0 {
            return None;
        }
        let column = (x / self.cell_width).floor() as usize;
        if column >= self.columns.max(1) {
            return None;
        }
        let row = (y / self.cell_height).floor() as usize;
        let index = row.checked_mul(self.columns.max(1))?.checked_add(column)?;
        if index < count {
            Some(index)
        } else {
            None
        }
    }

    /// Keyboard navigation: move `current` by (`dx`, `dy`) cells,
    /// clamped to the item range. Vertical moves keep the column
    /// (landing on the last item if the final row is short);
    /// horizontal moves step linearly across row boundaries. Returns
    /// 0 when there are no items.
    pub fn move_index(&self, count: usize, current: usize, dx: i32, dy: i32) -> usize {
        if count == 0 {
            return 0;
        }
        let current = current.min(count - 1);
        let columns = self.columns.max(1);
        if dy != 0 && dx == 0 {
            let rows = count.div_ceil(columns);
            let row = current / columns;
            let column = current % columns;
            let new_row = (row as i64 + dy as i64).clamp(0, rows.saturating_sub(1) as i64);
            let index = new_row as usize * columns + column;
            return index.min(count - 1);
        }
        let delta = dy as i64 * columns as i64 + dx as i64;
        (current as i64 + delta).clamp(0, count as i64 - 1) as usize
    }
}

/// Multi-selection with an anchor (where a shift-range starts) and a
/// focus (the keyboard cursor). Indices are kept in a sorted set so
/// `indices()` is always in display order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Selection {
    anchor: Option<usize>,
    focus: Option<usize>,
    set: BTreeSet<usize>,
}

impl Selection {
    pub fn new() -> Self {
        Selection::default()
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.focus = None;
        self.set.clear();
    }

    /// Apply a click on `index` with modifier state:
    /// plain replaces the selection, Ctrl toggles one item, Shift
    /// selects the range from the anchor, Ctrl+Shift adds that range
    /// to the existing selection.
    pub fn click(&mut self, index: usize, ctrl: bool, shift: bool) {
        if shift {
            if let Some(anchor) = self.anchor {
                let (lo, hi) = if anchor <= index {
                    (anchor, index)
                } else {
                    (index, anchor)
                };
                if !ctrl {
                    self.set.clear();
                }
                self.set.extend(lo..=hi);
                self.focus = Some(index);
                return;
            }
            // Shift with no anchor behaves like a plain click.
        }
        if ctrl {
            if !self.set.remove(&index) {
                self.set.insert(index);
            }
            self.anchor = Some(index);
            self.focus = Some(index);
        } else {
            self.set.clear();
            self.set.insert(index);
            self.anchor = Some(index);
            self.focus = Some(index);
        }
    }

    pub fn select_all(&mut self, count: usize) {
        self.set = (0..count).collect();
        self.anchor = if count > 0 { Some(0) } else { None };
        self.focus = count.checked_sub(1);
    }

    /// Drop indices at or beyond `count` (the listing shrank), fixing
    /// anchor/focus so they never point past the end.
    pub fn prune(&mut self, count: usize) {
        self.set.retain(|index| *index < count);
        if self.anchor.is_some_and(|a| a >= count) {
            self.anchor = self.set.iter().next().copied();
        }
        if self.focus.is_some_and(|f| f >= count) {
            self.focus = self.set.iter().next_back().copied();
        }
    }

    /// Remap the selection by path identity after the display order
    /// changed (scan batch arrived, sort key changed, filter/hidden
    /// toggled, rescan rebuilt the listing).
    ///
    /// Indices alone are positional: without this, a re-sort silently
    /// re-points the selection at different files and a destructive
    /// operation can hit the wrong target (Phase 4 audit H1). Paths
    /// are compared case-insensitively with `/` treated as `\`,
    /// matching Windows path semantics. Selected paths that no longer
    /// exist in `new_paths` drop out; anchor/focus follow their path
    /// or fall back to the nearest surviving selected index.
    pub fn remap(&mut self, old_paths: &[String], new_paths: &[String]) {
        fn key(path: &str) -> String {
            path.replace('/', "\\").to_ascii_lowercase()
        }
        let position = |path: &str| {
            let wanted = key(path);
            new_paths.iter().position(|p| key(p) == wanted)
        };
        let selected: Vec<String> = self
            .set
            .iter()
            .filter_map(|&index| old_paths.get(index).cloned())
            .collect();
        let anchor_path = self.anchor.and_then(|i| old_paths.get(i).cloned());
        let focus_path = self.focus.and_then(|i| old_paths.get(i).cloned());
        self.set = selected.iter().filter_map(|path| position(path)).collect();
        self.anchor = anchor_path
            .as_deref()
            .and_then(position)
            .or_else(|| self.set.iter().next().copied());
        self.focus = focus_path
            .as_deref()
            .and_then(position)
            .or_else(|| self.set.iter().next_back().copied());
        if self.set.is_empty() {
            self.anchor = None;
            self.focus = None;
        }
    }

    pub fn contains(&self, index: usize) -> bool {
        self.set.contains(&index)
    }

    /// Selected indices in ascending (display) order.
    pub fn indices(&self) -> Vec<usize> {
        self.set.iter().copied().collect()
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }

    pub fn focus(&self) -> Option<usize> {
        self.focus
    }

    pub fn anchor(&self) -> Option<usize> {
        self.anchor
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_columns_and_total_height() {
        let layout = ViewLayout::compute(25, 1040.0, 960.0, ViewMode::Grid, 0.0);
        assert_eq!(layout.columns, 10);
        assert_eq!(layout.cell_width, 104.0);
        assert_eq!(layout.cell_height, 96.0);
        assert_eq!(layout.total_height, 288.0); // 3 rows
        assert_eq!(layout.visible_start, 0);
        assert_eq!(layout.visible_end, 25);
    }

    #[test]
    fn grid_stretches_cells_and_never_zero_columns() {
        // 500px fits 4 target cells; they stretch to 125 each.
        let layout = ViewLayout::compute(8, 500.0, 400.0, ViewMode::Grid, 0.0);
        assert_eq!(layout.columns, 4);
        assert_eq!(layout.cell_width, 125.0);
        // Narrower than one cell, and degenerate sizes, stay 1 column.
        assert_eq!(
            ViewLayout::compute(3, 60.0, 400.0, ViewMode::Grid, 0.0).columns,
            1
        );
        assert_eq!(
            ViewLayout::compute(3, 0.0, 0.0, ViewMode::Grid, f32::NAN).columns,
            1
        );
    }

    #[test]
    fn list_mode_is_one_full_width_column() {
        let layout = ViewLayout::compute(100, 800.0, 280.0, ViewMode::List, 0.0);
        assert_eq!(layout.columns, 1);
        assert_eq!(layout.cell_width, 800.0);
        assert_eq!(layout.cell_height, 28.0);
        assert_eq!(layout.total_height, 2800.0);
        // 10 rows visible + 1 overscan.
        assert_eq!(layout.visible_start, 0);
        assert_eq!(layout.visible_end, 11);
    }

    #[test]
    fn ten_thousand_items_window_at_start_middle_end() {
        // 10 columns, 1000 rows, 10 rows per viewport.
        let start = ViewLayout::compute(10_000, 1040.0, 960.0, ViewMode::Grid, 0.0);
        assert_eq!(start.total_height, 96_000.0);
        assert_eq!((start.visible_start, start.visible_end), (0, 110));

        let middle = ViewLayout::compute(10_000, 1040.0, 960.0, ViewMode::Grid, 48_000.0);
        assert_eq!((middle.visible_start, middle.visible_end), (4_990, 5_110));

        // Scrolling far past the end clamps to the last viewport.
        let end = ViewLayout::compute(10_000, 1040.0, 960.0, ViewMode::Grid, 1.0e9);
        assert_eq!((end.visible_start, end.visible_end), (9_890, 10_000));

        // Negative scroll clamps to the top.
        let neg = ViewLayout::compute(10_000, 1040.0, 960.0, ViewMode::Grid, -500.0);
        assert_eq!((neg.visible_start, neg.visible_end), (0, 110));
    }

    #[test]
    fn empty_and_partial_last_row() {
        let empty = ViewLayout::compute(0, 1040.0, 960.0, ViewMode::Grid, 100.0);
        assert_eq!(empty.total_height, 0.0);
        assert_eq!((empty.visible_start, empty.visible_end), (0, 0));
        assert_eq!(empty.index_at(0, 10.0, 10.0), None);
        assert_eq!(empty.move_index(0, 0, 1, 1), 0);

        // 95 items in 10 columns: last row holds 5.
        let layout = ViewLayout::compute(95, 1040.0, 960.0, ViewMode::Grid, 0.0);
        assert_eq!(layout.total_height, 960.0);
        assert_eq!(
            layout.index_at(95, 4.0 * 104.0 + 1.0, 9.0 * 96.0 + 1.0),
            Some(94)
        );
        assert_eq!(
            layout.index_at(95, 5.0 * 104.0 + 1.0, 9.0 * 96.0 + 1.0),
            None
        );
    }

    #[test]
    fn rect_of_and_index_at_round_trip() {
        let layout = ViewLayout::compute(100, 1040.0, 960.0, ViewMode::Grid, 0.0);
        let rect = layout.rect_of(23);
        assert_eq!(
            rect,
            CellRect {
                x: 312.0,
                y: 192.0,
                width: 104.0,
                height: 96.0
            }
        );
        assert_eq!(layout.index_at(100, rect.x, rect.y), Some(23));
        assert_eq!(
            layout.index_at(100, rect.x + rect.width - 0.1, rect.y + rect.height - 0.1),
            Some(23)
        );
        // Outside: left, above, beyond the last column, past the end.
        assert_eq!(layout.index_at(100, -1.0, 10.0), None);
        assert_eq!(layout.index_at(100, 10.0, -1.0), None);
        assert_eq!(layout.index_at(100, 1040.0, 10.0), None);
        assert_eq!(layout.index_at(100, 10.0, 960.0), None);
        assert_eq!(layout.index_at(100, f32::INFINITY, 10.0), None);
        assert_eq!(layout.index_at(100, 10.0, f32::NAN), None);
    }

    #[test]
    fn move_index_grid_aware_and_clamped() {
        let layout = ViewLayout::compute(95, 1040.0, 960.0, ViewMode::Grid, 0.0);
        assert_eq!(layout.move_index(95, 0, 1, 0), 1);
        assert_eq!(layout.move_index(95, 0, -1, 0), 0);
        assert_eq!(layout.move_index(95, 0, 0, 1), 10);
        assert_eq!(layout.move_index(95, 5, 0, -1), 5); // already top row
        assert_eq!(layout.move_index(95, 9, 1, 0), 10); // wraps to next row
                                                        // Down from column 8 of row 8: last row has only 5 items.
        assert_eq!(layout.move_index(95, 88, 0, 1), 94);
        assert_eq!(layout.move_index(95, 94, 1, 0), 94);
        assert_eq!(layout.move_index(95, 94, 0, 1), 94);
        // Out-of-range current clamps first.
        assert_eq!(layout.move_index(95, 500, -1, 0), 93);
    }

    #[test]
    fn move_index_list_mode() {
        let layout = ViewLayout::compute(50, 800.0, 280.0, ViewMode::List, 0.0);
        assert_eq!(layout.move_index(50, 10, 0, 1), 11);
        assert_eq!(layout.move_index(50, 10, 0, -1), 9);
        assert_eq!(layout.move_index(50, 0, 0, -1), 0);
        assert_eq!(layout.move_index(50, 49, 0, 1), 49);
    }

    #[test]
    fn selection_plain_ctrl_shift() {
        let mut sel = Selection::new();
        assert!(sel.is_empty());
        sel.click(3, false, false);
        assert_eq!(sel.indices(), vec![3]);
        assert_eq!(sel.focus(), Some(3));

        sel.click(5, true, false); // ctrl adds
        assert_eq!(sel.indices(), vec![3, 5]);
        sel.click(3, true, false); // ctrl toggles off
        assert_eq!(sel.indices(), vec![5]);
        assert!(!sel.contains(3) && sel.contains(5));
        assert_eq!(sel.len(), 1);

        sel.click(2, false, false); // plain replaces, sets anchor
        sel.click(6, false, true); // shift range 2..=6
        assert_eq!(sel.indices(), vec![2, 3, 4, 5, 6]);
        assert_eq!(sel.anchor(), Some(2));
        assert_eq!(sel.focus(), Some(6));
        sel.click(0, false, true); // shift back above the anchor
        assert_eq!(sel.indices(), vec![0, 1, 2]);
    }

    #[test]
    fn selection_ctrl_shift_unions_and_shift_without_anchor() {
        let mut sel = Selection::new();
        sel.click(4, false, true); // no anchor: plain click
        assert_eq!(sel.indices(), vec![4]);
        sel.click(1, true, false);
        assert_eq!(sel.indices(), vec![1, 4]);
        // Anchor is 1 after the ctrl click; ctrl+shift to 3 unions 1..=3.
        sel.click(3, true, true);
        assert_eq!(sel.indices(), vec![1, 2, 3, 4]);
    }

    fn paths(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| format!(r"C:\data\{n}")).collect()
    }

    #[test]
    fn selection_remap_follows_paths_across_resort_and_scan_batch() {
        // Display order before: a, b, c. User selects b and c.
        let old = paths(&["a.txt", "b.txt", "c.txt"]);
        let mut sel = Selection::new();
        sel.click(1, false, false);
        sel.click(2, true, false);
        // A scan batch arrives and the re-sort interleaves new files:
        // b and c move to indices 2 and 4. The selection must still
        // mean b and c, not whatever now sits at 1 and 2.
        let new = paths(&["a.txt", "aa.txt", "b.txt", "bb.txt", "c.txt"]);
        sel.remap(&old, &new);
        assert_eq!(sel.indices(), vec![2, 4]);
        assert_eq!(sel.focus(), Some(4));
        // Sort-key change reverses the order entirely.
        let reversed: Vec<String> = new.iter().rev().cloned().collect();
        sel.remap(&new, &reversed);
        assert_eq!(sel.indices(), vec![0, 2]); // c, b
        assert_eq!(sel.focus(), Some(0)); // focus was c
    }

    #[test]
    fn selection_remap_drops_vanished_paths_and_fixes_anchor_focus() {
        let old = paths(&["a.txt", "b.txt", "c.txt"]);
        let mut sel = Selection::new();
        sel.click(0, false, false);
        sel.click(2, false, true); // select all, anchor a, focus c
                                   // Rescan: a and c were deleted externally, only b remains
                                   // (with different casing / separator spelling).
        let new = vec![r"c:/data/B.TXT".to_string()];
        sel.remap(&old, &new);
        assert_eq!(sel.indices(), vec![0]);
        assert_eq!(sel.anchor(), Some(0));
        assert_eq!(sel.focus(), Some(0));
        // Everything vanished: selection empties, no stale indices.
        sel.remap(&new, &[]);
        assert!(sel.is_empty());
        assert_eq!(sel.anchor(), None);
        assert_eq!(sel.focus(), None);
    }

    #[test]
    fn selection_all_clear_prune() {
        let mut sel = Selection::new();
        sel.select_all(4);
        assert_eq!(sel.indices(), vec![0, 1, 2, 3]);
        assert_eq!(sel.focus(), Some(3));
        sel.prune(2);
        assert_eq!(sel.indices(), vec![0, 1]);
        assert_eq!(sel.focus(), Some(1));
        sel.clear();
        assert!(sel.is_empty());
        assert_eq!(sel.focus(), None);
        sel.select_all(0);
        assert!(sel.is_empty());
        assert_eq!(sel.anchor(), None);
    }
}
