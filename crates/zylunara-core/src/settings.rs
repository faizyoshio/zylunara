//! User settings model, defaults, and validation.
//!
//! Settings are plain data. Persistence (where the file lives, which format)
//! belongs to the platform layer; this module only decides what values are
//! legal and how to repair values that are not.

use crate::allowlist::{AllowlistEntry, MAX_ALLOWLIST_ENTRIES};
use crate::dock::DockPosition;
use crate::hotkey::Hotkey;
use crate::i18n::Locale;
use crate::render::{BlurPreference, RendererPreference};
use crate::update::Channel;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Appearance {
    Light,
    Dark,
    /// Follow the operating system's light/dark choice.
    /// Default since 0.20.0: the shell matches Windows out of
    /// the box instead of forcing dark over a light desktop.
    #[default]
    System,
}

impl Appearance {
    /// Resolve `System` against the OS preference reported by the platform
    /// layer. `Light`/`Dark` ignore the OS value.
    pub fn resolved(self, os_prefers_dark: bool) -> Appearance {
        match self {
            Appearance::System if os_prefers_dark => Appearance::Dark,
            Appearance::System => Appearance::Light,
            other => other,
        }
    }
}

pub const MIN_DOCK_ICON_SIZE: u32 = 24;
pub const MAX_DOCK_ICON_SIZE: u32 = 96;
pub const MIN_GLASS_OPACITY: f32 = 0.15;
pub const MAX_GLASS_OPACITY: f32 = 1.0;
/// Phase 9 backdrop blur strength, `0.0` (no visible blur) to
/// `1.0` (strongest acrylic the render crate offers).
pub const MIN_BLUR_INTENSITY: f32 = 0.0;
pub const MAX_BLUR_INTENSITY: f32 = 1.0;
pub const DEFAULT_BLUR_INTENSITY: f32 = 0.7;
/// Cap on user-pinned Dock entries (`Settings::dock_pins`).
pub const MAX_DOCK_PINS: usize = 16;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Settings-file schema version (0.20.0). `2` is current;
    /// files written before 0.20.0 have no key (treated as
    /// version 1) and are migrated once on load — see
    /// `crate::settings_file::parse_settings_toml`.
    pub settings_version: u32,
    pub locale: Locale,
    pub appearance: Appearance,
    /// Opacity of glass surfaces, `MIN_GLASS_OPACITY..=MAX_GLASS_OPACITY`.
    pub glass_opacity: f32,
    /// When true, glass surfaces render (nearly) opaque and blur is skipped.
    pub reduce_transparency: bool,
    /// Phase 9: which renderer to prefer. `Auto` falls back to CPU
    /// per `crate::render::decide_renderer`; a failed GPU probe
    /// always falls back, even for an explicit `Gpu`.
    pub renderer: RendererPreference,
    /// Phase 9: acrylic backdrop preference for Bar/Panel surfaces
    /// (never the Dock). Persisted as `backdrop` in settings.toml;
    /// see `crate::render::decide_blur` for the gates.
    pub blur: BlurPreference,
    /// Backdrop blur strength, `MIN_BLUR_INTENSITY..=MAX_BLUR_INTENSITY`.
    /// Only visible when acrylic is active for a surface.
    pub blur_intensity: f32,
    pub dock_position: DockPosition,
    /// Base dock icon size in logical pixels.
    pub dock_icon_size: u32,
    pub dock_magnification: bool,
    /// User-pinned Dock entry ids, in Dock order (0.19.0).
    /// `None` = never customized: the shell picks a default Dock
    /// from installed apps. `Some(vec![])` = the user unpinned
    /// everything on purpose. The distinction matters, so the
    /// settings file only writes the key when this is `Some`.
    pub dock_pins: Option<Vec<String>>,
    /// Whether `dock_pins` still holds the shell's auto-selected
    /// defaults (`true`, the default) rather than a list the user
    /// pinned/unpinned by hand (`false`). The 0.20.0 migration
    /// clears auto pins once so the improved default selection
    /// re-runs; hand-customized pins are never cleared.
    pub dock_pins_auto: bool,
    /// Hide the dock until the pointer touches the screen edge.
    pub dock_auto_hide: bool,
    pub menu_bar_visible: bool,
    /// Show the menu bar on every display, not just the primary one.
    pub menu_bar_all_displays: bool,
    /// Global chord that opens quick search (default Ctrl+Alt+Space).
    pub search_hotkey: Hotkey,
    /// Index files in known folders for search. Off = apps/settings only.
    pub search_index_files: bool,
    /// Phase 6 title bars master switch. Default OFF: no other
    /// app's window is ever touched until the user opts in here
    /// *and* allowlists the app below.
    pub titlebar_enabled: bool,
    /// Per-app opt-ins for caption harmonisation / traffic-light
    /// overlay. Empty by default; hard exclusions in
    /// `crate::allowlist` apply on top and cannot be overridden.
    pub titlebar_allowlist: Vec<AllowlistEntry>,
    /// Phase 8: check for updates automatically. Default OFF
    /// (opt-in): when on, the shell fetches a signed manifest at
    /// most daily; it never auto-installs and sends no telemetry.
    pub update_check: bool,
    /// Release channel subscribed to for update offers.
    pub update_channel: Channel,
    /// Unix seconds of the last update check (0 = never).
    /// State, not a user preference; not shown in Pengaturan.
    pub last_update_check: i64,
    /// Version the user explicitly skipped ("" = none). State.
    pub skipped_version: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            settings_version: 2,
            // Indonesian is a first-class locale in this project, so it is
            // the default rather than an afterthought translation.
            locale: Locale::Id,
            appearance: Appearance::System,
            glass_opacity: 0.72,
            reduce_transparency: false,
            renderer: RendererPreference::Auto,
            blur: BlurPreference::Auto,
            blur_intensity: DEFAULT_BLUR_INTENSITY,
            dock_position: DockPosition::Bottom,
            dock_icon_size: 48,
            dock_magnification: true,
            dock_pins: None,
            dock_pins_auto: true,
            dock_auto_hide: false,
            menu_bar_visible: true,
            menu_bar_all_displays: false,
            search_hotkey: Hotkey::default(),
            search_index_files: true,
            titlebar_enabled: false,
            titlebar_allowlist: Vec::new(),
            update_check: false,
            update_channel: Channel::Stable,
            last_update_check: 0,
            skipped_version: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingsError {
    GlassOpacityOutOfRange(f32),
    DockIconSizeOutOfRange(u32),
    BlurIntensityOutOfRange(f32),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsError::GlassOpacityOutOfRange(v) => write!(
                f,
                "glass_opacity {v} di luar rentang {MIN_GLASS_OPACITY}..={MAX_GLASS_OPACITY}"
            ),
            SettingsError::DockIconSizeOutOfRange(v) => write!(
                f,
                "dock_icon_size {v} di luar rentang {MIN_DOCK_ICON_SIZE}..={MAX_DOCK_ICON_SIZE}"
            ),
            SettingsError::BlurIntensityOutOfRange(v) => write!(
                f,
                "blur_intensity {v} di luar rentang {MIN_BLUR_INTENSITY}..={MAX_BLUR_INTENSITY}"
            ),
        }
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    /// Collect every validation problem instead of failing on the first,
    /// so a settings UI can show all of them at once.
    pub fn validate(&self) -> Result<(), Vec<SettingsError>> {
        let mut errors = Vec::new();
        if !self.glass_opacity.is_finite()
            || self.glass_opacity < MIN_GLASS_OPACITY
            || self.glass_opacity > MAX_GLASS_OPACITY
        {
            errors.push(SettingsError::GlassOpacityOutOfRange(self.glass_opacity));
        }
        if self.dock_icon_size < MIN_DOCK_ICON_SIZE || self.dock_icon_size > MAX_DOCK_ICON_SIZE {
            errors.push(SettingsError::DockIconSizeOutOfRange(self.dock_icon_size));
        }
        if !self.blur_intensity.is_finite()
            || self.blur_intensity < MIN_BLUR_INTENSITY
            || self.blur_intensity > MAX_BLUR_INTENSITY
        {
            errors.push(SettingsError::BlurIntensityOutOfRange(self.blur_intensity));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// Repair out-of-range values in place (used after loading a hand-edited
    /// or older settings file). Returns true if anything changed.
    pub fn sanitize(&mut self) -> bool {
        let before = self.clone();
        if !self.glass_opacity.is_finite() {
            self.glass_opacity = Settings::default().glass_opacity;
        }
        self.glass_opacity = self
            .glass_opacity
            .clamp(MIN_GLASS_OPACITY, MAX_GLASS_OPACITY);
        if !self.blur_intensity.is_finite() {
            self.blur_intensity = DEFAULT_BLUR_INTENSITY;
        }
        self.blur_intensity = self
            .blur_intensity
            .clamp(MIN_BLUR_INTENSITY, MAX_BLUR_INTENSITY);
        self.dock_icon_size = self
            .dock_icon_size
            .clamp(MIN_DOCK_ICON_SIZE, MAX_DOCK_ICON_SIZE);
        if !self.search_hotkey.is_valid() {
            self.search_hotkey = Hotkey::default();
        }
        // Allowlist: drop invalid entries, dedupe by identity
        // (first entry wins), cap the list. Identity is the
        // normalized name+path pair.
        let mut seen: Vec<(String, Option<String>)> = Vec::new();
        self.titlebar_allowlist.retain(|entry| {
            if !entry.is_valid() {
                return false;
            }
            let key = (entry.exe_name.clone(), entry.exe_path.clone());
            if seen.contains(&key) {
                return false;
            }
            seen.push(key);
            true
        });
        self.titlebar_allowlist.truncate(MAX_ALLOWLIST_ENTRIES);
        // Dock pins: trim, drop empties and anything carrying
        // control characters, dedupe keeping first occurrence,
        // cap the list. `None` (never customized) stays `None`.
        if let Some(pins) = &mut self.dock_pins {
            let mut seen: Vec<String> = Vec::new();
            pins.retain_mut(|pin| {
                let trimmed = pin.trim();
                if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
                    return false;
                }
                if seen.iter().any(|s| s == trimmed) {
                    return false;
                }
                seen.push(trimmed.to_string());
                *pin = trimmed.to_string();
                true
            });
            pins.truncate(MAX_DOCK_PINS);
        }
        if self.last_update_check < 0 {
            self.last_update_check = 0;
        }
        if !self.skipped_version.is_empty()
            && crate::update::Version::parse(&self.skipped_version).is_none()
        {
            self.skipped_version.clear();
        }
        *self != before
    }

    /// Effective glass opacity after accessibility preferences are applied.
    pub fn effective_glass_opacity(&self) -> f32 {
        if self.reduce_transparency {
            0.98
        } else {
            self.glass_opacity
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_indonesian() {
        let s = Settings::default();
        assert_eq!(s.locale, Locale::Id);
        assert!(s.validate().is_ok());
        // 0.20.0 defaults: follow Windows, schema v2, auto pins.
        assert_eq!(s.appearance, Appearance::System);
        assert_eq!(Appearance::default(), Appearance::System);
        assert_eq!(s.settings_version, 2);
        assert!(s.dock_pins_auto);
    }

    #[test]
    fn render_defaults_are_auto_auto_07() {
        let s = Settings::default();
        assert_eq!(s.renderer, RendererPreference::Auto);
        assert_eq!(s.blur, BlurPreference::Auto);
        assert_eq!(s.blur_intensity, 0.7);
        assert_eq!(s.blur_intensity, DEFAULT_BLUR_INTENSITY);
    }

    #[test]
    fn blur_intensity_validate_and_sanitize() {
        for bad in [-0.1, 1.1, f32::NAN, f32::INFINITY] {
            let s = Settings {
                blur_intensity: bad,
                ..Settings::default()
            };
            let errors = s.validate().unwrap_err();
            assert_eq!(errors.len(), 1, "{bad}");
            assert!(matches!(
                errors[0],
                SettingsError::BlurIntensityOutOfRange(_)
            ));
        }
        // Bounds themselves are legal.
        for ok in [MIN_BLUR_INTENSITY, MAX_BLUR_INTENSITY] {
            let s = Settings {
                blur_intensity: ok,
                ..Settings::default()
            };
            assert!(s.validate().is_ok(), "{ok}");
        }
        let mut s = Settings {
            blur_intensity: 4.0,
            ..Settings::default()
        };
        assert!(s.sanitize());
        assert_eq!(s.blur_intensity, MAX_BLUR_INTENSITY);
        s.blur_intensity = -2.0;
        assert!(s.sanitize());
        assert_eq!(s.blur_intensity, MIN_BLUR_INTENSITY);
        s.blur_intensity = f32::NAN;
        assert!(s.sanitize());
        assert_eq!(s.blur_intensity, DEFAULT_BLUR_INTENSITY);
        assert!(!s.sanitize());
    }

    #[test]
    fn validate_reports_all_problems() {
        let s = Settings {
            glass_opacity: 2.0,
            dock_icon_size: 4,
            ..Settings::default()
        };
        let errors = s.validate().unwrap_err();
        assert_eq!(errors.len(), 2);
    }

    #[test]
    fn sanitize_clamps_and_repairs_nan() {
        let mut s = Settings {
            glass_opacity: f32::NAN,
            dock_icon_size: 500,
            ..Settings::default()
        };
        assert!(s.sanitize());
        assert!(s.validate().is_ok());
        assert_eq!(s.dock_icon_size, MAX_DOCK_ICON_SIZE);
        // Second pass is a no-op.
        assert!(!s.sanitize());
    }

    #[test]
    fn system_appearance_follows_os() {
        assert_eq!(Appearance::System.resolved(true), Appearance::Dark);
        assert_eq!(Appearance::System.resolved(false), Appearance::Light);
        assert_eq!(Appearance::Light.resolved(true), Appearance::Light);
    }

    #[test]
    fn titlebar_defaults_off_with_empty_allowlist() {
        let s = Settings::default();
        assert!(!s.titlebar_enabled);
        assert!(s.titlebar_allowlist.is_empty());
    }

    #[test]
    fn sanitize_cleans_allowlist() {
        let good = AllowlistEntry::new("notepad.exe", Some("C:\\Windows\\notepad.exe"), true, true);
        let mut s = Settings {
            titlebar_allowlist: vec![
                good.clone(),
                good.clone(),
                AllowlistEntry::new("bogus", None, true, true),
                AllowlistEntry::new("calc.exe", None, false, false),
            ],
            ..Settings::default()
        };
        assert!(s.sanitize());
        assert_eq!(s.titlebar_allowlist, vec![good]);
        assert!(!s.sanitize());
    }

    #[test]
    fn dock_pins_default_none_and_sanitize() {
        assert_eq!(Settings::default().dock_pins, None);
        let mut s = Settings {
            dock_pins: Some(vec![
                " app.explorer ".to_string(),
                String::new(),
                "   ".to_string(),
                "app.explorer".to_string(),
                "bad\u{7}id".to_string(),
                "app.lnk:C:\\Apps\\Foo Bar.lnk".to_string(),
            ]),
            ..Settings::default()
        };
        assert!(s.sanitize());
        assert_eq!(
            s.dock_pins,
            Some(vec![
                "app.explorer".to_string(),
                "app.lnk:C:\\Apps\\Foo Bar.lnk".to_string(),
            ])
        );
        assert!(!s.sanitize());
        // Cap at MAX_DOCK_PINS, order preserved.
        let mut s = Settings {
            dock_pins: Some((0..40).map(|i| format!("pin.{i}")).collect()),
            ..Settings::default()
        };
        assert!(s.sanitize());
        let pins = s.dock_pins.unwrap();
        assert_eq!(pins.len(), MAX_DOCK_PINS);
        assert_eq!(pins[0], "pin.0");
        assert_eq!(
            pins[MAX_DOCK_PINS - 1],
            format!("pin.{}", MAX_DOCK_PINS - 1)
        );
        // Some([]) is a deliberate choice, not repaired into None.
        let mut s = Settings {
            dock_pins: Some(Vec::new()),
            ..Settings::default()
        };
        assert!(!s.sanitize());
        assert_eq!(s.dock_pins, Some(Vec::new()));
    }

    #[test]
    fn reduce_transparency_wins_over_opacity() {
        let s = Settings {
            glass_opacity: 0.2,
            reduce_transparency: true,
            ..Settings::default()
        };
        assert!(s.effective_glass_opacity() > 0.9);
    }
}
