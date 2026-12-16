//! AppBar / reserved-edge geometry.
//!
//! When the top bar registers as a Windows AppBar, the shell reserves
//! a strip at the top edge of the screen: maximized windows then stop
//! below the bar instead of sliding underneath it. The Win32 calls
//! (`SHAppBarMessage`) live in the platform layer; the rectangle math
//! they need — proposed bar rect, the rect Windows may hand back, and
//! the work area that results — lives here so it can be unit-tested.
//!
//! All values are logical pixels in screen coordinates (the platform
//! layer scales to physical pixels for the actual AppBar calls).

use crate::geometry::Rect;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenEdge {
    Top,
    Bottom,
    Left,
    Right,
}

impl ScreenEdge {
    /// The `ABE_*` value `SHAppBarMessage` expects for this edge.
    pub fn appbar_edge_value(self) -> u32 {
        match self {
            ScreenEdge::Left => 0,
            ScreenEdge::Top => 1,
            ScreenEdge::Right => 2,
            ScreenEdge::Bottom => 3,
        }
    }
}

/// The rectangle to propose to `ABM_QUERYPOS`/`ABM_SETPOS` for a bar
/// of `thickness` logical pixels reserving `edge` of `screen`.
/// Thickness is clamped so a bogus setting can never reserve the
/// whole screen: at most a quarter of the relevant dimension.
pub fn proposed_appbar_rect(screen: Rect, edge: ScreenEdge, thickness: f32) -> Rect {
    let limit = match edge {
        ScreenEdge::Top | ScreenEdge::Bottom => screen.height / 4.0,
        ScreenEdge::Left | ScreenEdge::Right => screen.width / 4.0,
    };
    let thickness = thickness.clamp(0.0, limit.max(0.0));
    match edge {
        ScreenEdge::Top => Rect::new(screen.x, screen.y, screen.width, thickness),
        ScreenEdge::Bottom => Rect::new(
            screen.x,
            screen.bottom() - thickness,
            screen.width,
            thickness,
        ),
        ScreenEdge::Left => Rect::new(screen.x, screen.y, thickness, screen.height),
        ScreenEdge::Right => Rect::new(
            screen.right() - thickness,
            screen.y,
            thickness,
            screen.height,
        ),
    }
}

/// Given the rectangle Windows approved for the AppBar (which may
/// differ from the proposal if another AppBar already owns part of
/// the edge), the bar keeps its own thickness but anchors to the
/// approved edge position. Returns the final bar rectangle.
pub fn approved_bar_rect(screen: Rect, edge: ScreenEdge, thickness: f32, approved: Rect) -> Rect {
    let proposed = proposed_appbar_rect(screen, edge, thickness);
    match edge {
        // Another AppBar above us pushes our top down; keep height.
        ScreenEdge::Top => Rect::new(
            proposed.x,
            approved.y.max(screen.y),
            proposed.width,
            proposed.height,
        ),
        ScreenEdge::Bottom => Rect::new(
            proposed.x,
            approved.bottom().min(screen.bottom()) - proposed.height,
            proposed.width,
            proposed.height,
        ),
        ScreenEdge::Left => Rect::new(
            approved.x.max(screen.x),
            proposed.y,
            proposed.width,
            proposed.height,
        ),
        ScreenEdge::Right => Rect::new(
            approved.right().min(screen.right()) - proposed.width,
            proposed.y,
            proposed.width,
            proposed.height,
        ),
    }
}

/// The work area that results from reserving `bar` along `edge`:
/// the previous work area (screen minus taskbar) shrunk from that
/// edge. Never grows the work area and never inverts it — if the bar
/// would eat everything, the result clamps to an empty-but-valid rect.
pub fn work_area_after_reservation(work_area: Rect, edge: ScreenEdge, bar: Rect) -> Rect {
    match edge {
        ScreenEdge::Top => {
            let top = bar.bottom().clamp(work_area.y, work_area.bottom());
            Rect::new(work_area.x, top, work_area.width, work_area.bottom() - top)
        }
        ScreenEdge::Bottom => {
            let bottom = bar.y.clamp(work_area.y, work_area.bottom());
            Rect::new(
                work_area.x,
                work_area.y,
                work_area.width,
                bottom - work_area.y,
            )
        }
        ScreenEdge::Left => {
            let left = bar.right().clamp(work_area.x, work_area.right());
            Rect::new(
                left,
                work_area.y,
                work_area.right() - left,
                work_area.height,
            )
        }
        ScreenEdge::Right => {
            let right = bar.x.clamp(work_area.x, work_area.right());
            Rect::new(
                work_area.x,
                work_area.y,
                right - work_area.x,
                work_area.height,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen() -> Rect {
        Rect::new(0.0, 0.0, 1920.0, 1080.0)
    }

    #[test]
    fn top_bar_proposal_spans_screen_width() {
        let rect = proposed_appbar_rect(screen(), ScreenEdge::Top, 32.0);
        assert_eq!(rect, Rect::new(0.0, 0.0, 1920.0, 32.0));
    }

    #[test]
    fn thickness_is_clamped_to_quarter_screen() {
        let rect = proposed_appbar_rect(screen(), ScreenEdge::Top, 5000.0);
        assert_eq!(rect.height, 270.0);
        let rect = proposed_appbar_rect(screen(), ScreenEdge::Top, -10.0);
        assert_eq!(rect.height, 0.0);
    }

    #[test]
    fn offset_screen_keeps_its_origin() {
        // Second monitor to the right, taskbar on the primary only.
        let second = Rect::new(1920.0, 0.0, 2560.0, 1440.0);
        let rect = proposed_appbar_rect(second, ScreenEdge::Top, 32.0);
        assert_eq!(rect.x, 1920.0);
        assert_eq!(rect.right(), 4480.0);
    }

    #[test]
    fn approved_rect_anchors_below_existing_appbar() {
        // Windows says the top 32px are taken; we start at y=32 but
        // keep our own 32px thickness.
        let approved = Rect::new(0.0, 32.0, 1920.0, 32.0);
        let bar = approved_bar_rect(screen(), ScreenEdge::Top, 32.0, approved);
        assert_eq!(bar, Rect::new(0.0, 32.0, 1920.0, 32.0));
    }

    #[test]
    fn reservation_shrinks_work_area_from_top() {
        // Taskbar at the bottom: work area is 1920x1032.
        let work = Rect::new(0.0, 0.0, 1920.0, 1032.0);
        let bar = proposed_appbar_rect(screen(), ScreenEdge::Top, 32.0);
        let after = work_area_after_reservation(work, ScreenEdge::Top, bar);
        assert_eq!(after, Rect::new(0.0, 32.0, 1920.0, 1000.0));
    }

    #[test]
    fn reservation_never_inverts_work_area() {
        let work = Rect::new(0.0, 0.0, 800.0, 600.0);
        let huge_bar = Rect::new(0.0, 0.0, 800.0, 5000.0);
        let after = work_area_after_reservation(work, ScreenEdge::Top, huge_bar);
        assert_eq!(after.height, 0.0);
        assert_eq!(after.y, 600.0);
    }

    #[test]
    fn edge_values_match_win32() {
        assert_eq!(ScreenEdge::Left.appbar_edge_value(), 0);
        assert_eq!(ScreenEdge::Top.appbar_edge_value(), 1);
        assert_eq!(ScreenEdge::Right.appbar_edge_value(), 2);
        assert_eq!(ScreenEdge::Bottom.appbar_edge_value(), 3);
    }
}
