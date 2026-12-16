//! Field descriptors and value binding for Pengaturan Sistem (Phase 7).
//!
//! This module is the contract between [`Settings`] and whatever window
//! renders it: the platform layer iterates [`FIELDS`], draws one control
//! per descriptor (toggle / slider / choice / text), reads the current
//! value with [`get_value`], and writes edits back with [`set_value`] —
//! usually through a [`SettingsDraft`] so the UI can show what changed
//! and offer save/reset. No rendering, persistence, or Win32 here.
//!
//! Conventions:
//!
//! * `id` is exactly the `Settings` field name, which is also the
//!   `settings.toml` key, so logs and hand-edited files line up.
//!   One exception: field/id `blur` persists as the `backdrop`
//!   settings.toml key (Phase 9 naming); `settings_file` accepts
//!   both spellings on read and merge.
//! * `group`, `label_key`, choice `options`, and
//!   `unsupported_reason_key` are all i18n keys for
//!   [`crate::i18n::t`]; this module never hard-codes display text.
//! * Every `Settings` field has exactly one descriptor, including
//!   `titlebar_allowlist`. Fields the shell does not honour yet are
//!   `supported: false` with a reason key: the UI should render them
//!   disabled (or hide them) and show the reason, never pretend they
//!   work. `set_value` still accepts them so a value chosen today is
//!   persisted and takes effect when the shell catches up.
//! * `titlebar_allowlist` is the one deliberate exception to "disabled
//!   means ignored": the value is live, but it is managed through the
//!   per-app opt-in menu (Phase 6), not a raw text editor in
//!   Pengaturan Sistem. Its `Text` binding exists so dirty tracking
//!   and tests can see it; the settings window should not offer it as
//!   an editable field.

use crate::allowlist::AllowlistEntry;
use crate::dock::DockPosition;
use crate::hotkey::Hotkey;
use crate::i18n::Locale;
use crate::render::{BlurPreference, RendererPreference};
use crate::settings::{
    Appearance, Settings, MAX_BLUR_INTENSITY, MAX_DOCK_ICON_SIZE, MAX_GLASS_OPACITY,
    MIN_BLUR_INTENSITY, MIN_DOCK_ICON_SIZE, MIN_GLASS_OPACITY,
};
use crate::update::Channel;

/// What control a field needs.
///
/// `Slider` bounds are `f32` for both float and integer fields so the
/// renderer has one code path; `integer: true` means values step by
/// whole numbers and bind as [`FieldValue::Int`] (a `Float` write is
/// rounded, see [`set_value`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FieldKind {
    Toggle,
    Slider {
        min: f32,
        max: f32,
        step: f32,
        integer: bool,
    },
    /// `options` are i18n label keys, in binding order: the stored
    /// value is the index into this list ([`FieldValue::Choice`]).
    Choice {
        options: &'static [&'static str],
    },
    /// Free text that [`set_value`] parses and validates
    /// (currently the search hotkey chord and the titlebar allowlist).
    Text,
}

/// One row of Pengaturan Sistem.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FieldDescriptor {
    /// `Settings` field name / `settings.toml` key, e.g. `"dock_icon_size"`.
    pub id: &'static str,
    /// i18n key of the section this field belongs to (see [`GROUPS`]).
    pub group: &'static str,
    /// i18n key of the field's label.
    pub label_key: &'static str,
    pub kind: FieldKind,
    /// False when the shell does not honour the field yet (or, for the
    /// allowlist, when it is managed elsewhere). Render disabled.
    pub supported: bool,
    /// i18n key explaining why a field is unsupported; `None` iff
    /// `supported` is true.
    pub unsupported_reason_key: Option<&'static str>,
}

/// Section keys in display order. Every descriptor's `group` is one
/// of these.
pub const GROUPS: &[&str] = &[
    "settings.group.general",
    "settings.group.appearance",
    "settings.group.dock",
    "settings.group.menu_bar",
    "settings.group.search",
    "settings.group.titlebar",
    "settings.group.update",
];

/// Every `Settings` field exactly once, in display order.
///
/// `supported: false` reflects the shell as of Phase 6: the Dock is
/// bottom-only (`dock_placement` has no side layout), there is no
/// auto-hide behaviour, and the menu bar is created for the primary
/// display only. The coordinator should re-check these three when the
/// shell grows the features, then flip the flags here.
pub const FIELDS: &[FieldDescriptor] = &[
    // Umum
    FieldDescriptor {
        id: "locale",
        group: "settings.group.general",
        label_key: "settings.language",
        kind: FieldKind::Choice {
            options: &["settings.language.id", "settings.language.en"],
        },
        supported: true,
        unsupported_reason_key: None,
    },
    // Tampilan
    FieldDescriptor {
        id: "appearance",
        group: "settings.group.appearance",
        label_key: "settings.appearance",
        kind: FieldKind::Choice {
            options: &[
                "settings.appearance.light",
                "settings.appearance.dark",
                "settings.appearance.system",
            ],
        },
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "glass_opacity",
        group: "settings.group.appearance",
        label_key: "settings.glass_opacity",
        kind: FieldKind::Slider {
            min: MIN_GLASS_OPACITY,
            max: MAX_GLASS_OPACITY,
            step: 0.01,
            integer: false,
        },
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "reduce_transparency",
        group: "settings.group.appearance",
        label_key: "settings.reduce_transparency",
        kind: FieldKind::Toggle,
        supported: true,
        unsupported_reason_key: None,
    },
    // Renderer + backdrop (Fase 9): pilihan disimpan apa adanya;
    // keputusan akhir (probe GPU, sesi remote, gerbang akrilik)
    // dihitung crate::render saat shell jalan.
    FieldDescriptor {
        id: "renderer",
        group: "settings.group.appearance",
        label_key: "settings.renderer",
        kind: FieldKind::Choice {
            options: &[
                "settings.renderer.auto",
                "settings.renderer.gpu",
                "settings.renderer.cpu",
            ],
        },
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        // Field/id `blur`, label + settings.toml key `backdrop`.
        id: "blur",
        group: "settings.group.appearance",
        label_key: "settings.backdrop",
        kind: FieldKind::Choice {
            options: &[
                "settings.backdrop.auto",
                "settings.backdrop.acrylic",
                "settings.backdrop.none",
            ],
        },
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "blur_intensity",
        group: "settings.group.appearance",
        label_key: "settings.blur_intensity",
        kind: FieldKind::Slider {
            min: MIN_BLUR_INTENSITY,
            max: MAX_BLUR_INTENSITY,
            step: 0.01,
            integer: false,
        },
        supported: true,
        unsupported_reason_key: None,
    },
    // Dock
    FieldDescriptor {
        id: "dock_position",
        group: "settings.group.dock",
        label_key: "settings.dock.position",
        kind: FieldKind::Choice {
            options: &[
                "settings.dock.position.bottom",
                "settings.dock.position.left",
                "settings.dock.position.right",
            ],
        },
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.dock_position"),
    },
    FieldDescriptor {
        id: "dock_icon_size",
        group: "settings.group.dock",
        label_key: "settings.dock.icon_size",
        kind: FieldKind::Slider {
            min: MIN_DOCK_ICON_SIZE as f32,
            max: MAX_DOCK_ICON_SIZE as f32,
            step: 1.0,
            integer: true,
        },
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "dock_magnification",
        group: "settings.group.dock",
        label_key: "settings.dock.magnification",
        kind: FieldKind::Toggle,
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "dock_auto_hide",
        group: "settings.group.dock",
        label_key: "settings.dock.auto_hide",
        kind: FieldKind::Toggle,
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.dock_auto_hide"),
    },
    // Menu bar
    FieldDescriptor {
        id: "menu_bar_visible",
        group: "settings.group.menu_bar",
        label_key: "settings.menu_bar.visible",
        kind: FieldKind::Toggle,
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "menu_bar_all_displays",
        group: "settings.group.menu_bar",
        label_key: "settings.menu_bar.all_displays",
        kind: FieldKind::Toggle,
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.menu_bar_all_displays"),
    },
    // Pencarian
    FieldDescriptor {
        id: "search_hotkey",
        group: "settings.group.search",
        label_key: "settings.search.hotkey",
        // Text, not Choice: any valid chord is allowed, and
        // `Hotkey::parse` already defines validity (Ctrl/Alt/Win
        // required). A future chord-capture control writes the same
        // canonical text, e.g. "ctrl+alt+space".
        kind: FieldKind::Text,
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "search_index_files",
        group: "settings.group.search",
        label_key: "settings.search.index_files",
        kind: FieldKind::Toggle,
        supported: true,
        unsupported_reason_key: None,
    },
    // Title bar aplikasi lain
    FieldDescriptor {
        id: "titlebar_enabled",
        group: "settings.group.titlebar",
        label_key: "settings.titlebar",
        kind: FieldKind::Toggle,
        supported: true,
        unsupported_reason_key: None,
    },
    FieldDescriptor {
        id: "titlebar_allowlist",
        group: "settings.group.titlebar",
        label_key: "settings.titlebar.allowlist",
        // Live value, wrong editor: entries are added per app from
        // the shell menu so eligibility checks run against a real
        // window. The Text binding (settings-file form, entries
        // joined with "; ") exists for dirty tracking and tests.
        kind: FieldKind::Text,
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.titlebar_allowlist"),
    },
    // Pembaruan (Fase 8): cek opt-in, tidak pernah pasang otomatis.
    FieldDescriptor {
        id: "update_check",
        group: "settings.group.update",
        label_key: "settings.update.check",
        kind: FieldKind::Toggle,
        // Stored opt-in, but the fetch itself is fail-closed
        // until a signing public key is embedded (Phase 8):
        // render disabled with the reason, never a placebo.
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.update_check"),
    },
    FieldDescriptor {
        id: "update_channel",
        group: "settings.group.update",
        label_key: "settings.update.channel",
        kind: FieldKind::Choice {
            options: &[
                "settings.update.channel.stable",
                "settings.update.channel.beta",
            ],
        },
        supported: true,
        unsupported_reason_key: None,
    },
    // State pemeriksa pembaruan: terlihat buat transparansi,
    // bukan diedit tangan dari UI.
    FieldDescriptor {
        id: "last_update_check",
        group: "settings.group.update",
        label_key: "settings.update.last_check",
        kind: FieldKind::Text,
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.update_state"),
    },
    FieldDescriptor {
        id: "skipped_version",
        group: "settings.group.update",
        label_key: "settings.update.skipped",
        kind: FieldKind::Text,
        supported: false,
        unsupported_reason_key: Some("settings.unsupported.update_state"),
    },
];

/// Look up a descriptor by field id.
pub fn descriptor(id: &str) -> Option<&'static FieldDescriptor> {
    FIELDS.iter().find(|field| field.id == id)
}

/// A field's value in renderer-friendly form.
///
/// Which variant a field uses is fixed by its [`FieldKind`]:
/// `Toggle -> Bool`, float `Slider -> Float`, integer
/// `Slider -> Int`, `Choice -> Choice(index)`, `Text -> Text`.
#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    Bool(bool),
    Float(f32),
    Int(u32),
    Choice(usize),
    Text(String),
}

/// Read one field. `None` only for an unknown id.
///
/// Text values are canonical: the hotkey in settings-file form
/// (`"ctrl+alt+space"`), the allowlist as `"; "`-joined
/// [`AllowlistEntry::to_setting`] entries (empty string when empty).
pub fn get_value(settings: &Settings, id: &str) -> Option<FieldValue> {
    Some(match id {
        "locale" => FieldValue::Choice(match settings.locale {
            Locale::Id => 0,
            Locale::En => 1,
        }),
        "appearance" => FieldValue::Choice(match settings.appearance {
            Appearance::Light => 0,
            Appearance::Dark => 1,
            Appearance::System => 2,
        }),
        "glass_opacity" => FieldValue::Float(settings.glass_opacity),
        "reduce_transparency" => FieldValue::Bool(settings.reduce_transparency),
        "renderer" => FieldValue::Choice(match settings.renderer {
            RendererPreference::Auto => 0,
            RendererPreference::Gpu => 1,
            RendererPreference::Cpu => 2,
        }),
        "blur" => FieldValue::Choice(match settings.blur {
            BlurPreference::Auto => 0,
            BlurPreference::Acrylic => 1,
            BlurPreference::None => 2,
        }),
        "blur_intensity" => FieldValue::Float(settings.blur_intensity),
        "dock_position" => FieldValue::Choice(match settings.dock_position {
            DockPosition::Bottom => 0,
            DockPosition::Left => 1,
            DockPosition::Right => 2,
        }),
        "dock_icon_size" => FieldValue::Int(settings.dock_icon_size),
        "dock_magnification" => FieldValue::Bool(settings.dock_magnification),
        "dock_auto_hide" => FieldValue::Bool(settings.dock_auto_hide),
        "menu_bar_visible" => FieldValue::Bool(settings.menu_bar_visible),
        "menu_bar_all_displays" => FieldValue::Bool(settings.menu_bar_all_displays),
        "search_hotkey" => FieldValue::Text(settings.search_hotkey.to_string()),
        "search_index_files" => FieldValue::Bool(settings.search_index_files),
        "titlebar_enabled" => FieldValue::Bool(settings.titlebar_enabled),
        "titlebar_allowlist" => FieldValue::Text(
            settings
                .titlebar_allowlist
                .iter()
                .map(AllowlistEntry::to_setting)
                .collect::<Vec<_>>()
                .join("; "),
        ),
        "update_check" => FieldValue::Bool(settings.update_check),
        "update_channel" => FieldValue::Choice(match settings.update_channel {
            Channel::Stable => 0,
            Channel::Beta => 1,
        }),
        "last_update_check" => FieldValue::Text(settings.last_update_check.to_string()),
        "skipped_version" => FieldValue::Text(settings.skipped_version.clone()),
        _ => return None,
    })
}

fn type_error(id: &str, expected: &str) -> String {
    format!("{id}: nilai harus {expected}")
}

fn as_bool(id: &str, value: &FieldValue) -> Result<bool, String> {
    match value {
        FieldValue::Bool(v) => Ok(*v),
        _ => Err(type_error(id, "ya/tidak (Bool)")),
    }
}

fn as_choice(id: &str, value: &FieldValue, options: usize) -> Result<usize, String> {
    match value {
        FieldValue::Choice(index) if *index < options => Ok(*index),
        FieldValue::Choice(index) => Err(format!("{id}: pilihan {index} di luar 0..{options}")),
        _ => Err(type_error(id, "pilihan (Choice)")),
    }
}

fn as_text<'a>(id: &str, value: &'a FieldValue) -> Result<&'a str, String> {
    match value {
        FieldValue::Text(v) => Ok(v),
        _ => Err(type_error(id, "teks (Text)")),
    }
}

/// Write one field, validating before touching `settings`.
///
/// * Unknown id, wrong [`FieldValue`] variant, out-of-range choice
///   index, unparseable hotkey/allowlist text, and non-finite slider
///   values are rejected with an Indonesian message and leave
///   `settings` completely unchanged.
/// * Finite slider values outside the descriptor bounds are clamped,
///   not rejected — a slider drag should never error. Integer sliders
///   also accept `Float` (rounded) and float sliders accept `Int`,
///   since renderers naturally produce one or the other.
/// * On success [`Settings::sanitize`] runs, so a pre-existing invalid
///   value elsewhere is repaired at the same time.
pub fn set_value(settings: &mut Settings, id: &str, value: &FieldValue) -> Result<(), String> {
    match id {
        "locale" => {
            settings.locale = match as_choice(id, value, 2)? {
                0 => Locale::Id,
                _ => Locale::En,
            };
        }
        "appearance" => {
            settings.appearance = match as_choice(id, value, 3)? {
                0 => Appearance::Light,
                1 => Appearance::Dark,
                _ => Appearance::System,
            };
        }
        "glass_opacity" => {
            let v = match value {
                FieldValue::Float(v) => *v,
                FieldValue::Int(v) => *v as f32,
                _ => return Err(type_error(id, "angka (Float)")),
            };
            if !v.is_finite() {
                return Err(format!("{id}: nilai harus angka berhingga"));
            }
            settings.glass_opacity = v.clamp(MIN_GLASS_OPACITY, MAX_GLASS_OPACITY);
        }
        "reduce_transparency" => settings.reduce_transparency = as_bool(id, value)?,
        "renderer" => {
            settings.renderer = match as_choice(id, value, 3)? {
                0 => RendererPreference::Auto,
                1 => RendererPreference::Gpu,
                _ => RendererPreference::Cpu,
            };
        }
        "blur" => {
            settings.blur = match as_choice(id, value, 3)? {
                0 => BlurPreference::Auto,
                1 => BlurPreference::Acrylic,
                _ => BlurPreference::None,
            };
        }
        "blur_intensity" => {
            let v = match value {
                FieldValue::Float(v) => *v,
                FieldValue::Int(v) => *v as f32,
                _ => return Err(type_error(id, "angka (Float)")),
            };
            if !v.is_finite() {
                return Err(format!("{id}: nilai harus angka berhingga"));
            }
            settings.blur_intensity = v.clamp(MIN_BLUR_INTENSITY, MAX_BLUR_INTENSITY);
        }
        "dock_position" => {
            settings.dock_position = match as_choice(id, value, 3)? {
                0 => DockPosition::Bottom,
                1 => DockPosition::Left,
                _ => DockPosition::Right,
            };
        }
        "dock_icon_size" => {
            let v = match value {
                FieldValue::Int(v) => *v,
                FieldValue::Float(v) => {
                    if !v.is_finite() {
                        return Err(format!("{id}: nilai harus angka berhingga"));
                    }
                    // Clamp before the cast so huge floats cannot wrap.
                    v.round()
                        .clamp(MIN_DOCK_ICON_SIZE as f32, MAX_DOCK_ICON_SIZE as f32)
                        as u32
                }
                _ => return Err(type_error(id, "angka bulat (Int)")),
            };
            settings.dock_icon_size = v.clamp(MIN_DOCK_ICON_SIZE, MAX_DOCK_ICON_SIZE);
        }
        "dock_magnification" => settings.dock_magnification = as_bool(id, value)?,
        "dock_auto_hide" => settings.dock_auto_hide = as_bool(id, value)?,
        "menu_bar_visible" => settings.menu_bar_visible = as_bool(id, value)?,
        "menu_bar_all_displays" => settings.menu_bar_all_displays = as_bool(id, value)?,
        "search_hotkey" => {
            let text = as_text(id, value)?;
            settings.search_hotkey = Hotkey::parse(text).ok_or_else(|| {
                format!(
                    "{id}: pintasan \"{text}\" tidak valid; perlu Ctrl/Alt/Win + satu tombol, mis. ctrl+alt+space"
                )
            })?;
        }
        "search_index_files" => settings.search_index_files = as_bool(id, value)?,
        "titlebar_enabled" => settings.titlebar_enabled = as_bool(id, value)?,
        "titlebar_allowlist" => {
            let text = as_text(id, value)?;
            // Parse everything first: one bad entry rejects the whole
            // write instead of silently dropping entries.
            let mut entries = Vec::new();
            for part in text.split(';') {
                let part = part.trim();
                if part.is_empty() {
                    continue;
                }
                match AllowlistEntry::parse_setting(part) {
                    Some(entry) => entries.push(entry),
                    None => {
                        return Err(format!(
                            "{id}: entri \"{part}\" tidak valid; bentuknya nama.exe|path|harmonize+overlay"
                        ));
                    }
                }
            }
            settings.titlebar_allowlist = entries;
        }
        "update_check" => settings.update_check = as_bool(id, value)?,
        "update_channel" => {
            settings.update_channel = match as_choice(id, value, 2)? {
                0 => Channel::Stable,
                _ => Channel::Beta,
            };
        }
        "last_update_check" => {
            let text = as_text(id, value)?;
            settings.last_update_check = text
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|v| *v >= 0)
                .ok_or_else(|| format!("{id}: harus unix timestamp >= 0"))?;
        }
        "skipped_version" => {
            let text = as_text(id, value)?.trim();
            if !text.is_empty() && crate::update::Version::parse(text).is_none() {
                return Err(format!("{id}: versi tidak valid"));
            }
            settings.skipped_version = text.to_string();
        }
        _ => return Err(format!("pengaturan tidak dikenal: {id}")),
    }
    settings.sanitize();
    Ok(())
}

/// Equality for dirty checks: like `==`, except two NaN floats count
/// as equal (an unsanitized original must not look forever dirty).
fn values_equal(a: &FieldValue, b: &FieldValue) -> bool {
    match (a, b) {
        (FieldValue::Float(x), FieldValue::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        _ => a == b,
    }
}

/// An edit session over [`Settings`]: the loaded `original` plus the
/// working `current`. The window edits `current` (directly or via
/// [`SettingsDraft::set`]), enables its save button from
/// [`SettingsDraft::is_dirty`], and on save persists `current` then
/// calls [`SettingsDraft::mark_saved`].
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsDraft {
    pub original: Settings,
    pub current: Settings,
}

impl SettingsDraft {
    pub fn new(settings: Settings) -> SettingsDraft {
        SettingsDraft {
            original: settings.clone(),
            current: settings,
        }
    }

    /// Read a field from `current`.
    pub fn get(&self, id: &str) -> Option<FieldValue> {
        get_value(&self.current, id)
    }

    /// Write a field of `current` with [`set_value`] validation.
    pub fn set(&mut self, id: &str, value: &FieldValue) -> Result<(), String> {
        set_value(&mut self.current, id, value)
    }

    /// Ids whose value differs from `original`, in [`FIELDS`] order.
    /// Covers every field, including unsupported ones and the
    /// allowlist, so external changes are never missed.
    pub fn changed_fields(&self) -> Vec<&'static str> {
        FIELDS
            .iter()
            .filter(|field| {
                match (
                    get_value(&self.original, field.id),
                    get_value(&self.current, field.id),
                ) {
                    (Some(before), Some(after)) => !values_equal(&before, &after),
                    // get_value covers every descriptor id; treat a
                    // surprise mismatch as changed rather than hiding it.
                    _ => true,
                }
            })
            .map(|field| field.id)
            .collect()
    }

    pub fn is_dirty(&self) -> bool {
        !self.changed_fields().is_empty()
    }

    /// Discard edits: `current` back to `original`.
    pub fn reset(&mut self) {
        self.current = self.original.clone();
    }

    /// Accept `current` as the new baseline (after persisting it).
    pub fn mark_saved(&mut self) {
        self.original = self.current.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `Settings` field name, in struct order. If a field is
    /// added to `Settings`, this list and `FIELDS` must both grow —
    /// that is the point of the test.
    const ALL_SETTINGS_FIELDS: &[&str] = &[
        "locale",
        "appearance",
        "glass_opacity",
        "reduce_transparency",
        "renderer",
        "blur",
        "blur_intensity",
        "dock_position",
        "dock_icon_size",
        "dock_magnification",
        "dock_auto_hide",
        "menu_bar_visible",
        "menu_bar_all_displays",
        "search_hotkey",
        "search_index_files",
        "titlebar_enabled",
        "titlebar_allowlist",
        "update_check",
        "update_channel",
        "last_update_check",
        "skipped_version",
    ];

    #[test]
    fn every_settings_field_exactly_once() {
        assert_eq!(FIELDS.len(), ALL_SETTINGS_FIELDS.len());
        for id in ALL_SETTINGS_FIELDS {
            let count = FIELDS.iter().filter(|field| field.id == *id).count();
            assert_eq!(count, 1, "{id} harus muncul tepat sekali");
            assert!(descriptor(id).is_some(), "{id}");
        }
        // No descriptor invents a field that Settings does not have.
        for field in FIELDS {
            assert!(ALL_SETTINGS_FIELDS.contains(&field.id), "{}", field.id);
        }
        assert!(descriptor("tidak_ada").is_none());
    }

    #[test]
    fn descriptors_are_well_formed() {
        for field in FIELDS {
            assert!(GROUPS.contains(&field.group), "{} group", field.id);
            assert!(
                field.label_key.starts_with("settings."),
                "{} label",
                field.id
            );
            assert_eq!(
                field.supported,
                field.unsupported_reason_key.is_none(),
                "{}: supported dan reason key harus konsisten",
                field.id
            );
            match field.kind {
                FieldKind::Choice { options } => {
                    assert!(options.len() >= 2, "{} options", field.id);
                    for option in options {
                        assert!(option.starts_with("settings."), "{option}");
                    }
                }
                FieldKind::Slider {
                    min,
                    max,
                    step,
                    integer,
                } => {
                    assert!(min < max && step > 0.0, "{} slider", field.id);
                    if integer {
                        assert_eq!(step, 1.0, "{} step", field.id);
                    }
                }
                FieldKind::Toggle | FieldKind::Text => {}
            }
        }
    }

    #[test]
    fn every_ui_i18n_key_resolves_in_both_locales() {
        // Label/group/option/reason keys must exist in id AND en:
        // t() falls back to the key itself when missing, so a key
        // coming back unchanged means a missing translation.
        let mut keys: Vec<&str> = GROUPS.to_vec();
        for field in FIELDS {
            keys.push(field.label_key);
            if let FieldKind::Choice { options } = field.kind {
                keys.extend_from_slice(options);
            }
            if let Some(reason) = field.unsupported_reason_key {
                keys.push(reason);
            }
        }
        for key in keys {
            for locale in [Locale::Id, Locale::En] {
                assert_ne!(
                    crate::i18n::t(locale, key),
                    key,
                    "{key} missing for {locale:?}"
                );
            }
        }
    }

    #[test]
    fn slider_bounds_match_settings_constants() {
        let glass = descriptor("glass_opacity").unwrap();
        assert_eq!(
            glass.kind,
            FieldKind::Slider {
                min: MIN_GLASS_OPACITY,
                max: MAX_GLASS_OPACITY,
                step: 0.01,
                integer: false,
            }
        );
        let blur = descriptor("blur_intensity").unwrap();
        assert_eq!(
            blur.kind,
            FieldKind::Slider {
                min: MIN_BLUR_INTENSITY,
                max: MAX_BLUR_INTENSITY,
                step: 0.01,
                integer: false,
            }
        );
        // Phase 9 fields are enabled, in the appearance group.
        for id in ["renderer", "blur", "blur_intensity"] {
            let field = descriptor(id).unwrap();
            assert!(field.supported, "{id}");
            assert_eq!(field.group, "settings.group.appearance", "{id}");
        }
        let icon = descriptor("dock_icon_size").unwrap();
        assert_eq!(
            icon.kind,
            FieldKind::Slider {
                min: MIN_DOCK_ICON_SIZE as f32,
                max: MAX_DOCK_ICON_SIZE as f32,
                step: 1.0,
                integer: true,
            }
        );
    }

    #[test]
    fn unsupported_fields_are_the_unimplemented_ones() {
        let unsupported: Vec<&str> = FIELDS
            .iter()
            .filter(|field| !field.supported)
            .map(|field| field.id)
            .collect();
        assert_eq!(
            unsupported,
            [
                "dock_position",
                "dock_auto_hide",
                "menu_bar_all_displays",
                "titlebar_allowlist",
                "update_check",
                "last_update_check",
                "skipped_version",
            ]
        );
        for field in FIELDS.iter().filter(|field| !field.supported) {
            let reason = field.unsupported_reason_key.unwrap();
            assert!(reason.starts_with("settings.unsupported."), "{reason}");
        }
    }

    #[test]
    fn get_set_round_trip_identity_for_every_field() {
        let original = Settings {
            titlebar_allowlist: vec![AllowlistEntry::new(
                "notepad.exe",
                Some("C:/Windows/notepad.exe"),
                true,
                false,
            )],
            ..Settings::default()
        };
        for field in FIELDS {
            let value = get_value(&original, field.id).unwrap();
            let mut copy = original.clone();
            set_value(&mut copy, field.id, &value).unwrap();
            assert_eq!(copy, original, "{}", field.id);
            assert_eq!(get_value(&copy, field.id), Some(value), "{}", field.id);
        }
    }

    #[test]
    fn get_set_round_trip_new_values() {
        // One non-default value per field; get must return it back
        // (canonicalised where applicable).
        let cases: &[(&str, FieldValue)] = &[
            ("locale", FieldValue::Choice(1)),
            ("appearance", FieldValue::Choice(2)),
            ("glass_opacity", FieldValue::Float(0.5)),
            ("reduce_transparency", FieldValue::Bool(true)),
            ("renderer", FieldValue::Choice(2)),
            ("blur", FieldValue::Choice(1)),
            ("blur_intensity", FieldValue::Float(0.25)),
            ("dock_position", FieldValue::Choice(1)),
            ("dock_icon_size", FieldValue::Int(64)),
            ("dock_magnification", FieldValue::Bool(false)),
            ("dock_auto_hide", FieldValue::Bool(true)),
            ("menu_bar_visible", FieldValue::Bool(false)),
            ("menu_bar_all_displays", FieldValue::Bool(true)),
            (
                "search_hotkey",
                FieldValue::Text("ctrl+shift+k".to_string()),
            ),
            ("search_index_files", FieldValue::Bool(false)),
            ("titlebar_enabled", FieldValue::Bool(true)),
            (
                "titlebar_allowlist",
                FieldValue::Text("notepad.exe||harmonize+overlay".to_string()),
            ),
            ("update_check", FieldValue::Bool(true)),
            ("update_channel", FieldValue::Choice(1)),
            (
                "last_update_check",
                FieldValue::Text("1700000000".to_string()),
            ),
            ("skipped_version", FieldValue::Text("0.8.1".to_string())),
        ];
        assert_eq!(cases.len(), FIELDS.len());
        let mut settings = Settings::default();
        for (id, value) in cases {
            set_value(&mut settings, id, value).unwrap();
            assert_eq!(get_value(&settings, id).as_ref(), Some(value), "{id}");
        }
        // Spot-check the underlying typed values landed.
        assert_eq!(settings.locale, Locale::En);
        assert_eq!(settings.appearance, Appearance::System);
        assert_eq!(settings.renderer, RendererPreference::Cpu);
        assert_eq!(settings.blur, BlurPreference::Acrylic);
        assert_eq!(settings.blur_intensity, 0.25);
        assert_eq!(settings.dock_position, DockPosition::Left);
        assert_eq!(
            settings.search_hotkey,
            Hotkey::parse("ctrl+shift+k").unwrap()
        );
        assert_eq!(settings.titlebar_allowlist.len(), 1);
    }

    #[test]
    fn choice_indices_cover_every_variant() {
        let mut settings = Settings::default();
        for (index, locale) in [Locale::Id, Locale::En].into_iter().enumerate() {
            set_value(&mut settings, "locale", &FieldValue::Choice(index)).unwrap();
            assert_eq!(settings.locale, locale);
        }
        for (index, appearance) in [Appearance::Light, Appearance::Dark, Appearance::System]
            .into_iter()
            .enumerate()
        {
            set_value(&mut settings, "appearance", &FieldValue::Choice(index)).unwrap();
            assert_eq!(settings.appearance, appearance);
        }
        for (index, renderer) in [
            RendererPreference::Auto,
            RendererPreference::Gpu,
            RendererPreference::Cpu,
        ]
        .into_iter()
        .enumerate()
        {
            set_value(&mut settings, "renderer", &FieldValue::Choice(index)).unwrap();
            assert_eq!(settings.renderer, renderer);
        }
        for (index, blur) in [
            BlurPreference::Auto,
            BlurPreference::Acrylic,
            BlurPreference::None,
        ]
        .into_iter()
        .enumerate()
        {
            set_value(&mut settings, "blur", &FieldValue::Choice(index)).unwrap();
            assert_eq!(settings.blur, blur);
        }
        for (index, position) in [
            DockPosition::Bottom,
            DockPosition::Left,
            DockPosition::Right,
        ]
        .into_iter()
        .enumerate()
        {
            set_value(&mut settings, "dock_position", &FieldValue::Choice(index)).unwrap();
            assert_eq!(settings.dock_position, position);
        }
    }

    #[test]
    fn sliders_clamp_instead_of_erroring() {
        let mut settings = Settings::default();
        set_value(&mut settings, "glass_opacity", &FieldValue::Float(5.0)).unwrap();
        assert_eq!(settings.glass_opacity, MAX_GLASS_OPACITY);
        set_value(&mut settings, "glass_opacity", &FieldValue::Float(0.0)).unwrap();
        assert_eq!(settings.glass_opacity, MIN_GLASS_OPACITY);
        // Int is accepted for the float slider.
        set_value(&mut settings, "glass_opacity", &FieldValue::Int(1)).unwrap();
        assert_eq!(settings.glass_opacity, 1.0);

        set_value(&mut settings, "blur_intensity", &FieldValue::Float(5.0)).unwrap();
        assert_eq!(settings.blur_intensity, MAX_BLUR_INTENSITY);
        set_value(&mut settings, "blur_intensity", &FieldValue::Float(-1.0)).unwrap();
        assert_eq!(settings.blur_intensity, MIN_BLUR_INTENSITY);
        set_value(&mut settings, "blur_intensity", &FieldValue::Int(1)).unwrap();
        assert_eq!(settings.blur_intensity, 1.0);

        set_value(&mut settings, "dock_icon_size", &FieldValue::Int(0)).unwrap();
        assert_eq!(settings.dock_icon_size, MIN_DOCK_ICON_SIZE);
        set_value(&mut settings, "dock_icon_size", &FieldValue::Int(10_000)).unwrap();
        assert_eq!(settings.dock_icon_size, MAX_DOCK_ICON_SIZE);
        // Float is accepted for the integer slider, rounded + clamped.
        set_value(&mut settings, "dock_icon_size", &FieldValue::Float(63.6)).unwrap();
        assert_eq!(settings.dock_icon_size, 64);
        set_value(&mut settings, "dock_icon_size", &FieldValue::Float(1.0e9)).unwrap();
        assert_eq!(settings.dock_icon_size, MAX_DOCK_ICON_SIZE);
    }

    #[test]
    fn invalid_writes_are_rejected_and_change_nothing() {
        let original = Settings::default();
        let bad: &[(&str, FieldValue)] = &[
            ("tidak_ada", FieldValue::Bool(true)),
            ("locale", FieldValue::Choice(2)),
            ("appearance", FieldValue::Choice(3)),
            ("renderer", FieldValue::Choice(3)),
            ("blur", FieldValue::Choice(3)),
            ("renderer", FieldValue::Bool(true)),
            ("blur_intensity", FieldValue::Float(f32::NAN)),
            ("blur_intensity", FieldValue::Text("kuat".to_string())),
            ("dock_position", FieldValue::Choice(99)),
            ("locale", FieldValue::Bool(true)),
            ("reduce_transparency", FieldValue::Int(1)),
            ("glass_opacity", FieldValue::Float(f32::NAN)),
            ("glass_opacity", FieldValue::Float(f32::INFINITY)),
            ("glass_opacity", FieldValue::Text("tebal".to_string())),
            ("dock_icon_size", FieldValue::Float(f32::NAN)),
            ("dock_icon_size", FieldValue::Bool(true)),
            ("search_hotkey", FieldValue::Text("shift+k".to_string())),
            ("search_hotkey", FieldValue::Text("banana".to_string())),
            ("search_hotkey", FieldValue::Text(String::new())),
            ("search_hotkey", FieldValue::Choice(0)),
            ("titlebar_allowlist", FieldValue::Text("bogus".to_string())),
            (
                "titlebar_allowlist",
                FieldValue::Text("notepad.exe; bogus".to_string()),
            ),
        ];
        for (id, value) in bad {
            let mut settings = original.clone();
            assert!(
                set_value(&mut settings, id, value).is_err(),
                "{id} {value:?}"
            );
            assert_eq!(settings, original, "{id} berubah padahal ditolak");
        }
        assert_eq!(get_value(&original, "tidak_ada"), None);
    }

    #[test]
    fn hotkey_text_is_canonicalised() {
        let mut settings = Settings::default();
        set_value(
            &mut settings,
            "search_hotkey",
            &FieldValue::Text("Control + Alt + Spasi".to_string()),
        )
        .unwrap();
        assert_eq!(
            get_value(&settings, "search_hotkey"),
            Some(FieldValue::Text("ctrl+alt+space".to_string()))
        );
    }

    #[test]
    fn allowlist_text_empty_means_no_entries() {
        let mut settings = Settings {
            titlebar_allowlist: vec![AllowlistEntry::new("calc.exe", None, true, true)],
            ..Settings::default()
        };
        set_value(
            &mut settings,
            "titlebar_allowlist",
            &FieldValue::Text("  ".to_string()),
        )
        .unwrap();
        assert!(settings.titlebar_allowlist.is_empty());
        assert_eq!(
            get_value(&settings, "titlebar_allowlist"),
            Some(FieldValue::Text(String::new()))
        );
    }

    #[test]
    fn set_value_sanitizes_afterwards() {
        // A pre-existing invalid value elsewhere is repaired by any
        // successful write.
        let mut settings = Settings {
            dock_icon_size: 500,
            glass_opacity: f32::NAN,
            ..Settings::default()
        };
        set_value(
            &mut settings,
            "dock_magnification",
            &FieldValue::Bool(false),
        )
        .unwrap();
        assert_eq!(settings.dock_icon_size, MAX_DOCK_ICON_SIZE);
        assert!(settings.validate().is_ok());
    }

    #[test]
    fn draft_dirty_tracking() {
        let mut draft = SettingsDraft::new(Settings::default());
        assert!(!draft.is_dirty());
        assert!(draft.changed_fields().is_empty());

        draft.set("dock_icon_size", &FieldValue::Int(64)).unwrap();
        draft.set("locale", &FieldValue::Choice(1)).unwrap();
        assert!(draft.is_dirty());
        // FIELDS order, not edit order.
        assert_eq!(draft.changed_fields(), ["locale", "dock_icon_size"]);
        assert_eq!(draft.get("dock_icon_size"), Some(FieldValue::Int(64)));

        // Editing back to the original value clears the dirtiness.
        draft.set("locale", &FieldValue::Choice(0)).unwrap();
        assert_eq!(draft.changed_fields(), ["dock_icon_size"]);

        // A rejected edit does not dirty the draft further.
        assert!(draft
            .set("search_hotkey", &FieldValue::Text("shift+k".to_string()))
            .is_err());
        assert_eq!(draft.changed_fields(), ["dock_icon_size"]);

        draft.reset();
        assert!(!draft.is_dirty());
        assert_eq!(draft.current, Settings::default());

        draft
            .set("titlebar_enabled", &FieldValue::Bool(true))
            .unwrap();
        assert!(draft.is_dirty());
        draft.mark_saved();
        assert!(!draft.is_dirty());
        assert!(draft.original.titlebar_enabled);
    }

    #[test]
    fn draft_sees_allowlist_and_unsupported_changes() {
        let mut draft = SettingsDraft::new(Settings::default());
        draft.set("dock_position", &FieldValue::Choice(2)).unwrap();
        draft.current.titlebar_allowlist = vec![AllowlistEntry::new("calc.exe", None, true, true)];
        assert_eq!(
            draft.changed_fields(),
            ["dock_position", "titlebar_allowlist"]
        );
    }
}
