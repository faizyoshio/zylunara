//! Top bar layout: app name and menus on the left, clock and a clear
//! exit button on the right.
//!
//! The renderer measures text (only it knows the real font metrics) and
//! hands the widths in; this module decides where each zone sits and
//! which zone a pointer position hits.

use crate::geometry::Rect;

/// Logical height of the top bar.
pub const BAR_HEIGHT: f32 = 32.0;
/// Horizontal padding at both ends of the bar.
pub const BAR_PADDING: f32 = 12.0;
/// Gap between neighbouring zones.
pub const BAR_GAP: f32 = 16.0;
/// Width of the quick-search zone left of the clock.
pub const SEARCH_ZONE_WIDTH: f32 = 52.0;
/// Width of the control-center zone between search and clock.
pub const CONTROL_ZONE_WIDTH: f32 = 52.0;
/// Width of the exit (✕) button zone at the far right.
pub const EXIT_BUTTON_WIDTH: f32 = 36.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarZoneKind {
    AppName,
    Menu(usize),
    Search,
    Control,
    Clock,
    Exit,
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
    /// widths; `clock_width` is the measured clock text width. Zones that
    /// would collide with the right-hand clock/exit cluster are dropped
    /// from the right (menus first), so a narrow screen degrades instead
    /// of overlapping.
    pub fn layout(
        width: f32,
        app_name_width: f32,
        menu_widths: &[f32],
        clock_width: f32,
    ) -> TopBarLayout {
        let height = BAR_HEIGHT;
        let mut zones = Vec::new();
        if width <= 0.0 {
            return TopBarLayout { height, zones };
        }

        // Right cluster first: exit button pinned to the right edge,
        // clock immediately to its left.
        let exit_rect = Rect::new(
            (width - EXIT_BUTTON_WIDTH).max(0.0),
            0.0,
            EXIT_BUTTON_WIDTH.min(width),
            height,
        );
        let clock_x = (exit_rect.x - BAR_GAP - clock_width).max(0.0);
        let clock_rect = Rect::new(clock_x, 0.0, clock_width, height);
        // Quick-search entry point: always reachable even if every
        // global hotkey chord is taken by another app.
        let control_rect = Rect::new(
            (clock_x - BAR_GAP - CONTROL_ZONE_WIDTH).max(0.0),
            0.0,
            CONTROL_ZONE_WIDTH,
            height,
        );
        let search_rect = Rect::new(
            (control_rect.x - BAR_GAP - SEARCH_ZONE_WIDTH).max(0.0),
            0.0,
            SEARCH_ZONE_WIDTH,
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
        zones.push(BarZone {
            kind: BarZoneKind::Exit,
            rect: exit_rect,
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
        let layout = TopBarLayout::layout(1280.0, 70.0, &[50.0, 60.0, 70.0], 180.0);
        assert_eq!(layout.height, BAR_HEIGHT);
        let app = layout.zone(BarZoneKind::AppName).unwrap();
        assert_eq!(app.rect.x, BAR_PADDING);
        let menu0 = layout.zone(BarZoneKind::Menu(0)).unwrap();
        assert!(menu0.rect.x > app.rect.right());
        let clock = layout.zone(BarZoneKind::Clock).unwrap();
        let exit = layout.zone(BarZoneKind::Exit).unwrap();
        assert_eq!(exit.rect.right(), 1280.0);
        assert!(clock.rect.right() < exit.rect.x);
        assert!(layout.zone(BarZoneKind::Menu(2)).unwrap().rect.right() < clock.rect.x);
    }

    #[test]
    fn hit_testing() {
        let layout = TopBarLayout::layout(1280.0, 70.0, &[50.0], 180.0);
        assert_eq!(layout.hit_test(20.0, 16.0), Some(BarZoneKind::AppName));
        assert_eq!(layout.hit_test(110.0, 16.0), Some(BarZoneKind::Menu(0)));
        assert_eq!(layout.hit_test(1270.0, 16.0), Some(BarZoneKind::Exit));
        assert_eq!(layout.hit_test(1100.0, 16.0), Some(BarZoneKind::Clock));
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
        let layout = TopBarLayout::layout(420.0, 70.0, &[50.0, 60.0, 70.0, 80.0], 180.0);
        // Exit and clock always survive; menus that would collide drop.
        assert!(layout.zone(BarZoneKind::Exit).is_some());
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
        let layout = TopBarLayout::layout(0.0, 70.0, &[50.0], 180.0);
        assert!(layout.zones.is_empty());
        assert_eq!(layout.hit_test(0.0, 0.0), None);
    }
}
