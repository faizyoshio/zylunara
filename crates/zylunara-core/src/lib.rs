//! Zylunara core logic.
//!
//! Everything in this crate is platform-independent: no Win32, no file
//! system, no rendering. That is deliberate — the interesting decisions
//! (settings validation, theme tokens, dock magnification, search ranking,
//! localization) can be unit-tested on any OS, while the Windows layer in
//! `zylunara` stays a thin host that draws what this crate computes.

pub mod allowlist;
pub mod animation;
pub mod app;
pub mod appbar;
pub mod bar;
pub mod calc;
pub mod caption_theme;
pub mod clock;
pub mod clock_app;
pub mod control;
pub mod control_panel;
pub mod dock;
pub mod files;
pub mod files_nav;
pub mod files_ops;
pub mod files_preview;
pub mod files_view;
pub mod geometry;
pub mod hotkey;
pub mod i18n;
pub mod icons;
pub mod launch;
pub mod menu;
pub mod notes;
pub mod notifications;
pub mod proc;
pub mod render;
pub mod search;
pub mod search_session;
pub mod settings;
pub mod settings_entries;
pub mod settings_file;
pub mod settings_ui;
pub mod shell_menus;
pub mod tabs;
pub mod term;
pub mod theme;
pub mod titlebar;
pub mod update;

pub use dock::{DockItem, DockItemKind, DockPosition};
pub use geometry::Rect;
pub use i18n::Locale;
pub use launch::{
    entry_from_candidate, entry_from_pin_id, is_entry_process, running_flags_entries,
    select_default_dock, title_matches_any_entry, DockCandidate, DockEntry, DockLaunch,
    MAX_DOCK_ITEMS,
};
pub use settings::{Appearance, Settings};
pub use theme::ThemeTokens;
