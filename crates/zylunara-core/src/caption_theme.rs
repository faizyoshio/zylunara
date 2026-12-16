//! Caption colours for DWM harmonisation, derived from theme
//! tokens. The Windows layer feeds these to
//! `DwmSetWindowAttribute` (caption/border/text colour, immersive
//! dark mode, corner preference) and resets them with
//! `DWMWA_COLOR_DEFAULT` on exit/disable. Pure data + colour math,
//! unit-tested here; no Win32 in this module.

use crate::settings::Appearance;
use crate::theme::{Color, ThemeTokens};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CornerPreference {
    /// Leave the OS default (reset value).
    Default,
    Round,
    RoundSmall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptionTheme {
    pub dark_mode: bool,
    pub caption: Color,
    pub border: Color,
    pub text: Color,
    pub corner: CornerPreference,
}

fn opaque(color: Color) -> Color {
    Color { a: 255, ..color }
}

/// Blend `over` onto `base` at `amount` (0 = base, 1 = over).
fn mix(base: Color, over: Color, amount: f32) -> Color {
    let amount = amount.clamp(0.0, 1.0);
    let channel = |b: u8, o: u8| (b as f32 + (o as f32 - b as f32) * amount).round() as u8;
    Color::rgba(
        channel(base.r, over.r),
        channel(base.g, over.g),
        channel(base.b, over.b),
        255,
    )
}

impl CaptionTheme {
    /// Caption colours that sit naturally next to Zylunara's own
    /// glass surfaces: the glass fill made opaque (DWM caption
    /// colours have no alpha), theme foreground as text, and a
    /// border partway between the two so it reads as a hairline in
    /// both appearances.
    pub fn from_tokens(tokens: &ThemeTokens) -> CaptionTheme {
        let caption = opaque(tokens.glass_fill);
        CaptionTheme {
            dark_mode: tokens.appearance == Appearance::Dark,
            caption,
            border: mix(caption, tokens.foreground, 0.28),
            text: opaque(tokens.foreground),
            corner: CornerPreference::Round,
        }
    }

    /// Caption text must stay readable on the caption colour
    /// (WCAG AA for normal text). Both shipped themes pass; the
    /// test keeps future token changes honest.
    pub fn text_contrast_ok(&self) -> bool {
        self.text.contrast_ratio(self.caption) >= 4.5
    }
}

/// DWM colour attributes take a Win32 `COLORREF`: `0x00BBGGRR`.
pub fn colorref(color: Color) -> u32 {
    (u32::from(color.b) << 16) | (u32::from(color.g) << 8) | u32::from(color.r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    fn tokens(appearance: Appearance) -> ThemeTokens {
        ThemeTokens::from_settings(
            &Settings {
                appearance,
                ..Settings::default()
            },
            true,
        )
    }

    #[test]
    fn dark_theme_gives_dark_caption_with_readable_text() {
        let theme = CaptionTheme::from_tokens(&tokens(Appearance::Dark));
        assert!(theme.dark_mode);
        assert!(theme.text_contrast_ok());
        assert!(theme.caption.luminance() < theme.text.luminance());
        assert_eq!(theme.caption.a, 255);
        assert_eq!(theme.corner, CornerPreference::Round);
    }

    #[test]
    fn light_theme_gives_light_caption_with_readable_text() {
        let theme = CaptionTheme::from_tokens(&tokens(Appearance::Light));
        assert!(!theme.dark_mode);
        assert!(theme.text_contrast_ok());
        assert!(theme.caption.luminance() > theme.text.luminance());
    }

    #[test]
    fn border_sits_between_caption_and_text() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let theme = CaptionTheme::from_tokens(&tokens(appearance));
            let (lo, hi) = {
                let (a, b) = (theme.caption.luminance(), theme.text.luminance());
                if a < b {
                    (a, b)
                } else {
                    (b, a)
                }
            };
            let border = theme.border.luminance();
            assert!(border > lo && border < hi, "{appearance:?}");
        }
    }

    #[test]
    fn colorref_is_bgr() {
        assert_eq!(colorref(Color::rgba(0x11, 0x22, 0x33, 255)), 0x00332211);
        assert_eq!(colorref(Color::rgba(255, 0, 0, 255)), 0x000000FF);
        assert_eq!(colorref(Color::rgba(0, 0, 255, 255)), 0x00FF0000);
    }

    #[test]
    fn glass_opacity_does_not_leak_into_caption() {
        // Caption colour is opaque regardless of glass opacity
        // setting; translucency belongs to our own surfaces.
        let settings = Settings {
            glass_opacity: 0.2,
            ..Settings::default()
        };
        let theme = CaptionTheme::from_tokens(&ThemeTokens::from_settings(&settings, true));
        assert_eq!(theme.caption.a, 255);
        assert_eq!(theme.caption.r, 32);
    }
}
