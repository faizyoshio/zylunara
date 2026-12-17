//! Top bar layout: app name and menus on the left, search, control
//! center, and the clock (flush right) on the right. There is no
//! exit button in the bar (0.19.0); quitting lives in the Zylunara
//! menu and the Dock context menu.
//!
//! The renderer measures text (only it knows the real font metrics) and
//! hands the widths in; this module decides where each zone sits and
//! which zone a pointer position hits.

use crate::geometry::Rect;

/// Logical height of the top bar.
pub const BAR_HEIGHT: f32 = 30.0;
/// Horizontal padding at both ends of the bar.
pub const BAR_PADDING: f32 = 12.0;
/// Gap between neighbouring zones.
pub const BAR_GAP: f32 = 14.0;
/// Minimum width of a text-sized zone (search / control center):
/// measured text plus padding, clamped to this..=max (0.20.0 —
/// zones hug their label instead of a fixed 52px).
pub const TEXT_ZONE_MIN_WIDTH: f32 = 40.0;
/// Maximum width of a text-sized zone (search / control center).
pub const TEXT_ZONE_MAX_WIDTH: f32 = 72.0;

/// Width of a text-sized zone for a measured label: text + 16px
/// padding, clamped to `TEXT_ZONE_MIN_WIDTH..=TEXT_ZONE_MAX_WIDTH`.
/// Non-finite/negative text width counts as 0.
fn text_zone_width(text_width: f32) -> f32 {
    let text_width = if text_width.is_finite() {
        text_width.max(0.0)
    } else {
        0.0
    };
    (text_width + 16.0).clamp(TEXT_ZONE_MIN_WIDTH, TEXT_ZONE_MAX_WIDTH)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarZoneKind {
    AppName,
    Menu(usize),
    Search,
    Control,
    Clock,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarZone {
    pub kind: BarZoneKind,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopBarLayout {
    pub height: f32,
    pub zones: Vec<BarZone>,
}

impl TopBarLayout {
    /// Lay out the bar for a window `width` logical pixels wide.
    ///
    /// `app_name_width` and each entry of `menu_widths` are measured text
    /// widths; `search_text_width` / `control_text_width` are the
    /// measured search / control-center label widths (their zones
    /// are text + 16, clamped 40..=72); `clock_width` is the
    /// measured clock text width. Zones that
    /// would collide with the right-hand search/control/clock cluster
    /// are dropped
    /// from the right (menus first), so a narrow screen degrades instead
    /// of overlapping.
    pub fn layout(
        width: f32,
        app_name_width: f32,
        menu_widths: &[f32],
        search_text_width: f32,
        control_text_width: f32,
        clock_width: f32,
    ) -> TopBarLayout {
        let height = BAR_HEIGHT;
        let mut zones = Vec::new();
        if width <= 0.0 {
            return TopBarLayout { height, zones };
        }

        // Right cluster first: clock flush against the right edge
        // (clock right = width - BAR_PADDING), control and search
        // to its left.
        let clock_x = (width - BAR_PADDING - clock_width).max(0.0);
        let clock_rect = Rect::new(clock_x, 0.0, clock_width, height);
        // Quick-search entry point: always reachable even if every
        // global hotkey chord is taken by another app.
        let control_width = text_zone_width(control_text_width);
        let control_rect = Rect::new(
            (clock_x - BAR_GAP - control_width).max(0.0),
            0.0,
            control_width,
            height,
        );
        let search_width = text_zone_width(search_text_width);
        let search_rect = Rect::new(
            (control_rect.x - BAR_GAP - search_width).max(0.0),
            0.0,
            search_width,
            height,
        );
        let left_limit = search_rect.x - BAR_GAP;

        let mut x = BAR_PADDING;
        let app_rect = Rect::new(x, 0.0, app_name_width, height);
        if app_rect.right() <= left_limit {
            zones.push(BarZone {
                kind: BarZoneKind::AppName,
                rect: app_rect,
            });
            x = app_rect.right() + BAR_GAP;
            for (i, menu_width) in menu_widths.iter().enumerate() {
                let rect = Rect::new(x, 0.0, *menu_width, height);
                if rect.right() > left_limit {
                    break;
                }
                zones.push(BarZone {
                    kind: BarZoneKind::Menu(i),
                    rect,
                });
                x = rect.right() + BAR_GAP;
            }
        }

        zones.push(BarZone {
            kind: BarZoneKind::Search,
            rect: search_rect,
        });
        zones.push(BarZone {
            kind: BarZoneKind::Control,
            rect: control_rect,
        });
        zones.push(BarZone {
            kind: BarZoneKind::Clock,
            rect: clock_rect,
        });

        TopBarLayout { height, zones }
    }

    pub fn zone(&self, kind: BarZoneKind) -> Option<&BarZone> {
        self.zones.iter().find(|z| z.kind == kind)
    }

    /// Which zone is under the pointer, if any. Coordinates are relative
    /// to the bar window's top-left corner.
    pub fn hit_test(&self, px: f32, py: f32) -> Option<BarZoneKind> {
        self.zones
            .iter()
            .find(|z| z.rect.contains(px, py))
            .map(|z| z.kind)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones_left_and_right() {
        let layout = TopBarLayout::layout(1280.0, 70.0, &[50.0, 60.0, 70.0], 30.0, 24.0, 180.0);
        assert_eq!(layout.height, BAR_HEIGHT);
        let app = layout.zone(BarZoneKind::AppName).unwrap();
        assert_eq!(app.rect.x, BAR_PADDING);
        let menu0 = layout.zone(BarZoneKind::Menu(0)).unwrap();
        assert!(menu0.rect.x > app.rect.right());
        let clock = layout.zone(BarZoneKind::Clock).unwrap();
        // Clock flush right; no exit zone exists any more.
        assert_eq!(clock.rect.right(), 1280.0 - BAR_PADDING);
        assert_eq!(clock.rect.right(), 1280.0 - 12.0);
        assert!(layout.zone(BarZoneKind::Menu(2)).unwrap().rect.right() < clock.rect.x);
        // Text-sized zones (0.20.0): text + 16 clamped 40..=72,
        // BAR_GAP between neighbours.
        assert_eq!(BAR_GAP, 14.0);
        let search = layout.zone(BarZoneKind::Search).unwrap();
        let control = layout.zone(BarZoneKind::Control).unwrap();
        assert_eq!(search.rect.width, 46.0); // 30 + 16
        assert_eq!(control.rect.width, 40.0); // 24 + 16 = 40 (min)
        assert_eq!(control.rect.right(), clock.rect.x - BAR_GAP);
        assert_eq!(search.rect.right(), control.rect.x - BAR_GAP);
        // Clamps: tiny text -> 40, huge text -> 72, NaN -> 40.
        let layout = TopBarLayout::layout(1280.0, 70.0, &[], 4.0, 200.0, 180.0);
        assert_eq!(layout.zone(BarZoneKind::Search).unwrap().rect.width, 40.0);
        assert_eq!(layout.zone(BarZoneKind::Control).unwrap().rect.width, 72.0);
        let layout = TopBarLayout::layout(1280.0, 70.0, &[], f32::NAN, -5.0, 180.0);
        assert_eq!(layout.zone(BarZoneKind::Search).unwrap().rect.width, 40.0);
        assert_eq!(layout.zone(BarZoneKind::Control).unwrap().rect.width, 40.0);
    }

    #[test]
    fn hit_testing() {
        let layout = TopBarLayout::layout(1280.0, 70.0, &[50.0], 30.0, 24.0, 180.0);
        assert_eq!(layout.hit_test(20.0, 16.0), Some(BarZoneKind::AppName));
        assert_eq!(layout.hit_test(110.0, 16.0), Some(BarZoneKind::Menu(0)));
        // Past the clock's right edge (width - BAR_PADDING) is dead.
        assert_eq!(layout.hit_test(1270.0, 15.0), None);
        assert_eq!(layout.hit_test(1100.0, 15.0), Some(BarZoneKind::Clock));
        assert_eq!(layout.hit_test(600.0, 16.0), None);
        let control = layout.zone(BarZoneKind::Control).unwrap();
        let clock = layout.zone(BarZoneKind::Clock).unwrap();
        assert!(control.rect.right() < clock.rect.x);
        assert_eq!(
            layout.hit_test(control.rect.x + 4.0, 16.0),
            Some(BarZoneKind::Control)
        );
        assert_eq!(layout.hit_test(20.0, 40.0), None);
    }

    #[test]
    fn narrow_screen_drops_menus_instead_of_overlapping() {
        let layout =
            TopBarLayout::layout(420.0, 70.0, &[50.0, 60.0, 70.0, 80.0], 30.0, 24.0, 180.0);
        // Clock always survives; menus that would collide drop.
        assert!(layout.zone(BarZoneKind::Clock).is_some());
        let clock_x = layout.zone(BarZoneKind::Clock).unwrap().rect.x;
        for zone in &layout.zones {
            if matches!(zone.kind, BarZoneKind::AppName | BarZoneKind::Menu(_)) {
                assert!(zone.rect.right() <= clock_x, "{zone:?} overlaps clock");
            }
        }
    }

    #[test]
    fn zero_width_is_empty_but_safe() {
        let layout = TopBarLayout::layout(0.0, 70.0, &[50.0], 30.0, 24.0, 180.0);
        assert!(layout.zones.is_empty());
        assert_eq!(layout.hit_test(0.0, 0.0), None);
    }
}
