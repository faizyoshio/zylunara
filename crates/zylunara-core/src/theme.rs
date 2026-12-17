//! Theme tokens: the single source of truth for colors and glass metrics.
//!
//! The renderer (Direct2D on Windows) consumes these tokens; it must not
//! hard-code its own colors. Adding a theme means adding a token set here,
//! not touching drawing code.

use crate::settings::{Appearance, Settings};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Color { r, g, b, a }
    }

    pub fn with_alpha(self, alpha: f32) -> Self {
        let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
        Color { a, ..self }
    }

    /// Relative luminance (WCAG), 0.0 = black, 1.0 = white. Alpha ignored.
    pub fn luminance(self) -> f32 {
        fn channel(c: u8) -> f32 {
            let c = c as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }

    /// WCAG contrast ratio against another color, 1.0..=21.0.
    pub fn contrast_ratio(self, other: Color) -> f32 {
        let (hi, lo) = {
            let (a, b) = (self.luminance(), other.luminance());
            if a >= b {
                (a, b)
            } else {
                (b, a)
            }
        };
        (hi + 0.05) / (lo + 0.05)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub appearance: Appearance,
    /// Glass surface fill (menu bar, panels).
    pub glass_fill: Color,
    /// Dock pill fill (0.20.0): slightly deeper than `glass_fill`
    /// and more transparent (0.68x the glass opacity, unless
    /// transparency is reduced), so the pill reads as true glass
    /// over any wallpaper instead of an opaque slab.
    pub dock_fill: Color,
    /// Dock pill hairline border.
    pub dock_border: Color,
    /// Solid window background.
    pub window_background: Color,
    pub foreground: Color,
    pub foreground_secondary: Color,
    pub accent: Color,
    pub border: Color,
    pub corner_radius: f32,
    /// Backdrop blur radius in logical pixels; 0 when transparency is reduced.
    pub blur_radius: f32,
    pub shadow_opacity: f32,
}

impl ThemeTokens {
    pub fn from_settings(settings: &Settings, os_prefers_dark: bool) -> Self {
        let appearance = settings.appearance.resolved(os_prefers_dark);
        let opacity = settings.effective_glass_opacity();
        let blur_radius = if settings.reduce_transparency {
            0.0
        } else {
            24.0
        };
        // Dock glass is more transparent than panels, but reduced
        // transparency means opaque everywhere, Dock included.
        let dock_opacity = if settings.reduce_transparency {
            opacity
        } else {
            opacity * 0.68
        };
        match appearance {
            Appearance::Light => ThemeTokens {
                appearance,
                glass_fill: Color::rgba(246, 246, 248, 255).with_alpha(opacity),
                dock_fill: Color::rgba(246, 246, 248, 255).with_alpha(dock_opacity),
                dock_border: Color::rgba(0, 0, 0, 40),
                window_background: Color::rgba(255, 255, 255, 255),
                foreground: Color::rgba(24, 24, 28, 255),
                foreground_secondary: Color::rgba(96, 96, 104, 255),
                accent: Color::rgba(0, 102, 204, 255),
                border: Color::rgba(0, 0, 0, 28),
                corner_radius: 12.0,
                blur_radius,
                shadow_opacity: 0.18,
            },
            // System has already been resolved above; anything not
            // Light is Dark.
            _ => ThemeTokens {
                appearance: Appearance::Dark,
                glass_fill: Color::rgba(32, 32, 38, 255).with_alpha(opacity),
                dock_fill: Color::rgba(28, 28, 32, 255).with_alpha(dock_opacity),
                dock_border: Color::rgba(255, 255, 255, 64),
                window_background: Color::rgba(28, 28, 32, 255),
                foreground: Color::rgba(242, 242, 246, 255),
                foreground_secondary: Color::rgba(168, 168, 176, 255),
                accent: Color::rgba(64, 156, 255, 255),
                border: Color::rgba(255, 255, 255, 32),
                corner_radius: 12.0,
                blur_radius,
                shadow_opacity: 0.42,
            },
        }
    }

    /// Body text must stay readable on the window background (WCAG AA).
    pub fn text_contrast_ok(&self) -> bool {
        self.foreground.contrast_ratio(self.window_background) >= 4.5
    }

    /// Foreground text on the glass fill must stay readable (WCAG
    /// AA, >= 4.5) no matter what is behind the glass: the fill is
    /// composited over pure black *and* pure white (the two
    /// extremes of wallpaper/blur backdrop) and both must pass.
    pub fn glass_contrast_ok(&self) -> bool {
        [Color::rgba(0, 0, 0, 255), Color::rgba(255, 255, 255, 255)]
            .iter()
            .all(|backdrop| {
                let composited = composite_over(self.glass_fill, *backdrop);
                self.foreground.contrast_ratio(composited) >= 4.5
            })
    }
}

/// Alpha-composite `fg` over opaque `bg` (simple source-over in
/// sRGB space, matching how the renderer blends the glass fill).
fn composite_over(fg: Color, bg: Color) -> Color {
    let a = fg.a as f32 / 255.0;
    let mix = |f: u8, b: u8| (f as f32 * a + b as f32 * (1.0 - a)).round() as u8;
    Color::rgba(mix(fg.r, bg.r), mix(fg.g, bg.g), mix(fg.b, bg.b), 255)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_text_are_readable() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let s = Settings {
                appearance,
                ..Settings::default()
            };
            let tokens = ThemeTokens::from_settings(&s, true);
            assert!(tokens.text_contrast_ok(), "{appearance:?} contrast too low");
        }
    }

    #[test]
    fn dock_tokens_and_glass_contrast() {
        // Default opacity 0.72: dock alpha = 0.72 * 0.68 ~= 0.49 (~125).
        // Default appearance is System; os_prefers_dark=true -> Dark.
        let dark = ThemeTokens::from_settings(&Settings::default(), true);
        assert_eq!(
            (dark.dock_fill.r, dark.dock_fill.g, dark.dock_fill.b),
            (28, 28, 32)
        );
        assert!(
            (dark.dock_fill.a as i32 - 125).abs() <= 1,
            "{}",
            dark.dock_fill.a
        );
        assert_eq!(dark.dock_border, Color::rgba(255, 255, 255, 64));
        assert_eq!(dark.border, Color::rgba(255, 255, 255, 32));
        assert!(dark.glass_contrast_ok(), "dark glass contrast");

        let light = ThemeTokens::from_settings(
            &Settings {
                appearance: Appearance::Light,
                ..Settings::default()
            },
            true,
        );
        assert_eq!(
            (light.dock_fill.r, light.dock_fill.g, light.dock_fill.b),
            (246, 246, 248)
        );
        assert_eq!(light.dock_fill.a, dark.dock_fill.a);
        assert_eq!(light.dock_border, Color::rgba(0, 0, 0, 40));
        assert_eq!(light.border, Color::rgba(0, 0, 0, 28));
        assert!(light.glass_contrast_ok(), "light glass contrast");
    }

    #[test]
    fn opacity_setting_reaches_glass_fill() {
        let s = Settings {
            glass_opacity: 0.5,
            ..Settings::default()
        };
        let tokens = ThemeTokens::from_settings(&s, true);
        assert_eq!(tokens.glass_fill.a, 128);
        assert!(tokens.blur_radius > 0.0);
    }

    #[test]
    fn reduce_transparency_disables_blur() {
        let s = Settings {
            reduce_transparency: true,
            ..Settings::default()
        };
        let tokens = ThemeTokens::from_settings(&s, true);
        assert_eq!(tokens.blur_radius, 0.0);
        assert!(tokens.glass_fill.a > 240);
        // Reduced transparency: dock multiplier is 1.0, so the
        // pill is as opaque as the panels, not 0.68x.
        assert_eq!(tokens.dock_fill.a, tokens.glass_fill.a);
    }

    #[test]
    fn contrast_ratio_extremes() {
        let black = Color::rgba(0, 0, 0, 255);
        let white = Color::rgba(255, 255, 255, 255);
        assert!((black.contrast_ratio(white) - 21.0).abs() < 0.1);
        assert!((black.contrast_ratio(black) - 1.0).abs() < 0.001);
    }
}
