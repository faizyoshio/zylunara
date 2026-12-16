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
    #[default]
    Dark,
    /// Follow the operating system's light/dark choice.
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

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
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
            // Indonesian is a first-class locale in this project, so it is
            // the default rather than an afterthought translation.
            locale: Locale::Id,
            appearance: Appearance::Dark,
            glass_opacity: 0.72,
            reduce_transparency: false,
            renderer: RendererPreference::Auto,
            blur: BlurPreference::Auto,
            blur_intensity: DEFAULT_BLUR_INTENSITY,
            dock_position: DockPosition::Bottom,
            dock_icon_size: 48,
            dock_magnification: true,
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
    fn reduce_transparency_wins_over_opacity() {
        let s = Settings {
            glass_opacity: 0.2,
            reduce_transparency: true,
            ..Settings::default()
        };
        assert!(s.effective_glass_opacity() > 0.9);
    }
}
