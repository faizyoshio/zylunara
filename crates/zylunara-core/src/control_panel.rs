//! Control panel layout + hit-testing (Phase 5).
//!
//! One panel, two tabs (Kontrol / Notifikasi), anchored under the
//! right end of the bar. Geometry is decided here in logical pixels;
//! the Windows layer only draws rects and forwards pointer positions,
//! exactly like `bar.rs` and `shell_menus.rs`. Panel height is the
//! same on both tabs so switching tabs never makes the surface jump.

use crate::control::{slider_percent, ControlId};
use crate::geometry::Rect;

pub const PANEL_WIDTH: f32 = 368.0;
pub const PANEL_PADDING: f32 = 14.0;
const HEADER_HEIGHT: f32 = 40.0;
const TAB_HEIGHT: f32 = 34.0;
const TILE_HEIGHT: f32 = 62.0;
const TILE_GAP: f32 = 10.0;
const SLIDER_ROW_HEIGHT: f32 = 54.0;
const LINK_ROW_HEIGHT: f32 = 36.0;
const FOOTER_HEIGHT: f32 = 28.0;
const BANNER_HEIGHT: f32 = 46.0;
const NOTIFICATION_ROW_HEIGHT: f32 = 56.0;
/// Rows drawn at once; the rest are counted in the footer text.
pub const MAX_VISIBLE_NOTIFICATIONS: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ControlTab {
    #[default]
    Controls,
    Notifications,
}

/// What a pointer position hits. Slider hits carry the percent so
/// click-to-jump and drag share one code path in the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlHit {
    Tab(ControlTab),
    Tile(ControlId),
    VolumeSlider(u8),
    VolumeMute,
    BrightnessSlider(u8),
    LinkBluetoothSettings,
    LinkFocusSettings,
    NotificationRow(usize),
    ClearNotifications,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ControlPanelLayout {
    /// Panel rectangle in screen logical pixels.
    pub rect: Rect,
    pub header: Rect,
    pub tab_controls: Rect,
    pub tab_notifications: Rect,
    pub tiles: [(ControlId, Rect); 4],
    pub volume_row: Rect,
    pub volume_track: Rect,
    pub volume_mute: Rect,
    pub brightness_row: Rect,
    pub brightness_track: Rect,
    pub link_bluetooth: Rect,
    pub link_focus: Rect,
    pub footer: Rect,
    pub banner: Rect,
    pub notification_rows: Vec<Rect>,
    pub clear_button: Rect,
}

fn panel_height() -> f32 {
    PANEL_PADDING
        + HEADER_HEIGHT
        + 8.0
        + TAB_HEIGHT
        + 12.0
        + TILE_HEIGHT * 2.0
        + TILE_GAP
        + 12.0
        + SLIDER_ROW_HEIGHT
        + 8.0
        + SLIDER_ROW_HEIGHT
        + 10.0
        + LINK_ROW_HEIGHT
        + 8.0
        + FOOTER_HEIGHT
        + PANEL_PADDING
}

impl ControlPanelLayout {
    /// Anchor the panel under the bar's right end. `screen_width` and
    /// `bar_bottom` are logical pixels; narrow screens clamp the
    /// panel inside instead of letting it hang off-edge.
    pub fn layout(
        screen_width: f32,
        bar_bottom: f32,
        notification_count: usize,
    ) -> ControlPanelLayout {
        let width = PANEL_WIDTH.min((screen_width - 16.0).max(240.0));
        let height = panel_height();
        let x = (screen_width - width - 12.0).max(8.0);
        let y = bar_bottom + 6.0;
        let rect = Rect::new(x, y, width, height);
        let inner_x = x + PANEL_PADDING;
        let inner_w = width - PANEL_PADDING * 2.0;

        let header = Rect::new(inner_x, y + PANEL_PADDING, inner_w, HEADER_HEIGHT);
        let tabs_y = header.bottom() + 8.0;
        let tab_w = (inner_w - 8.0) / 2.0;
        let tab_controls = Rect::new(inner_x, tabs_y, tab_w, TAB_HEIGHT);
        let tab_notifications = Rect::new(inner_x + tab_w + 8.0, tabs_y, tab_w, TAB_HEIGHT);

        let tiles_y = tabs_y + TAB_HEIGHT + 12.0;
        let tile_w = (inner_w - TILE_GAP) / 2.0;
        let tile = |col: f32, row: f32| {
            Rect::new(
                inner_x + col * (tile_w + TILE_GAP),
                tiles_y + row * (TILE_HEIGHT + TILE_GAP),
                tile_w,
                TILE_HEIGHT,
            )
        };
        let tiles = [
            (ControlId::Wifi, tile(0.0, 0.0)),
            (ControlId::Bluetooth, tile(1.0, 0.0)),
            (ControlId::DarkMode, tile(0.0, 1.0)),
            (ControlId::Quiet, tile(1.0, 1.0)),
        ];

        let volume_y = tiles_y + TILE_HEIGHT * 2.0 + TILE_GAP + 12.0;
        let volume_row = Rect::new(inner_x, volume_y, inner_w, SLIDER_ROW_HEIGHT);
        // Mute button left, percent label right, track between.
        let volume_mute = Rect::new(inner_x, volume_y + 22.0, 36.0, 28.0);
        let volume_track = Rect::new(
            inner_x + 44.0,
            volume_y + 32.0,
            (inner_w - 44.0 - 52.0).max(40.0),
            8.0,
        );
        let brightness_y = volume_y + SLIDER_ROW_HEIGHT + 8.0;
        let brightness_row = Rect::new(inner_x, brightness_y, inner_w, SLIDER_ROW_HEIGHT);
        let brightness_track = Rect::new(
            inner_x + 44.0,
            brightness_y + 32.0,
            (inner_w - 44.0 - 52.0).max(40.0),
            8.0,
        );

        let links_y = brightness_y + SLIDER_ROW_HEIGHT + 10.0;
        let link_w = (inner_w - 8.0) / 2.0;
        let link_bluetooth = Rect::new(inner_x, links_y, link_w, LINK_ROW_HEIGHT);
        let link_focus = Rect::new(inner_x + link_w + 8.0, links_y, link_w, LINK_ROW_HEIGHT);
        let footer = Rect::new(
            inner_x,
            links_y + LINK_ROW_HEIGHT + 8.0,
            inner_w,
            FOOTER_HEIGHT,
        );

        // Notifications tab reuses the same outer rect: banner under
        // the tabs, then rows, clear button pinned above the footer.
        let banner = Rect::new(inner_x, tiles_y, inner_w, BANNER_HEIGHT);
        let rows_y = banner.bottom() + 10.0;
        let visible = notification_count.min(MAX_VISIBLE_NOTIFICATIONS);
        let notification_rows = (0..visible)
            .map(|i| {
                Rect::new(
                    inner_x,
                    rows_y + i as f32 * (NOTIFICATION_ROW_HEIGHT + 6.0),
                    inner_w,
                    NOTIFICATION_ROW_HEIGHT,
                )
            })
            .collect();
        let clear_button = Rect::new(
            inner_x,
            footer.y - LINK_ROW_HEIGHT - 8.0,
            inner_w,
            LINK_ROW_HEIGHT,
        );

        ControlPanelLayout {
            rect,
            header,
            tab_controls,
            tab_notifications,
            tiles,
            volume_row,
            volume_track,
            volume_mute,
            brightness_row,
            brightness_track,
            link_bluetooth,
            link_focus,
            footer,
            banner,
            notification_rows,
            clear_button,
        }
    }

    /// Hit-test a screen-space pointer position on the active tab.
    /// Slider tracks get a taller invisible grab area than the drawn
    /// 8px track so dragging does not require pixel precision.
    pub fn hit_test(&self, tab: ControlTab, px: f32, py: f32) -> ControlHit {
        if self.tab_controls.contains(px, py) {
            return ControlHit::Tab(ControlTab::Controls);
        }
        if self.tab_notifications.contains(px, py) {
            return ControlHit::Tab(ControlTab::Notifications);
        }
        match tab {
            ControlTab::Controls => {
                for (id, tile) in &self.tiles {
                    if tile.contains(px, py) {
                        return ControlHit::Tile(*id);
                    }
                }
                if self.volume_mute.contains(px, py) {
                    return ControlHit::VolumeMute;
                }
                if grab(self.volume_track).contains(px, py) {
                    return ControlHit::VolumeSlider(slider_percent(
                        self.volume_track.x,
                        self.volume_track.width,
                        px,
                    ));
                }
                if grab(self.brightness_track).contains(px, py) {
                    return ControlHit::BrightnessSlider(slider_percent(
                        self.brightness_track.x,
                        self.brightness_track.width,
                        px,
                    ));
                }
                if self.link_bluetooth.contains(px, py) {
                    return ControlHit::LinkBluetoothSettings;
                }
                if self.link_focus.contains(px, py) {
                    return ControlHit::LinkFocusSettings;
                }
                ControlHit::None
            }
            ControlTab::Notifications => {
                for (index, row) in self.notification_rows.iter().enumerate() {
                    if row.contains(px, py) {
                        return ControlHit::NotificationRow(index);
                    }
                }
                if self.clear_button.contains(px, py) {
                    return ControlHit::ClearNotifications;
                }
                ControlHit::None
            }
        }
    }
}

/// Invisible grab area around a slider track.
fn grab(track: Rect) -> Rect {
    Rect::new(track.x - 6.0, track.y - 12.0, track.width + 12.0, 32.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_anchors_under_bar_right() {
        let layout = ControlPanelLayout::layout(1920.0, 32.0, 0);
        assert_eq!(layout.rect.right(), 1920.0 - 12.0);
        assert_eq!(layout.rect.y, 38.0);
        assert_eq!(layout.rect.width, PANEL_WIDTH);
    }

    #[test]
    fn narrow_screen_clamps_inside() {
        let layout = ControlPanelLayout::layout(400.0, 32.0, 0);
        assert!(layout.rect.x >= 8.0);
        assert!(layout.rect.right() <= 400.0);
    }

    #[test]
    fn tiles_and_tabs_hit() {
        let layout = ControlPanelLayout::layout(1280.0, 32.0, 0);
        let wifi = layout.tiles[0].1;
        assert_eq!(
            layout.hit_test(
                ControlTab::Controls,
                wifi.center_x(),
                wifi.y + wifi.height / 2.0
            ),
            ControlHit::Tile(ControlId::Wifi)
        );
        let tab = layout.tab_notifications;
        assert_eq!(
            layout.hit_test(ControlTab::Controls, tab.center_x(), tab.y + 10.0),
            ControlHit::Tab(ControlTab::Notifications)
        );
    }

    #[test]
    fn slider_hits_carry_percent_and_grab_area() {
        let layout = ControlPanelLayout::layout(1280.0, 32.0, 0);
        let track = layout.volume_track;
        // Middle of the track = 50%, even a few px above the track.
        assert_eq!(
            layout.hit_test(ControlTab::Controls, track.center_x(), track.y - 6.0),
            ControlHit::VolumeSlider(50)
        );
        assert_eq!(
            layout.hit_test(ControlTab::Controls, track.x, track.y + 4.0),
            ControlHit::VolumeSlider(0)
        );
        let mute = layout.volume_mute;
        assert_eq!(
            layout.hit_test(
                ControlTab::Controls,
                mute.center_x(),
                mute.y + mute.height / 2.0
            ),
            ControlHit::VolumeMute
        );
    }

    #[test]
    fn notification_rows_capped_and_hit() {
        let layout = ControlPanelLayout::layout(1280.0, 32.0, 40);
        assert_eq!(layout.notification_rows.len(), MAX_VISIBLE_NOTIFICATIONS);
        let row = layout.notification_rows[2];
        assert_eq!(
            layout.hit_test(ControlTab::Notifications, row.center_x(), row.y + 10.0),
            ControlHit::NotificationRow(2)
        );
        // Controls-tab targets do not leak into the notifications tab.
        let wifi = layout.tiles[0].1;
        assert_ne!(
            layout.hit_test(
                ControlTab::Notifications,
                wifi.center_x(),
                wifi.y + wifi.height / 2.0
            ),
            ControlHit::Tile(ControlId::Wifi)
        );
    }

    #[test]
    fn height_is_tab_stable() {
        let empty = ControlPanelLayout::layout(1280.0, 32.0, 0);
        let full = ControlPanelLayout::layout(1280.0, 32.0, 40);
        assert_eq!(empty.rect.height, full.rect.height);
        // Footer stays inside the panel.
        assert!(empty.footer.bottom() <= empty.rect.bottom());
        assert!(full.clear_button.bottom() <= full.footer.y);
    }
}
