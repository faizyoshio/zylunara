//! Curated settings/action entries for quick search: Windows Settings
//! deep links (`ms-settings:` URIs) and Zylunara's own actions, with
//! bilingual titles/keywords so "settings" finds "Pengaturan" and
//! "jaringan" finds Wi-Fi regardless of UI locale.
//!
//! All strings are original to this project. The platform layer maps
//! `target` to a launch: URIs go to ShellExecuteW, action slugs are
//! handled by the shell itself.

use crate::i18n::Locale;
use crate::search::{EntryKind, SearchEntry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTarget {
    /// `ms-settings:` deep link opened via the shell.
    Uri(&'static str),
    /// Zylunara-internal action slug handled by the platform layer:
    /// `theme`, `settings-file`, `settings-folder`, `quit`, `about`.
    Action(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SettingsEntry {
    pub id: &'static str,
    pub title_id: &'static str,
    pub title_en: &'static str,
    pub keywords: &'static [&'static str],
    pub target: SettingsTarget,
}

impl SettingsEntry {
    pub fn title(&self, locale: Locale) -> &'static str {
        match locale {
            Locale::Id => self.title_id,
            Locale::En => self.title_en,
        }
    }

    pub fn to_search_entry(&self, locale: Locale) -> SearchEntry {
        let mut entry = SearchEntry::new(self.id, self.title(locale), EntryKind::Setting);
        entry.subtitle = match locale {
            Locale::Id => "Pengaturan".to_string(),
            Locale::En => "Settings".to_string(),
        };
        entry.keywords = self.keywords.iter().map(|k| k.to_string()).collect();
        // The other locale's title is always a keyword.
        entry.keywords.push(self.title_id.to_string());
        entry.keywords.push(self.title_en.to_string());
        entry
    }
}

pub const SETTINGS_ENTRIES: &[SettingsEntry] = &[
    SettingsEntry {
        id: "setting.wifi",
        title_id: "Wi-Fi",
        title_en: "Wi-Fi",
        keywords: &["jaringan", "network", "internet", "nirkabel", "wireless"],
        target: SettingsTarget::Uri("ms-settings:network-wifi"),
    },
    SettingsEntry {
        id: "setting.bluetooth",
        title_id: "Bluetooth",
        title_en: "Bluetooth",
        keywords: &["nirkabel", "perangkat", "devices", "headset"],
        target: SettingsTarget::Uri("ms-settings:bluetooth"),
    },
    SettingsEntry {
        id: "setting.display",
        title_id: "Layar",
        title_en: "Display",
        keywords: &["display", "monitor", "kecerahan", "brightness", "resolusi"],
        target: SettingsTarget::Uri("ms-settings:display"),
    },
    SettingsEntry {
        id: "setting.sound",
        title_id: "Suara",
        title_en: "Sound",
        keywords: &["sound", "audio", "volume", "speaker", "mikrofon"],
        target: SettingsTarget::Uri("ms-settings:sound"),
    },
    SettingsEntry {
        id: "setting.personalization",
        title_id: "Personalisasi",
        title_en: "Personalization",
        keywords: &["personalization", "wallpaper", "tema windows", "warna"],
        target: SettingsTarget::Uri("ms-settings:personalization"),
    },
    SettingsEntry {
        id: "setting.apps",
        title_id: "Aplikasi Terinstall",
        title_en: "Installed Apps",
        keywords: &["apps", "aplikasi", "program", "uninstall"],
        target: SettingsTarget::Uri("ms-settings:appsfeatures"),
    },
    SettingsEntry {
        id: "setting.update",
        title_id: "Pembaruan Windows",
        title_en: "Windows Update",
        keywords: &["windows update", "update", "pembaruan", "upgrade"],
        target: SettingsTarget::Uri("ms-settings:windowsupdate"),
    },
    SettingsEntry {
        id: "setting.power",
        title_id: "Daya & Baterai",
        title_en: "Power & Battery",
        keywords: &["power", "battery", "baterai", "tidur", "sleep"],
        target: SettingsTarget::Uri("ms-settings:powersleep"),
    },
    SettingsEntry {
        id: "setting.accounts",
        title_id: "Akun",
        title_en: "Accounts",
        keywords: &["accounts", "pengguna", "user", "login", "kata sandi"],
        target: SettingsTarget::Uri("ms-settings:yourinfo"),
    },
    SettingsEntry {
        id: "setting.privacy",
        title_id: "Privasi",
        title_en: "Privacy",
        keywords: &["privacy", "izin", "permissions", "kamera", "lokasi"],
        target: SettingsTarget::Uri("ms-settings:privacy"),
    },
    SettingsEntry {
        id: "action.theme",
        title_id: "Ganti Tema Terang/Gelap",
        title_en: "Toggle Light/Dark Theme",
        keywords: &[
            "tema", "theme", "gelap", "terang", "dark", "light", "tampilan",
        ],
        target: SettingsTarget::Action("theme"),
    },
    SettingsEntry {
        id: "action.settings-file",
        title_id: "Buka Berkas Pengaturan Zylunara",
        title_en: "Open Zylunara Settings File",
        keywords: &[
            "settings.toml",
            "konfigurasi",
            "config",
            "pengaturan zylunara",
        ],
        target: SettingsTarget::Action("settings-file"),
    },
    SettingsEntry {
        id: "action.settings-folder",
        title_id: "Buka Folder Pengaturan Zylunara",
        title_en: "Open Zylunara Settings Folder",
        keywords: &["folder pengaturan", "appdata", "konfigurasi"],
        target: SettingsTarget::Action("settings-folder"),
    },
    SettingsEntry {
        id: "action.about",
        title_id: "Tentang Zylunara",
        title_en: "About Zylunara",
        keywords: &["about", "versi", "version"],
        target: SettingsTarget::Action("about"),
    },
    SettingsEntry {
        id: "action.quit",
        title_id: "Keluar dari Zylunara",
        title_en: "Quit Zylunara",
        keywords: &["quit", "exit", "keluar", "tutup", "berhenti"],
        target: SettingsTarget::Action("quit"),
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn ids_unique_and_targets_well_formed() {
        let mut ids = HashSet::new();
        for entry in SETTINGS_ENTRIES {
            assert!(ids.insert(entry.id), "duplicate {}", entry.id);
            assert!(!entry.title_id.is_empty() && !entry.title_en.is_empty());
            match entry.target {
                SettingsTarget::Uri(uri) => {
                    assert!(uri.starts_with("ms-settings:"), "{uri}")
                }
                SettingsTarget::Action(slug) => assert!(!slug.is_empty()),
            }
        }
    }

    #[test]
    fn search_entries_are_bilingual() {
        let wifi = SETTINGS_ENTRIES
            .iter()
            .find(|e| e.id == "setting.wifi")
            .unwrap();
        let entry = wifi.to_search_entry(Locale::Id);
        assert_eq!(entry.title, "Wi-Fi");
        assert!(entry.keywords.iter().any(|k| k == "jaringan"));
        let theme = SETTINGS_ENTRIES
            .iter()
            .find(|e| e.id == "action.theme")
            .unwrap();
        let entry_en = theme.to_search_entry(Locale::En);
        // Indonesian title rides along as a keyword in English UI.
        assert!(entry_en
            .keywords
            .iter()
            .any(|k| k == "Ganti Tema Terang/Gelap"));
    }
}
