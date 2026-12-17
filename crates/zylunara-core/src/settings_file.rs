//! Settings persistence model: a small, hand-editable TOML subset.
//!
//! Core never touches the file system. This module only converts
//! `Settings` to/from text; the platform layer decides where the file
//! lives (`%APPDATA%\Zylunara\settings.toml` on Windows) and writes it
//! atomically.
//!
//! The parser is deliberately lenient because the file is meant to be
//! edited by hand: unknown keys, malformed lines, and bad values are
//! collected as warnings and the affected setting keeps its default,
//! instead of the shell refusing to start. It understands flat
//! `key = value` lines with string / boolean / integer / float values,
//! `#` comments, and ignores `[section]` headers (keys stay flat).
//! Nothing here panics on hostile input.

use crate::allowlist::AllowlistEntry;
use crate::dock::DockPosition;
use crate::hotkey::Hotkey;
use crate::i18n::Locale;
use crate::render::{BlurPreference, RendererPreference};
use crate::settings::{Appearance, Settings};
use crate::update::Channel;

impl Appearance {
    pub fn as_str(self) -> &'static str {
        match self {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
            Appearance::System => "system",
        }
    }

    pub fn parse(value: &str) -> Option<Appearance> {
        match value.trim().to_ascii_lowercase().as_str() {
            "light" | "terang" => Some(Appearance::Light),
            "dark" | "gelap" => Some(Appearance::Dark),
            "system" | "sistem" => Some(Appearance::System),
            _ => None,
        }
    }

    /// Flip to the opposite explicit appearance, resolving `System`
    /// against the OS preference first. Used by the theme toggle.
    pub fn toggled(self, os_prefers_dark: bool) -> Appearance {
        match self.resolved(os_prefers_dark) {
            Appearance::Light => Appearance::Dark,
            _ => Appearance::Light,
        }
    }
}

impl DockPosition {
    pub fn as_str(self) -> &'static str {
        match self {
            DockPosition::Bottom => "bottom",
            DockPosition::Left => "left",
            DockPosition::Right => "right",
        }
    }

    pub fn parse(value: &str) -> Option<DockPosition> {
        match value.trim().to_ascii_lowercase().as_str() {
            "bottom" | "bawah" => Some(DockPosition::Bottom),
            "left" | "kiri" => Some(DockPosition::Left),
            "right" | "kanan" => Some(DockPosition::Right),
            _ => None,
        }
    }
}

/// Serialize settings as the TOML subset `parse_settings_toml` reads.
/// The header tells a human editor what the file is; every key is
/// written explicitly so the file doubles as documentation of what
/// can be changed.
/// Percent-encode one dock pin id for the `;`-joined settings
/// value: `%` first (so decoding is unambiguous), then the
/// separator `;` and the string quote `"`. Backslashes and spaces
/// (Windows paths) pass through raw; the parser does no escape
/// processing inside quoted strings.
fn encode_dock_pin(pin: &str) -> String {
    pin.replace('%', "%25")
        .replace(';', "%3B")
        .replace('"', "%22")
}

/// Inverse of [`encode_dock_pin`]; hex digits are case-insensitive
/// and unknown `%` sequences pass through untouched (hand edits).
fn decode_dock_pin(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = String::with_capacity(value.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let decoded = match (
                (bytes[i + 1] as char).to_ascii_uppercase(),
                (bytes[i + 2] as char).to_ascii_uppercase(),
            ) {
                ('3', 'B') => Some(';'),
                ('2', '2') => Some('"'),
                ('2', '5') => Some('%'),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += 3;
                continue;
            }
        }
        // Copy one whole UTF-8 char, never a lone byte.
        let ch_len = value[i..].chars().next().map_or(1, |c| c.len_utf8());
        out.push_str(&value[i..i + ch_len]);
        i += ch_len;
    }
    out
}

pub fn settings_to_toml(settings: &Settings) -> String {
    let allowlist = settings
        .titlebar_allowlist
        .iter()
        .map(|entry| entry.to_setting())
        .collect::<Vec<_>>()
        .join("; ");
    let mut text = format!(
        "# Pengaturan Zylunara — boleh diedit tangan.\n\
         # Nilai yang rusak diabaikan (kembali ke bawaan), shell tetap jalan.\n\
         \n\
         # Versi skema pengaturan; jangan diubah tangan (dipakai migrasi)\n\
         settings_version = {settings_version}\n\
         # Bahasa antarmuka: \"id\" atau \"en\"\n\
         locale = \"{locale}\"\n\
         # Tampilan: \"light\", \"dark\", atau \"system\" (ikut Windows)\n\
         appearance = \"{appearance}\"\n\
         # Kepekatan kaca 0.15..=1.0\n\
         glass_opacity = {opacity:.2}\n\
         reduce_transparency = {reduce}\n\
         # Renderer (Fase 9): \"auto\", \"gpu\", atau \"cpu\". \"auto\" jatuh\n\
         # ke cpu kalau probe GPU gagal / sesi remote / kurangi transparansi.\n\
         renderer = \"{renderer}\"\n\
         # Blur latar akrilik bar+panel (Dock tidak pernah): \"auto\",\n\
         # \"acrylic\", atau \"none\". Perlu renderer GPU + transparansi\n\
         # Windows nyala; reduce_transparency selalu menang.\n\
         backdrop = \"{backdrop}\"\n\
         # Kekuatan blur 0.0..=1.0\n\
         blur_intensity = {blur_intensity:.2}\n\
         # Posisi Dock: \"bottom\", \"left\", \"right\" (2b: bottom yang digambar)\n\
         dock_position = \"{position}\"\n\
         # Ukuran ikon Dock 24..=96\n\
         dock_icon_size = {icon_size}\n\
         dock_magnification = {magnification}\n\
         # true = pin Dock masih pilihan otomatis shell, false = pilihan lu\n\
         dock_pins_auto = {dock_pins_auto}\n\
         dock_auto_hide = {auto_hide}\n\
         menu_bar_visible = {bar_visible}\n\
         menu_bar_all_displays = {bar_all}\n\
         # Shortcut pencarian cepat, mis. \"ctrl+alt+space\" (wajib ada modifier)\n\
         search_hotkey = \"{hotkey}\"\n\
         # Indeks berkas folder umum buat pencarian (di memori aja, nggak dikirim ke mana-mana)\n\
         search_index_files = {index_files}\n\
         # Title bar aplikasi lain (Fase 6): bawaan MATI. Nyalakan hanya\n\
         # untuk aplikasi yang lu izinkan satu-satu di allowlist.\n\
         # Format entri: nama.exe|path/pakai/garis-miring|harmonize+overlay\n\
         # dipisah titik koma. Game/anticheat/aplikasi admin/fullscreen\n\
         # tidak pernah disentuh, apa pun isi allowlist-nya.\n\
         titlebar_enabled = {titlebar_enabled}\n\
         titlebar_allowlist = \"{allowlist}\"\n\
         # Pembaruan (Fase 8): cek otomatis bawaan MATI (opt-in).\n\
         # Kalau dinyalakan: ambil manifest bertanda tangan maks\n\
         # sekali sehari, tanpa telemetri, tidak pernah pasang\n\
         # otomatis. Kanal: \"stable\" atau \"beta\".\n\
         update_check = {update_check}\n\
         update_channel = \"{update_channel}\"\n\
         last_update_check = {last_update_check}\n\
         skipped_version = \"{skipped_version}\"\n",
        settings_version = settings.settings_version,
        locale = settings.locale.tag(),
        appearance = settings.appearance.as_str(),
        opacity = settings.glass_opacity,
        reduce = settings.reduce_transparency,
        renderer = settings.renderer.as_str(),
        backdrop = settings.blur.as_str(),
        blur_intensity = settings.blur_intensity,
        position = settings.dock_position.as_str(),
        icon_size = settings.dock_icon_size,
        magnification = settings.dock_magnification,
        dock_pins_auto = settings.dock_pins_auto,
        auto_hide = settings.dock_auto_hide,
        bar_visible = settings.menu_bar_visible,
        bar_all = settings.menu_bar_all_displays,
        hotkey = settings.search_hotkey,
        index_files = settings.search_index_files,
        titlebar_enabled = settings.titlebar_enabled,
        allowlist = allowlist,
        update_check = settings.update_check,
        update_channel = settings.update_channel.as_str(),
        last_update_check = settings.last_update_check,
        skipped_version = settings.skipped_version,
    );
    // dock_pins is only written once the user has customized the
    // Dock: absent key = None (shell picks defaults), present but
    // empty = Some([]) (user unpinned everything on purpose).
    if let Some(pins) = &settings.dock_pins {
        let joined = pins
            .iter()
            .map(|pin| encode_dock_pin(pin))
            .collect::<Vec<_>>()
            .join(";");
        text.push_str(&format!(
            "# Pin Dock pilihan lu, urutan tampil; dipisah titik koma\n\
             dock_pins = \"{joined}\"\n"
        ));
    }
    text
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedSettings {
    pub settings: Settings,
    /// Human-readable problems, one per bad line/key. Empty = clean.
    pub warnings: Vec<String>,
    /// True when a pre-0.20.0 file (no `settings_version`, or a
    /// version below 2) was migrated on load: dark appearance
    /// became `system`, auto-selected Dock pins were cleared so
    /// the improved default selection re-runs, and
    /// `settings_version` was stamped 2. The caller should save
    /// the settings back so the migration runs exactly once.
    pub migrated: bool,
}

fn strip_comment(line: &str) -> &str {
    // A `#` inside a quoted string is not a comment.
    let mut in_string = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' => in_string = !in_string,
            '#' if !in_string => return line[..i].trim_end(),
            _ => {}
        }
    }
    line.trim_end()
}

fn parse_string(value: &str) -> Option<String> {
    let value = value.trim();
    let inner = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))?;
    Some(inner.to_string())
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "ya" => Some(true),
        "false" | "tidak" => Some(false),
        _ => None,
    }
}

/// Parse the TOML subset. Always succeeds: start from defaults, apply
/// every recognizable `key = value`, warn about the rest, then
/// `sanitize()` so out-of-range numbers are repaired, not fatal.
pub fn parse_settings_toml(input: &str) -> ParsedSettings {
    let mut settings = Settings::default();
    let mut warnings = Vec::new();
    // Schema version actually present in the file; `None` means a
    // pre-0.20.0 file (or no file content at all).
    let mut seen_version: Option<u32> = None;

    for (index, raw_line) in input.lines().enumerate() {
        let line_no = index + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() || (line.starts_with('[') && line.ends_with(']')) {
            continue; // blank, comment, or section header (keys stay flat)
        }
        let Some((key, value)) = line.split_once('=') else {
            warnings.push(format!("baris {line_no}: bukan key = value, diabaikan"));
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();

        macro_rules! bad {
            () => {{
                // Strip control chars: a hostile settings file must
                // not inject terminal escapes into logs (audit L5).
                let shown: String = value.chars().filter(|c| !c.is_control()).take(64).collect();
                warnings.push(format!(
                    "baris {line_no}: nilai {key} tidak dikenal ({shown}), pakai bawaan"
                ))
            }};
        }

        match key.as_str() {
            "settings_version" => match value.parse::<u32>() {
                Ok(v) => {
                    settings.settings_version = v;
                    seen_version = Some(v);
                }
                Err(_) => bad!(),
            },
            "locale" => match parse_string(value) {
                Some(tag) if matches!(tag.to_ascii_lowercase().as_str(), "id" | "en" | "in") => {
                    settings.locale = Locale::parse(&tag);
                }
                _ => bad!(),
            },
            "appearance" => match parse_string(value).and_then(|v| Appearance::parse(&v)) {
                Some(appearance) => settings.appearance = appearance,
                None => bad!(),
            },
            "glass_opacity" => match value.parse::<f32>() {
                Ok(v) if v.is_finite() => settings.glass_opacity = v,
                _ => bad!(),
            },
            "reduce_transparency" => match parse_bool(value) {
                Some(v) => settings.reduce_transparency = v,
                None => bad!(),
            },
            "renderer" => match parse_string(value).and_then(|v| RendererPreference::parse(&v)) {
                Some(renderer) => settings.renderer = renderer,
                None => bad!(),
            },
            // Canonical key is `backdrop`; `blur` (the Settings field
            // name) is accepted as a hand-editing alias.
            "backdrop" | "blur" => {
                match parse_string(value).and_then(|v| BlurPreference::parse(&v)) {
                    Some(blur) => settings.blur = blur,
                    None => bad!(),
                }
            }
            "blur_intensity" => match value.parse::<f32>() {
                Ok(v) if v.is_finite() => settings.blur_intensity = v,
                _ => bad!(),
            },
            "dock_position" => match parse_string(value).and_then(|v| DockPosition::parse(&v)) {
                Some(position) => settings.dock_position = position,
                None => bad!(),
            },
            "dock_icon_size" => match value.parse::<u32>() {
                Ok(v) => settings.dock_icon_size = v,
                Err(_) => bad!(),
            },
            "dock_magnification" => match parse_bool(value) {
                Some(v) => settings.dock_magnification = v,
                None => bad!(),
            },
            "dock_pins_auto" => match parse_bool(value) {
                Some(v) => settings.dock_pins_auto = v,
                None => bad!(),
            },
            "dock_auto_hide" => match parse_bool(value) {
                Some(v) => settings.dock_auto_hide = v,
                None => bad!(),
            },
            "menu_bar_visible" => match parse_bool(value) {
                Some(v) => settings.menu_bar_visible = v,
                None => bad!(),
            },
            "menu_bar_all_displays" => match parse_bool(value) {
                Some(v) => settings.menu_bar_all_displays = v,
                None => bad!(),
            },
            "search_hotkey" => match parse_string(value).and_then(|v| Hotkey::parse(&v)) {
                Some(hotkey) => settings.search_hotkey = hotkey,
                None => bad!(),
            },
            "search_index_files" => match parse_bool(value) {
                Some(v) => settings.search_index_files = v,
                None => bad!(),
            },
            "titlebar_enabled" => match parse_bool(value) {
                Some(v) => settings.titlebar_enabled = v,
                None => bad!(),
            },
            "titlebar_allowlist" => match parse_string(value) {
                Some(list) => {
                    let mut entries = Vec::new();
                    for part in list.split(';') {
                        let part = part.trim();
                        if part.is_empty() {
                            continue;
                        }
                        match AllowlistEntry::parse_setting(part) {
                            Some(entry) => entries.push(entry),
                            None => warnings.push(format!(
                                "baris {line_no}: entri titlebar_allowlist tidak dikenal ({part}), diabaikan"
                            )),
                        }
                    }
                    settings.titlebar_allowlist = entries;
                }
                None => bad!(),
            },
            "update_check" => match parse_bool(value) {
                Some(v) => settings.update_check = v,
                None => bad!(),
            },
            "update_channel" => match parse_string(value).and_then(|v| Channel::parse(&v)) {
                Some(c) => settings.update_channel = c,
                None => bad!(),
            },
            "last_update_check" => match value.parse::<i64>() {
                Ok(v) if v >= 0 => settings.last_update_check = v,
                _ => bad!(),
            },
            "dock_pins" => match parse_string(value) {
                Some(list) => {
                    settings.dock_pins = Some(if list.is_empty() {
                        Vec::new()
                    } else {
                        list.split(';').map(decode_dock_pin).collect()
                    });
                }
                None => bad!(),
            },
            "skipped_version" => match parse_string(value) {
                Some(v) if v.is_empty() || crate::update::Version::parse(&v).is_some() => {
                    settings.skipped_version = v
                }
                _ => bad!(),
            },
            _ => warnings.push(format!(
                "baris {line_no}: kunci {key} tidak dikenal, diabaikan"
            )),
        }
    }

    // 0.20.0 migration (schema v1 -> v2), exactly once: files
    // written before 0.20.0 forced a dark shell and persisted
    // auto-selected Dock pins that the improved default
    // selection should re-pick. An explicit light appearance is
    // a real choice and stays; pins the user customized by hand
    // (`dock_pins_auto = false`) are never cleared.
    let migrated = seen_version.is_none_or(|v| v < 2);
    if migrated {
        if settings.appearance == Appearance::Dark {
            settings.appearance = Appearance::System;
        }
        if settings.dock_pins.as_ref().is_some_and(|p| !p.is_empty()) && settings.dock_pins_auto {
            settings.dock_pins = None;
        }
        settings.settings_version = 2;
    }

    if settings.sanitize() {
        warnings.push("sebagian nilai di luar rentang, sudah diperbaiki".to_string());
    }
    ParsedSettings {
        settings,
        warnings,
        migrated,
    }
}

/// Merge-on-write (Phase 7 audit M1): start from the settings
/// currently on disk and apply only the fields this writer
/// actually changed, so a shell theme toggle cannot clobber a
/// field the Settings app just saved (and vice versa). Unknown
/// field names are ignored; callers pass exact `Settings` field
/// names.
/// Field names that differ between `original` and `current`
/// (the Settings app draft diff for merge-on-write, audit M1).
pub fn changed_fields(original: &Settings, current: &Settings) -> Vec<&'static str> {
    let mut fields = Vec::new();
    macro_rules! check {
        ($name:literal, $field:ident) => {
            if original.$field != current.$field {
                fields.push($name);
            }
        };
    }
    check!("settings_version", settings_version);
    check!("locale", locale);
    check!("appearance", appearance);
    check!("glass_opacity", glass_opacity);
    check!("reduce_transparency", reduce_transparency);
    check!("renderer", renderer);
    // Field name, not the settings.toml key (`backdrop`); merge
    // accepts both spellings.
    check!("blur", blur);
    check!("blur_intensity", blur_intensity);
    check!("dock_position", dock_position);
    check!("dock_icon_size", dock_icon_size);
    check!("dock_magnification", dock_magnification);
    check!("dock_auto_hide", dock_auto_hide);
    check!("dock_pins", dock_pins);
    check!("dock_pins_auto", dock_pins_auto);
    check!("menu_bar_visible", menu_bar_visible);
    check!("menu_bar_all_displays", menu_bar_all_displays);
    check!("search_hotkey", search_hotkey);
    check!("search_index_files", search_index_files);
    check!("titlebar_enabled", titlebar_enabled);
    check!("titlebar_allowlist", titlebar_allowlist);
    check!("update_check", update_check);
    check!("update_channel", update_channel);
    check!("last_update_check", last_update_check);
    check!("skipped_version", skipped_version);
    fields
}

pub fn merge_for_save(mut disk: Settings, ours: &Settings, changed_fields: &[&str]) -> Settings {
    for field in changed_fields {
        match *field {
            "settings_version" => disk.settings_version = ours.settings_version,
            "locale" => disk.locale = ours.locale,
            "appearance" => disk.appearance = ours.appearance,
            "glass_opacity" => disk.glass_opacity = ours.glass_opacity,
            "reduce_transparency" => disk.reduce_transparency = ours.reduce_transparency,
            "renderer" => disk.renderer = ours.renderer,
            "blur" | "backdrop" => disk.blur = ours.blur,
            "blur_intensity" => disk.blur_intensity = ours.blur_intensity,
            "dock_position" => disk.dock_position = ours.dock_position,
            "dock_icon_size" => disk.dock_icon_size = ours.dock_icon_size,
            "dock_magnification" => disk.dock_magnification = ours.dock_magnification,
            "dock_auto_hide" => disk.dock_auto_hide = ours.dock_auto_hide,
            // Includes the reset case: `ours.dock_pins == None`
            // overwrites the disk pins, so the serialized file
            // drops the `dock_pins` line entirely and the Dock
            // falls back to defaults on next load.
            "dock_pins" => disk.dock_pins = ours.dock_pins.clone(),
            "dock_pins_auto" => disk.dock_pins_auto = ours.dock_pins_auto,
            "menu_bar_visible" => disk.menu_bar_visible = ours.menu_bar_visible,
            "menu_bar_all_displays" => disk.menu_bar_all_displays = ours.menu_bar_all_displays,
            "search_hotkey" => disk.search_hotkey = ours.search_hotkey,
            "search_index_files" => disk.search_index_files = ours.search_index_files,
            "titlebar_enabled" => disk.titlebar_enabled = ours.titlebar_enabled,
            "titlebar_allowlist" => disk.titlebar_allowlist = ours.titlebar_allowlist.clone(),
            "update_check" => disk.update_check = ours.update_check,
            "update_channel" => disk.update_channel = ours.update_channel,
            "last_update_check" => disk.last_update_check = ours.last_update_check,
            "skipped_version" => disk.skipped_version = ours.skipped_version.clone(),
            _ => {}
        }
    }
    disk.sanitize();
    disk
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_preserves_everything() {
        let original = Settings {
            settings_version: 2,
            locale: Locale::En,
            appearance: Appearance::Light,
            glass_opacity: 0.85,
            reduce_transparency: true,
            renderer: RendererPreference::Gpu,
            blur: BlurPreference::Acrylic,
            blur_intensity: 0.35,
            dock_position: DockPosition::Left,
            dock_icon_size: 64,
            dock_magnification: false,
            dock_pins: Some(vec![
                "app.explorer".to_string(),
                "app.lnk:C:\\Users\\Mason\\Start Menu\\Foo Bar.lnk".to_string(),
            ]),
            dock_pins_auto: false,
            dock_auto_hide: true,
            menu_bar_visible: false,
            menu_bar_all_displays: true,
            search_hotkey: Hotkey::parse("ctrl+shift+k").unwrap(),
            search_index_files: false,
            titlebar_enabled: true,
            titlebar_allowlist: vec![
                AllowlistEntry::new(
                    "notepad.exe",
                    Some("C:\\Windows\\System32\\notepad.exe"),
                    true,
                    true,
                ),
                AllowlistEntry::new("calc.exe", None, true, false),
            ],
            update_check: true,
            update_channel: Channel::Beta,
            last_update_check: 1_700_000_000,
            skipped_version: "0.8.1".to_string(),
        };
        let parsed = parse_settings_toml(&settings_to_toml(&original));
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert!(!parsed.migrated);
        assert_eq!(parsed.settings, original);
    }

    #[test]
    fn defaults_round_trip() {
        let text = settings_to_toml(&Settings::default());
        assert!(text.contains("settings_version = 2"), "{text}");
        assert!(text.contains("dock_pins_auto = true"), "{text}");
        let parsed = parse_settings_toml(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert!(!parsed.migrated);
        assert_eq!(parsed.settings, Settings::default());
    }

    #[test]
    fn empty_and_comment_only_input_gives_defaults() {
        for input in ["", "\n\n", "# cuma komentar\n", "[shell]\n"] {
            let parsed = parse_settings_toml(input);
            assert_eq!(parsed.settings, Settings::default());
            assert!(
                parsed.warnings.is_empty(),
                "{input:?} -> {:?}",
                parsed.warnings
            );
        }
    }

    #[test]
    fn malformed_lines_warn_and_keep_defaults() {
        let parsed = parse_settings_toml(
            "ini bukan toml\n\
             appearance = \"ungu\"\n\
             glass_opacity = tebal\n\
             dock_icon_size = -5\n\
             dock_magnification = mungkin\n\
             kunci_asing = 42\n\
             locale = \"fr\"\n",
        );
        assert_eq!(parsed.settings, Settings::default());
        assert_eq!(parsed.warnings.len(), 7, "{:?}", parsed.warnings);
    }

    #[test]
    fn partial_file_applies_what_it_can() {
        let parsed = parse_settings_toml(
            "appearance = \"light\" # terang dong\n\
             dock_icon_size = 56\n\
             rusak total\n\
             locale = \"en\"\n",
        );
        assert_eq!(parsed.settings.appearance, Appearance::Light);
        assert_eq!(parsed.settings.dock_icon_size, 56);
        assert_eq!(parsed.settings.locale, Locale::En);
        // Untouched keys keep defaults.
        assert_eq!(
            parsed.settings.glass_opacity,
            Settings::default().glass_opacity
        );
        assert_eq!(parsed.warnings.len(), 1);
    }

    #[test]
    fn out_of_range_numbers_are_repaired_not_fatal() {
        let parsed = parse_settings_toml("glass_opacity = 9.5\ndock_icon_size = 500\n");
        assert!(parsed.settings.validate().is_ok());
        assert_eq!(parsed.settings.glass_opacity, 1.0);
        assert_eq!(parsed.settings.dock_icon_size, 96);
        assert!(!parsed.warnings.is_empty());
    }

    #[test]
    fn hostile_input_does_not_panic() {
        for input in [
            "=",
            "== = =",
            "locale = \"",
            "glass_opacity = NaN",
            "glass_opacity = inf",
            "\u{0}\u{1} = \u{2}",
            "dock_icon_size = 999999999999999999999999",
            &"x".repeat(100_000),
        ] {
            let parsed = parse_settings_toml(input);
            assert!(parsed.settings.validate().is_ok(), "{input:?}");
        }
    }

    #[test]
    fn titlebar_allowlist_parses_and_warns_per_bad_entry() {
        let parsed = parse_settings_toml(
            "titlebar_enabled = ya\n\
             titlebar_allowlist = \"notepad.exe|c:/windows/system32/notepad.exe|harmonize+overlay; rusak; calc.exe||overlay\"\n",
        );
        assert!(parsed.settings.titlebar_enabled);
        assert_eq!(parsed.settings.titlebar_allowlist.len(), 2);
        assert!(parsed.settings.titlebar_allowlist[0].overlay);
        assert!(!parsed.settings.titlebar_allowlist[1].harmonize);
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
        // Empty allowlist is the safe default and parses clean.
        let parsed = parse_settings_toml("titlebar_allowlist = \"\"\n");
        assert!(parsed.settings.titlebar_allowlist.is_empty());
        assert!(parsed.warnings.is_empty());
    }

    #[test]
    fn indonesian_value_aliases_work() {
        let parsed = parse_settings_toml(
            "appearance = \"terang\"\ndock_position = \"kiri\"\ndock_auto_hide = ya\n",
        );
        assert_eq!(parsed.settings.appearance, Appearance::Light);
        assert_eq!(parsed.settings.dock_position, DockPosition::Left);
        assert!(parsed.settings.dock_auto_hide);
    }

    #[test]
    fn render_keys_parse_aliases_and_repair() {
        let parsed = parse_settings_toml(
            "renderer = \"perangkat keras\"\nbackdrop = \"akrilik\"\nblur_intensity = 0.25\n",
        );
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.settings.renderer, RendererPreference::Gpu);
        assert_eq!(parsed.settings.blur, BlurPreference::Acrylic);
        assert_eq!(parsed.settings.blur_intensity, 0.25);

        // `blur` is accepted as an alias key for `backdrop`.
        let parsed = parse_settings_toml("renderer = \"cpu\"\nblur = \"tanpa blur\"\n");
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.settings.renderer, RendererPreference::Cpu);
        assert_eq!(parsed.settings.blur, BlurPreference::None);

        // Bad values keep defaults and warn; out-of-range intensity
        // is clamped by sanitize, not fatal.
        let parsed = parse_settings_toml(
            "renderer = \"vulkan\"\nbackdrop = \"mica\"\nblur_intensity = 9.5\n",
        );
        assert_eq!(parsed.settings.renderer, RendererPreference::Auto);
        assert_eq!(parsed.settings.blur, BlurPreference::Auto);
        assert_eq!(parsed.settings.blur_intensity, 1.0);
        assert_eq!(parsed.warnings.len(), 3, "{:?}", parsed.warnings);
        assert!(parsed.settings.validate().is_ok());

        // Serialized form uses the canonical keys.
        let text = settings_to_toml(&Settings::default());
        assert!(text.contains("renderer = \"auto\""), "{text}");
        assert!(text.contains("backdrop = \"auto\""), "{text}");
        assert!(text.contains("blur_intensity = 0.70"), "{text}");
    }

    #[test]
    fn changed_and_merge_cover_render_fields() {
        let original = Settings::default();
        let current = Settings {
            renderer: RendererPreference::Cpu,
            blur: BlurPreference::None,
            blur_intensity: 0.1,
            ..Settings::default()
        };
        assert_eq!(
            changed_fields(&original, &current),
            ["renderer", "blur", "blur_intensity"]
        );
        let merged = merge_for_save(original.clone(), &current, &["renderer", "blur_intensity"]);
        assert_eq!(merged.renderer, RendererPreference::Cpu);
        assert_eq!(merged.blur_intensity, 0.1);
        // Not listed: disk value survives.
        assert_eq!(merged.blur, BlurPreference::Auto);
        // The settings.toml key spelling merges too.
        let merged = merge_for_save(original, &current, &["backdrop"]);
        assert_eq!(merged.blur, BlurPreference::None);
    }

    #[test]
    fn merge_for_save_only_touches_changed_fields() {
        let disk = Settings {
            dock_icon_size: 64,
            locale: Locale::En,
            ..Settings::default()
        };
        let ours = Settings {
            appearance: Appearance::Light,
            dock_icon_size: 32,
            ..Settings::default()
        };
        let merged = merge_for_save(disk, &ours, &["appearance"]);
        assert_eq!(merged.appearance, Appearance::Light);
        // Fields the Settings app saved survive our theme toggle.
        assert_eq!(merged.dock_icon_size, 64);
        assert_eq!(merged.locale, Locale::En);
    }

    #[test]
    fn dock_pins_round_trip_and_none_vs_empty() {
        // None: key absent entirely, parses back to None.
        // (`dock_pins_auto` is always written; match the exact key.)
        let text = settings_to_toml(&Settings::default());
        assert!(!text.contains("dock_pins ="), "{text}");
        assert_eq!(parse_settings_toml(&text).settings.dock_pins, None);

        // Some([]): key present but empty, parses back to Some([]).
        let empty = Settings {
            dock_pins: Some(Vec::new()),
            ..Settings::default()
        };
        let text = settings_to_toml(&empty);
        assert!(text.contains("dock_pins = \"\""), "{text}");
        let parsed = parse_settings_toml(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.settings.dock_pins, Some(Vec::new()));
        // Hand-written empty value means the same (v2 file, so
        // the migration does not clear it).
        assert_eq!(
            parse_settings_toml("settings_version = 2\ndock_pins = \"\"\n")
                .settings
                .dock_pins,
            Some(Vec::new())
        );

        // Windows paths with spaces/backslashes, plus ids carrying
        // the separator, a quote, and a literal percent sequence.
        let pins = vec![
            "app.explorer".to_string(),
            "app.lnk:C:\\Program Files\\Foo Bar\\Foo Bar.lnk".to_string(),
            "weird;id\"with%3Bliteral".to_string(),
            "100%".to_string(),
        ];
        let original = Settings {
            dock_pins: Some(pins.clone()),
            ..Settings::default()
        };
        let text = settings_to_toml(&original);
        assert!(text.contains("%3B"), "{text}");
        assert!(text.contains("%22"), "{text}");
        assert!(text.contains("%25"), "{text}");
        let parsed = parse_settings_toml(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.settings.dock_pins, Some(pins));

        // Decoding is case-insensitive; unknown sequences pass through.
        let parsed = parse_settings_toml("settings_version = 2\ndock_pins = \"a%3bb;C%25d\"\n");
        assert_eq!(
            parsed.settings.dock_pins,
            Some(vec!["a;b".to_string(), "C%d".to_string()])
        );
    }

    #[test]
    fn dock_pins_changed_and_merge() {
        let original = Settings::default();
        let current = Settings {
            dock_pins: Some(vec!["app.explorer".to_string()]),
            ..Settings::default()
        };
        assert_eq!(changed_fields(&original, &current), ["dock_pins"]);
        let merged = merge_for_save(original.clone(), &current, &["dock_pins"]);
        assert_eq!(merged.dock_pins, current.dock_pins);
        // Not listed: disk value (None) survives.
        let merged = merge_for_save(original, &current, &[]);
        assert_eq!(merged.dock_pins, None);
    }

    #[test]
    fn dock_pins_reset_merge_removes_line() {
        // Disk has custom pins; the writer reset the Dock
        // (dock_pins back to None) and lists the field as changed.
        let disk = Settings {
            dock_pins: Some(vec!["app.explorer".to_string(), "c.chrome".to_string()]),
            ..Settings::default()
        };
        let ours = Settings {
            dock_pins: None,
            ..Settings::default()
        };
        let merged = merge_for_save(disk.clone(), &ours, &["dock_pins"]);
        assert_eq!(merged.dock_pins, None);
        // Serialized form must not keep the old line: absent key
        // parses back to None (defaults), not the stale pins.
        let text = settings_to_toml(&merged);
        assert!(!text.contains("dock_pins ="), "{text}");
        assert_eq!(parse_settings_toml(&text).settings.dock_pins, None);
        // Without the field listed as changed, disk pins survive
        // (an unrelated writer must not reset the Dock).
        let merged = merge_for_save(disk, &ours, &["appearance"]);
        assert_eq!(
            merged.dock_pins,
            Some(vec!["app.explorer".to_string(), "c.chrome".to_string()])
        );
    }

    #[test]
    fn migration_dark_no_version_becomes_system_and_clears_auto_pins() {
        // Pre-0.20.0 file: forced dark + auto-persisted pins, no
        // settings_version / dock_pins_auto keys at all.
        let parsed =
            parse_settings_toml("appearance = \"dark\"\ndock_pins = \"app.explorer;c.chrome\"\n");
        assert!(parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::System);
        assert_eq!(parsed.settings.dock_pins, None);
        assert_eq!(parsed.settings.settings_version, 2);
        assert!(parsed.settings.dock_pins_auto);
        // Saving the migrated settings stamps v2: re-parsing the
        // saved file does not migrate again.
        let reparsed = parse_settings_toml(&settings_to_toml(&parsed.settings));
        assert!(!reparsed.migrated);
        assert_eq!(reparsed.settings, parsed.settings);
    }

    #[test]
    fn migration_dark_v2_stays_dark_and_keeps_pins() {
        let parsed = parse_settings_toml(
            "settings_version = 2\nappearance = \"dark\"\ndock_pins = \"c.chrome\"\n",
        );
        assert!(!parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::Dark);
        assert_eq!(
            parsed.settings.dock_pins,
            Some(vec!["c.chrome".to_string()])
        );
        assert_eq!(parsed.settings.settings_version, 2);
    }

    #[test]
    fn migration_light_no_version_stays_light() {
        // Explicit light was a real choice even before 0.20.0.
        let parsed = parse_settings_toml("appearance = \"light\"\n");
        assert!(parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::Light);
        assert_eq!(parsed.settings.settings_version, 2);
        // No appearance key at all: default is already System.
        let parsed = parse_settings_toml("dock_icon_size = 56\n");
        assert!(parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::System);
        assert_eq!(parsed.settings.dock_icon_size, 56);
    }

    #[test]
    fn migration_preserves_hand_customized_pins() {
        // dock_pins_auto = false means the user pinned these by
        // hand; the migration must not clear them (dark still
        // becomes system).
        let parsed = parse_settings_toml(
            "appearance = \"dark\"\ndock_pins_auto = false\ndock_pins = \"c.chrome\"\n",
        );
        assert!(parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::System);
        assert_eq!(
            parsed.settings.dock_pins,
            Some(vec!["c.chrome".to_string()])
        );
        assert!(!parsed.settings.dock_pins_auto);
        // Explicit version 1 migrates the same as no version.
        let parsed = parse_settings_toml("settings_version = 1\nappearance = \"dark\"\n");
        assert!(parsed.migrated);
        assert_eq!(parsed.settings.appearance, Appearance::System);
        assert_eq!(parsed.settings.settings_version, 2);
    }

    #[test]
    fn settings_version_and_dock_pins_auto_changed_and_merge() {
        let original = Settings::default();
        let current = Settings {
            settings_version: 3,
            dock_pins_auto: false,
            ..Settings::default()
        };
        assert_eq!(
            changed_fields(&original, &current),
            ["settings_version", "dock_pins_auto"]
        );
        let merged = merge_for_save(
            original.clone(),
            &current,
            &["settings_version", "dock_pins_auto"],
        );
        assert_eq!(merged.settings_version, 3);
        assert!(!merged.dock_pins_auto);
        // Not listed: disk values survive.
        let merged = merge_for_save(original, &current, &[]);
        assert_eq!(merged.settings_version, 2);
        assert!(merged.dock_pins_auto);
    }

    #[test]
    fn appearance_toggle_resolves_system_first() {
        assert_eq!(Appearance::Dark.toggled(true), Appearance::Light);
        assert_eq!(Appearance::Light.toggled(true), Appearance::Dark);
        assert_eq!(Appearance::System.toggled(true), Appearance::Light);
        assert_eq!(Appearance::System.toggled(false), Appearance::Dark);
    }
}
