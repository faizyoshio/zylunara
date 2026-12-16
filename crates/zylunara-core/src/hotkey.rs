//! Global search hotkey model: parse/format/validate a chord like
//! `ctrl+alt+space`, plus the fallback chain used when another app
//! already owns the configured chord.
//!
//! Core stays platform-neutral: modifiers are plain booleans and the
//! key is a Windows virtual-key code value (the only platform this
//! shell targets), but no Win32 types leak in. The platform layer maps
//! booleans to `MOD_*` flags and registers the chord.
//!
//! Default is Ctrl+Alt+Space, deliberately NOT Alt+Space: that chord
//! is the Windows system-menu accelerator and the default of popular
//! launchers, so it is the most likely to already be taken.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code (e.g. 0x20 = Space).
    pub vk: u32,
}

pub const VK_SPACE: u32 = 0x20;

impl Default for Hotkey {
    fn default() -> Self {
        Hotkey {
            ctrl: true,
            alt: true,
            shift: false,
            win: false,
            vk: VK_SPACE,
        }
    }
}

/// Chords tried, in order, when the configured one is already
/// registered by another process (ERROR_HOTKEY_ALREADY_REGISTERED).
/// The configured chord itself is skipped if it appears here.
pub const FALLBACK_HOTKEYS: &[Hotkey] = &[
    Hotkey {
        ctrl: true,
        alt: true,
        shift: false,
        win: false,
        vk: VK_SPACE,
    },
    Hotkey {
        ctrl: true,
        alt: false,
        shift: true,
        win: false,
        vk: VK_SPACE,
    },
    Hotkey {
        ctrl: false,
        alt: true,
        shift: false,
        win: true,
        vk: VK_SPACE,
    },
];

fn key_name(vk: u32) -> Option<String> {
    Some(match vk {
        VK_SPACE => "space".to_string(),
        0x41..=0x5A => ((vk as u8) as char).to_ascii_lowercase().to_string(),
        0x30..=0x39 => ((vk as u8) as char).to_string(),
        0x70..=0x7B => format!("f{}", vk - 0x6F),
        _ => return None,
    })
}

fn parse_key(name: &str) -> Option<u32> {
    match name {
        "space" | "spasi" => Some(VK_SPACE),
        _ if name.len() == 1 => {
            let c = name.chars().next()?;
            if c.is_ascii_alphabetic() {
                Some(c.to_ascii_uppercase() as u32)
            } else if c.is_ascii_digit() {
                Some(c as u32)
            } else {
                None
            }
        }
        _ if name.starts_with('f') => {
            let n: u32 = name[1..].parse().ok()?;
            if (1..=12).contains(&n) {
                Some(0x6F + n)
            } else {
                None
            }
        }
        _ => None,
    }
}

impl Hotkey {
    /// Parse `ctrl+alt+space` style text (case-insensitive, `control`
    /// and `win`/`meta`/`super` accepted). Ctrl, Alt, or Win is
    /// required: Shift alone (or a bare key) would eat ordinary typing
    /// system-wide, e.g. `shift+k` is just capital K.
    pub fn parse(text: &str) -> Option<Hotkey> {
        let mut hotkey = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        let mut key_seen = false;
        for part in text.split('+') {
            match part.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hotkey.ctrl = true,
                "alt" => hotkey.alt = true,
                "shift" => hotkey.shift = true,
                "win" | "meta" | "super" => hotkey.win = true,
                "" => return None,
                name => {
                    if key_seen {
                        return None;
                    }
                    hotkey.vk = parse_key(name)?;
                    key_seen = true;
                }
            }
        }
        if key_seen && hotkey.is_valid() {
            Some(hotkey)
        } else {
            None
        }
    }

    pub fn has_modifier(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.win
    }

    /// A global chord must include Ctrl, Alt, or Win. Shift may join
    /// one of those, but Shift alone is ordinary typing (capital
    /// letters / shifted digits) and must never be grabbed globally.
    pub fn is_valid(&self) -> bool {
        (self.ctrl || self.alt || self.win) && key_name(self.vk).is_some()
    }

    /// Human label like `Ctrl+Alt+Space` for menus and notices.
    pub fn label(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        let key = key_name(self.vk).unwrap_or_else(|| format!("vk{}", self.vk));
        parts.push(match key.as_str() {
            "space" => "Space".to_string(),
            other if other.len() == 1 => other.to_ascii_uppercase(),
            other => other.to_ascii_uppercase(),
        });
        parts.join("+")
    }

    /// Candidate chords to try in order: configured first, then the
    /// fallback chain without duplicates.
    pub fn candidates(configured: Hotkey) -> Vec<Hotkey> {
        let mut out = vec![configured];
        for fallback in FALLBACK_HOTKEYS {
            if !out.contains(fallback) {
                out.push(*fallback);
            }
        }
        out
    }
}

impl fmt::Display for Hotkey {
    /// Canonical settings-file form, e.g. `ctrl+alt+space`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        if self.ctrl {
            parts.push("ctrl".to_string());
        }
        if self.alt {
            parts.push("alt".to_string());
        }
        if self.shift {
            parts.push("shift".to_string());
        }
        if self.win {
            parts.push("win".to_string());
        }
        parts.push(key_name(self.vk).unwrap_or_else(|| format!("vk{}", self.vk)));
        write!(f, "{}", parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_ctrl_alt_space_not_alt_space() {
        let d = Hotkey::default();
        assert_eq!(d.to_string(), "ctrl+alt+space");
        assert_eq!(d.label(), "Ctrl+Alt+Space");
        assert!(d.is_valid());
    }

    #[test]
    fn parse_round_trips() {
        for text in [
            "ctrl+alt+space",
            "ctrl+shift+space",
            "alt+win+space",
            "ctrl+shift+k",
            "alt+f9",
            "ctrl+1",
        ] {
            let parsed = Hotkey::parse(text).unwrap();
            assert_eq!(parsed.to_string(), text);
            assert!(parsed.is_valid());
        }
        // Aliases and case/space tolerance.
        assert_eq!(
            Hotkey::parse("Control + Alt + Spasi"),
            Some(Hotkey::default())
        );
        assert_eq!(Hotkey::parse("meta+space").map(|h| h.win), Some(true));
    }

    #[test]
    fn bare_or_unknown_keys_rejected() {
        for text in [
            "space",
            "k",
            "ctrl+",
            "ctrl+alt",
            "ctrl+banana",
            "",
            "ctrl+k+j",
            "shift+k",
            "shift+space",
            "shift+1",
        ] {
            assert_eq!(Hotkey::parse(text), None, "{text}");
        }
    }

    #[test]
    fn fallback_candidates_start_with_configured_and_dedupe() {
        let candidates = Hotkey::candidates(Hotkey::default());
        assert_eq!(candidates[0], Hotkey::default());
        assert_eq!(candidates.len(), 3);
        let custom = Hotkey::parse("ctrl+shift+k").unwrap();
        let candidates = Hotkey::candidates(custom);
        assert_eq!(candidates[0], custom);
        assert_eq!(candidates.len(), 4);
    }
}
