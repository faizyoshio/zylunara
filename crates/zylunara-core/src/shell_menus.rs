//! The shell's own menus: the Zylunara menu, the (mostly disabled)
//! application menus next to it, the Dock tile context menu, and the
//! dropdown panel layout all three share.
//!
//! Menus are built as core `Menu` data with stable action ids; the
//! platform layer draws the panel and reports the chosen id back.
//! Items that do nothing yet are present but *disabled* — visible
//! honesty instead of dead clicks that look broken.

use crate::geometry::Rect;
use crate::i18n::{t, Locale};
use crate::menu::{Menu, MenuItem};
use crate::settings::Appearance;

pub const ACTION_ABOUT: &str = "zylunara.about";
pub const ACTION_SEARCH: &str = "zylunara.search";
pub const ACTION_TOGGLE_THEME: &str = "zylunara.toggle_theme";
pub const ACTION_EXIT: &str = "zylunara.exit";
pub const ACTION_DOCK_OPEN: &str = "dock.open";
pub const ACTION_DOCK_TOGGLE_PIN: &str = "dock.toggle_pin";
pub const ACTION_DOCK_RESET: &str = "dock.reset";
pub const ACTION_TITLEBAR_TOGGLE_APP: &str = "zylunara.titlebar_toggle_app";
pub const ACTION_ALARM_SNOOZE: &str = "zylunara.alarm_snooze";
pub const ACTION_ALARM_DISMISS: &str = "zylunara.alarm_dismiss";
pub const ACTION_ACTIVE_MINIMIZE: &str = "window.active_minimize";
pub const ACTION_ACTIVE_ZOOM: &str = "window.active_zoom";
pub const ACTION_ACTIVE_CLOSE: &str = "window.active_close";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellAction {
    About,
    Search,
    ToggleTheme,
    Exit,
    DockOpen,
    /// Pin/unpin the Dock tile the context menu was opened on.
    DockTogglePin,
    /// Reset Dock contents to the defaults (clears custom pins).
    DockReset,
    /// Opt the current foreground app in/out of Phase 6 title bars.
    ToggleTitlebarApp,
    AlarmSnooze,
    AlarmDismiss,
    ActiveMinimize,
    ActiveZoom,
    ActiveClose,
}

pub fn action_for_id(id: &str) -> Option<ShellAction> {
    match id {
        ACTION_ABOUT => Some(ShellAction::About),
        ACTION_SEARCH => Some(ShellAction::Search),
        ACTION_TOGGLE_THEME => Some(ShellAction::ToggleTheme),
        ACTION_EXIT => Some(ShellAction::Exit),
        ACTION_DOCK_OPEN => Some(ShellAction::DockOpen),
        ACTION_DOCK_TOGGLE_PIN => Some(ShellAction::DockTogglePin),
        ACTION_DOCK_RESET => Some(ShellAction::DockReset),
        ACTION_TITLEBAR_TOGGLE_APP => Some(ShellAction::ToggleTitlebarApp),
        ACTION_ALARM_SNOOZE => Some(ShellAction::AlarmSnooze),
        ACTION_ALARM_DISMISS => Some(ShellAction::AlarmDismiss),
        ACTION_ACTIVE_MINIMIZE => Some(ShellAction::ActiveMinimize),
        ACTION_ACTIVE_ZOOM => Some(ShellAction::ActiveZoom),
        ACTION_ACTIVE_CLOSE => Some(ShellAction::ActiveClose),
        _ => None,
    }
}

/// Labels of the menus in the top bar, left to right. Index 0 is the
/// Zylunara menu (the app-name zone); the rest follow `MENU_KEYS`
/// order in the platform layer.
pub fn bar_menu_titles(locale: Locale) -> Vec<String> {
    [
        "shell.name",
        "menu.file",
        "menu.edit",
        "menu.view",
        "menu.window",
        "menu.help",
    ]
    .iter()
    .map(|key| t(locale, key).into_owned())
    .collect()
}

/// What the Zylunara menu should offer for Phase 6 title bars,
/// computed by the host from the foreground window's facts.
/// `app_label` is `None` when there is no eligible foreground app
/// (own window, system/game/elevated/fullscreen/custom-caption
/// hard exclusions, or nothing focused) — the item then shows
/// disabled with an honest "not available" label.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TitlebarMenuState {
    pub app_label: Option<String>,
    pub enabled_for_app: bool,
}

/// Build the dropdown for bar menu `index` (0 = Zylunara menu).
/// `resolved_appearance` decides whether the theme item offers light
/// or dark. Unknown indexes yield an empty menu rather than panicking.
pub fn bar_menu(locale: Locale, index: usize, resolved_appearance: Appearance) -> Menu {
    bar_menu_with_titlebar(
        locale,
        index,
        resolved_appearance,
        &TitlebarMenuState::default(),
    )
}

/// `bar_menu` plus the Phase 6 per-app title-bar opt-in item in
/// the Zylunara menu.
pub fn bar_menu_with_titlebar(
    locale: Locale,
    index: usize,
    resolved_appearance: Appearance,
    titlebar: &TitlebarMenuState,
) -> Menu {
    let titles = bar_menu_titles(locale);
    let title = titles.get(index).cloned().unwrap_or_default();
    let items = match index {
        0 => {
            let theme_key = if resolved_appearance == Appearance::Dark {
                "menu.theme_to_light"
            } else {
                "menu.theme_to_dark"
            };
            vec![
                MenuItem::action(ACTION_ABOUT, t(locale, "menu.about")),
                MenuItem::action(ACTION_SEARCH, t(locale, "menu.search")),
                MenuItem::separator(),
                MenuItem::action(ACTION_TOGGLE_THEME, t(locale, theme_key)),
                titlebar_menu_item(locale, titlebar),
                MenuItem::separator(),
                MenuItem::action(ACTION_EXIT, t(locale, "menu.exit")),
            ]
        }
        // File / Edit / Window: no document model yet, so every item
        // is visibly disabled instead of pretending to work.
        1 => vec![
            MenuItem::action("file.new", t(locale, "menu.file.new")).disabled(),
            MenuItem::action("file.open", t(locale, "menu.file.open")).disabled(),
        ],
        2 => vec![
            MenuItem::action("edit.cut", t(locale, "menu.edit.cut")).disabled(),
            MenuItem::action("edit.copy", t(locale, "menu.edit.copy")).disabled(),
            MenuItem::action("edit.paste", t(locale, "menu.edit.paste")).disabled(),
        ],
        // View: the theme toggle is real, the rest is not yet.
        3 => {
            let theme_key = if resolved_appearance == Appearance::Dark {
                "menu.theme_to_light"
            } else {
                "menu.theme_to_dark"
            };
            vec![
                MenuItem::action(ACTION_TOGGLE_THEME, t(locale, theme_key)),
                MenuItem::separator(),
                MenuItem::action("view.dock", "Dock").disabled(),
            ]
        }
        4 => vec![
            MenuItem::action("window.minimize", t(locale, "menu.window.minimize")).disabled(),
            MenuItem::action("window.zoom", t(locale, "menu.window.zoom")).disabled(),
        ],
        5 => vec![MenuItem::action(ACTION_ABOUT, t(locale, "menu.about"))],
        _ => Vec::new(),
    };
    Menu::new(title, items)
}

/// Best-effort active-app state for a foreign foreground window.
/// Zylunara cannot know another app's real File/Edit commands
/// without injection, so those menus stay visibly disabled with
/// the window identity shown; only standard window actions
/// (minimize/zoom/restore/close via WM_SYSCOMMAND) are real.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActiveAppState {
    /// Short app label (exe base name without extension).
    pub app_label: String,
    /// Foreground window title, truncated by the host.
    pub window_title: String,
    pub can_minimize: bool,
    pub can_maximize: bool,
    pub is_maximized: bool,
    pub can_close: bool,
}

fn active_header_item(locale: Locale, active: &ActiveAppState) -> MenuItem {
    let label = if active.window_title.is_empty() {
        active.app_label.clone()
    } else if active.app_label.is_empty() {
        active.window_title.clone()
    } else {
        format!("{} — {}", active.app_label, active.window_title)
    };
    let label: String = label.chars().take(64).collect();
    let _ = locale;
    MenuItem::action("active.header", label).disabled()
}

/// Dropdown for bar menu `index` (1..=4) when a foreign app is
/// active and has no registered Zylunara menu of its own.
pub fn active_app_menu(
    locale: Locale,
    index: usize,
    resolved_appearance: Appearance,
    active: &ActiveAppState,
) -> Menu {
    let titles = bar_menu_titles(locale);
    let title = titles.get(index).cloned().unwrap_or_default();
    let header = active_header_item(locale, active);
    let items = match index {
        1 => vec![
            header,
            MenuItem::separator(),
            MenuItem::action("file.new", t(locale, "menu.file.new")).disabled(),
            MenuItem::action("file.open", t(locale, "menu.file.open")).disabled(),
        ],
        2 => vec![
            header,
            MenuItem::separator(),
            MenuItem::action("edit.cut", t(locale, "menu.edit.cut")).disabled(),
            MenuItem::action("edit.copy", t(locale, "menu.edit.copy")).disabled(),
            MenuItem::action("edit.paste", t(locale, "menu.edit.paste")).disabled(),
        ],
        3 => {
            let theme_key = if resolved_appearance == Appearance::Dark {
                "menu.theme_to_light"
            } else {
                "menu.theme_to_dark"
            };
            vec![
                header,
                MenuItem::separator(),
                MenuItem::action(ACTION_TOGGLE_THEME, t(locale, theme_key)),
            ]
        }
        4 => {
            let minimize =
                MenuItem::action(ACTION_ACTIVE_MINIMIZE, t(locale, "menu.window.minimize"));
            let zoom_label = if active.is_maximized {
                t(locale, "menu.window.restore")
            } else {
                t(locale, "menu.window.zoom")
            };
            let zoom = MenuItem::action(ACTION_ACTIVE_ZOOM, zoom_label);
            let close = MenuItem::action(ACTION_ACTIVE_CLOSE, t(locale, "menu.window.close"));
            vec![
                header,
                MenuItem::separator(),
                if active.can_minimize {
                    minimize
                } else {
                    minimize.disabled()
                },
                if active.can_maximize || active.is_maximized {
                    zoom
                } else {
                    zoom.disabled()
                },
                MenuItem::separator(),
                if active.can_close {
                    close
                } else {
                    close.disabled()
                },
            ]
        }
        _ => Vec::new(),
    };
    Menu::new(title, items)
}

fn titlebar_menu_item(locale: Locale, titlebar: &TitlebarMenuState) -> MenuItem {
    match &titlebar.app_label {
        Some(app) => {
            let key = if titlebar.enabled_for_app {
                "menu.titlebar.disable_app"
            } else {
                "menu.titlebar.enable_app"
            };
            MenuItem::action(
                ACTION_TITLEBAR_TOGGLE_APP,
                t(locale, key).replace("{app}", app),
            )
        }
        None => MenuItem::action(
            ACTION_TITLEBAR_TOGGLE_APP,
            t(locale, "menu.titlebar.unavailable"),
        )
        .disabled(),
    }
}

/// Context menu for a Dock tile: open the app, pin/unpin it
/// (`pinned` decides which label shows), or exit Zylunara.
/// The exit item is here so the Dock alone always offers a way out,
/// even if the menu bar is hidden in settings.
pub fn dock_context_menu(locale: Locale, target_label: &str, pinned: bool) -> Menu {
    let pin_key = if pinned { "dock.unpin" } else { "dock.pin" };
    Menu::new(
        target_label,
        vec![
            MenuItem::action(
                ACTION_DOCK_OPEN,
                format!("{} {}", t(locale, "dock.open"), target_label),
            ),
            MenuItem::action(ACTION_DOCK_TOGGLE_PIN, t(locale, pin_key)),
            MenuItem::action(ACTION_DOCK_RESET, t(locale, "dock.reset")),
            MenuItem::separator(),
            MenuItem::action(ACTION_EXIT, t(locale, "menu.exit")),
        ],
    )
}

/// Lines for the About panel, already localized.
pub fn about_lines(locale: Locale) -> Vec<String> {
    vec![
        t(locale, "shell.name").into_owned(),
        t(locale, "about.line1").into_owned(),
        t(locale, "about.line2").into_owned(),
        t(locale, "about.line3").into_owned(),
    ]
}

// ---------------------------------------------------------------------------
// Dropdown panel layout, shared by bar menus and the Dock context menu.
// ---------------------------------------------------------------------------

pub const PANEL_ITEM_HEIGHT: f32 = 28.0;
pub const PANEL_SEPARATOR_HEIGHT: f32 = 9.0;
pub const PANEL_PADDING: f32 = 6.0;
pub const PANEL_MIN_WIDTH: f32 = 200.0;

#[derive(Debug, Clone, PartialEq)]
pub struct PanelLayout {
    /// Panel rectangle in screen coordinates (logical pixels).
    pub rect: Rect,
    /// Item rectangles relative to the panel's top-left corner.
    pub item_rects: Vec<Rect>,
}

impl PanelLayout {
    /// Lay out a panel of `width` for `menu`, anchored at a screen
    /// point: opening downward from the bar (`open_up = false`, anchor
    /// = menu label's bottom-left) or upward from the Dock
    /// (`open_up = true`, anchor = tile's top-center). The panel is
    /// clamped inside `screen` on both axes.
    pub fn layout(
        menu: &Menu,
        width: f32,
        anchor_x: f32,
        anchor_y: f32,
        open_up: bool,
        screen: Rect,
    ) -> PanelLayout {
        let width = width.max(PANEL_MIN_WIDTH).min(screen.width.max(1.0));
        let mut item_rects = Vec::with_capacity(menu.items.len());
        let mut y = PANEL_PADDING;
        for item in &menu.items {
            let height = if item.is_separator() {
                PANEL_SEPARATOR_HEIGHT
            } else {
                PANEL_ITEM_HEIGHT
            };
            item_rects.push(Rect::new(
                PANEL_PADDING,
                y,
                width - PANEL_PADDING * 2.0,
                height,
            ));
            y += height;
        }
        let height = y + PANEL_PADDING;
        let x = if open_up {
            anchor_x - width / 2.0
        } else {
            anchor_x
        };
        let y = if open_up { anchor_y - height } else { anchor_y };
        let rect = Rect::new(
            x.clamp(screen.x, (screen.right() - width).max(screen.x)),
            y.clamp(screen.y, (screen.bottom() - height).max(screen.y)),
            width,
            height,
        );
        PanelLayout { rect, item_rects }
    }

    /// Which item is under a panel-relative pointer position.
    /// Separators never hit.
    pub fn hit_test(&self, menu: &Menu, px: f32, py: f32) -> Option<usize> {
        self.item_rects
            .iter()
            .enumerate()
            .find(|(i, rect)| {
                menu.items.get(*i).is_some_and(|item| !item.is_separator()) && rect.contains(px, py)
            })
            .map(|(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zylunara_menu_has_real_actions() {
        let menu = bar_menu(Locale::Id, 0, Appearance::Dark);
        assert_eq!(menu.title, "Zylunara");
        let ids: Vec<&str> = menu
            .enabled_actions()
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                ACTION_ABOUT,
                ACTION_SEARCH,
                ACTION_TOGGLE_THEME,
                ACTION_EXIT
            ]
        );
        // Dark now, so the toggle offers light — in Indonesian.
        assert_eq!(menu.find(ACTION_TOGGLE_THEME).unwrap().label, "Tema Terang");
        assert_eq!(
            menu.find(ACTION_EXIT).unwrap().label,
            "Keluar dari Zylunara"
        );
    }

    #[test]
    fn titlebar_item_disabled_without_eligible_app() {
        let menu = bar_menu(Locale::Id, 0, Appearance::Dark);
        let item = menu.find(ACTION_TITLEBAR_TOGGLE_APP).unwrap();
        assert!(!item.enabled);
        assert!(item.label.contains("tidak tersedia"));
        // Enabled-action list is unchanged when no app is eligible.
        assert_eq!(menu.enabled_actions().len(), 4);
    }

    #[test]
    fn titlebar_item_offers_enable_then_disable_per_app() {
        let state = TitlebarMenuState {
            app_label: Some("notepad.exe".to_string()),
            enabled_for_app: false,
        };
        let menu = bar_menu_with_titlebar(Locale::Id, 0, Appearance::Dark, &state);
        let item = menu.find(ACTION_TITLEBAR_TOGGLE_APP).unwrap();
        assert!(item.enabled);
        assert_eq!(item.label, "Aktifkan Title Bar untuk notepad.exe");
        let state = TitlebarMenuState {
            enabled_for_app: true,
            ..state
        };
        let menu = bar_menu_with_titlebar(Locale::En, 0, Appearance::Dark, &state);
        assert_eq!(
            menu.find(ACTION_TITLEBAR_TOGGLE_APP).unwrap().label,
            "Disable Title Bar for notepad.exe"
        );
        assert_eq!(
            action_for_id(ACTION_TITLEBAR_TOGGLE_APP),
            Some(ShellAction::ToggleTitlebarApp)
        );
    }

    #[test]
    fn theme_toggle_label_follows_appearance_and_locale() {
        let menu = bar_menu(Locale::En, 0, Appearance::Light);
        assert_eq!(menu.find(ACTION_TOGGLE_THEME).unwrap().label, "Dark Theme");
        assert_eq!(menu.find(ACTION_ABOUT).unwrap().label, "About Zylunara");
    }

    #[test]
    fn placeholder_menus_are_disabled_not_dead() {
        for index in [1, 2, 4] {
            let menu = bar_menu(Locale::Id, index, Appearance::Dark);
            assert!(!menu.items.is_empty(), "menu {index} empty");
            assert!(
                menu.enabled_actions().is_empty(),
                "menu {index} should have no enabled actions yet"
            );
        }
        // View keeps the real theme toggle; Help keeps About.
        assert_eq!(
            bar_menu(Locale::Id, 3, Appearance::Dark)
                .enabled_actions()
                .len(),
            1
        );
        assert_eq!(
            bar_menu(Locale::Id, 5, Appearance::Dark)
                .enabled_actions()
                .len(),
            1
        );
        // Unknown index: empty, no panic.
        assert!(bar_menu(Locale::Id, 99, Appearance::Dark).items.is_empty());
    }

    #[test]
    fn dock_context_menu_opens_pins_and_exits() {
        // Pinned tile: offers unpin.
        let menu = dock_context_menu(Locale::Id, "Kalkulator", true);
        let ids: Vec<&str> = menu
            .enabled_actions()
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                ACTION_DOCK_OPEN,
                ACTION_DOCK_TOGGLE_PIN,
                ACTION_DOCK_RESET,
                ACTION_EXIT
            ]
        );
        assert_eq!(menu.items[0].label, "Buka Kalkulator");
        assert_eq!(menu.items[1].label, "Lepas dari Dock");
        assert_eq!(menu.items[2].label, "Atur ulang isi Dock");
        assert!(menu.items[3].is_separator());
        // Unpinned tile: offers pin, in English too.
        let menu_en = dock_context_menu(Locale::En, "Calculator", false);
        assert_eq!(menu_en.items[0].label, "Open Calculator");
        assert_eq!(menu_en.items[1].label, "Pin to Dock");
        let menu_id = dock_context_menu(Locale::Id, "Discord", false);
        assert_eq!(menu_id.items[1].label, "Sematkan ke Dock");
        let menu_en = dock_context_menu(Locale::En, "Discord", true);
        assert_eq!(menu_en.items[1].label, "Unpin from Dock");
        assert_eq!(
            action_for_id(ACTION_DOCK_TOGGLE_PIN),
            Some(ShellAction::DockTogglePin)
        );
        assert_eq!(
            action_for_id(ACTION_DOCK_RESET),
            Some(ShellAction::DockReset)
        );
        let menu_en = dock_context_menu(Locale::En, "Discord", false);
        assert_eq!(menu_en.items[2].label, "Reset Dock contents");
    }

    #[test]
    fn action_ids_round_trip() {
        assert_eq!(action_for_id(ACTION_ABOUT), Some(ShellAction::About));
        assert_eq!(action_for_id(ACTION_EXIT), Some(ShellAction::Exit));
        assert_eq!(action_for_id("file.new"), None);
        assert_eq!(action_for_id(""), None);
    }

    #[test]
    fn panel_opens_below_bar_and_clamps_to_screen() {
        let menu = bar_menu(Locale::Id, 0, Appearance::Dark);
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let layout = PanelLayout::layout(&menu, 240.0, 12.0, 32.0, false, screen);
        assert_eq!(layout.rect.x, 12.0);
        assert_eq!(layout.rect.y, 32.0);
        assert_eq!(layout.item_rects.len(), menu.items.len());
        // Anchored near the right edge: clamped back inside.
        let layout = PanelLayout::layout(&menu, 240.0, 1900.0, 32.0, false, screen);
        assert_eq!(layout.rect.right(), 1920.0);
    }

    #[test]
    fn panel_opens_up_from_dock() {
        let menu = dock_context_menu(Locale::Id, "Berkas", true);
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let layout = PanelLayout::layout(&menu, 220.0, 960.0, 950.0, true, screen);
        assert_eq!(layout.rect.bottom(), 950.0);
        assert!((layout.rect.center_x() - 960.0).abs() < 0.01);
    }

    #[test]
    fn panel_hit_test_skips_separators() {
        let menu = bar_menu(Locale::Id, 0, Appearance::Dark);
        let screen = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let layout = PanelLayout::layout(&menu, 240.0, 12.0, 32.0, false, screen);
        let first = layout.item_rects[0];
        assert_eq!(
            layout.hit_test(&menu, first.center_x(), first.y + 2.0),
            Some(0)
        );
        let separator = layout.item_rects[2];
        assert_eq!(
            layout.hit_test(&menu, separator.center_x(), separator.y + 2.0),
            None
        );
        assert_eq!(layout.hit_test(&menu, -5.0, -5.0), None);
    }

    #[test]
    fn active_app_window_menu_has_real_actions() {
        let active = ActiveAppState {
            app_label: "notepad".into(),
            window_title: "notes.txt".into(),
            can_minimize: true,
            can_maximize: true,
            is_maximized: false,
            can_close: true,
        };
        let menu = active_app_menu(Locale::Id, 4, Appearance::Dark, &active);
        let ids: Vec<&str> = menu
            .enabled_actions()
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(
            ids,
            [
                ACTION_ACTIVE_MINIMIZE,
                ACTION_ACTIVE_ZOOM,
                ACTION_ACTIVE_CLOSE
            ]
        );
        assert!(menu.items[0].label.contains("notepad"));
        assert!(!menu.items[0].enabled);
        // File menu stays honest: header only, no fake commands.
        let file = active_app_menu(Locale::Id, 1, Appearance::Dark, &active);
        assert!(file.enabled_actions().is_empty());
        // Maximized window offers restore; no maximize box disables zoom.
        let maximized = ActiveAppState {
            is_maximized: true,
            can_maximize: false,
            ..active.clone()
        };
        let menu = active_app_menu(Locale::En, 4, Appearance::Dark, &maximized);
        assert_eq!(menu.find(ACTION_ACTIVE_ZOOM).unwrap().label, "Restore");
        assert!(menu.find(ACTION_ACTIVE_ZOOM).unwrap().enabled);
        assert_eq!(
            action_for_id(ACTION_ACTIVE_CLOSE),
            Some(ShellAction::ActiveClose)
        );
    }
}
