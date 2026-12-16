//! Per-app opt-in policy for Phase 6 title bars (safe form).
//!
//! Default is **off for everything**. A window is only ever touched
//! when the master switch is on *and* its executable matches an
//! allowlist entry the user added. On top of that sit hard
//! exclusions user settings cannot override: elevated/unknown
//! integrity, games/anticheat, fullscreen, system windows, windows
//! without a standard caption, tool/owned windows, cloaked windows,
//! and processes whose image path cannot be resolved.
//!
//! Everything here is a pure function over [`WindowFacts`] supplied
//! by the Windows layer, so the whole policy is unit-tested on any
//! OS. The Windows layer only *reports* facts; it never decides.

/// One user-approved application. Identity is the executable file
/// name plus, when known, the full image path — a same-named binary
/// in another folder must not inherit permission. Entries created
/// from the shell menu always carry the path; a hand-edited entry
/// without a path matches by name only (weaker, documented).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowlistEntry {
    /// Executable file name, lowercased, e.g. `notepad.exe`.
    pub exe_name: String,
    /// Full image path with `/` separators, lowercased, if known.
    pub exe_path: Option<String>,
    /// Apply DWM caption harmonisation (colours/corners/dark mode).
    pub harmonize: bool,
    /// Show the traffic-light overlay on the foreground window.
    pub overlay: bool,
}

impl AllowlistEntry {
    pub fn new(exe_name: &str, exe_path: Option<&str>, harmonize: bool, overlay: bool) -> Self {
        AllowlistEntry {
            exe_name: normalize_exe_name(exe_name),
            exe_path: exe_path.map(normalize_path),
            harmonize,
            overlay,
        }
    }

    /// An entry is usable only with a plausible exe name and at
    /// least one feature switched on.
    pub fn is_valid(&self) -> bool {
        is_plausible_exe_name(&self.exe_name) && (self.harmonize || self.overlay)
    }

    fn matches(&self, facts: &WindowFacts) -> bool {
        let Some(name) = facts.exe_name.as_deref() else {
            return false;
        };
        if normalize_exe_name(name) != self.exe_name {
            return false;
        }
        match (&self.exe_path, &facts.exe_path) {
            (Some(want), Some(got)) => normalize_path(got) == *want,
            // Entry pins a path but the window's path is unknown:
            // never match on name alone.
            (Some(_), None) => false,
            (None, _) => true,
        }
    }

    /// `name|path|harmonize+overlay` — the settings-file form.
    /// Paths use `/` so the TOML string needs no escaping.
    pub fn to_setting(&self) -> String {
        let mut features = String::new();
        if self.harmonize {
            features.push_str("harmonize");
        }
        if self.overlay {
            if !features.is_empty() {
                features.push('+');
            }
            features.push_str("overlay");
        }
        format!(
            "{}|{}|{}",
            self.exe_name,
            self.exe_path.as_deref().unwrap_or(""),
            features
        )
    }

    /// Parse one settings-file entry. `name`, `name|path`,
    /// `name||overlay`, `name|path|harmonize` are all accepted;
    /// a missing feature list means both features on.
    pub fn parse_setting(text: &str) -> Option<AllowlistEntry> {
        let mut parts = text.split('|');
        let name = parts.next()?.trim();
        // The name field must be a bare file name, not a path.
        if name.contains(['\\', '/']) || !is_plausible_exe_name(&normalize_exe_name(name)) {
            return None;
        }
        let path = parts.next().map(str::trim).filter(|p| !p.is_empty());
        let (harmonize, overlay) = match parts.next().map(str::trim) {
            None | Some("") => (true, true),
            Some(features) => {
                let mut harmonize = false;
                let mut overlay = false;
                for feature in features.split('+') {
                    match feature.trim().to_ascii_lowercase().as_str() {
                        "harmonize" | "harmonise" | "caption" => harmonize = true,
                        "overlay" | "buttons" | "tombol" => overlay = true,
                        _ => return None,
                    }
                }
                (harmonize, overlay)
            }
        };
        if parts.next().is_some() {
            return None;
        }
        let entry = AllowlistEntry::new(name, path, harmonize, overlay);
        entry.is_valid().then_some(entry)
    }
}

pub fn normalize_exe_name(name: &str) -> String {
    name.trim()
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn normalize_path(path: &str) -> String {
    path.trim().replace('\\', "/").to_ascii_lowercase()
}

fn is_plausible_exe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name.ends_with(".exe")
        && !name.contains(['\\', '/', '|', ';', '"', '\'', '\0'])
        && name != ".exe"
}

/// Cap so a hand-edited settings file cannot grow the list without
/// bound; extra entries are dropped by `Settings::sanitize`.
pub const MAX_ALLOWLIST_ENTRIES: usize = 64;

/// Integrity level of the target process, as reported by the
/// Windows layer. `Unknown` (token query failed) is treated exactly
/// like elevated: excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Integrity {
    Unknown,
    Low,
    Medium,
    High,
    System,
}

/// Facts about one top-level window, gathered by the platform
/// layer. Core never queries the OS itself.
#[derive(Debug, Clone, PartialEq)]
pub struct WindowFacts {
    pub exe_name: Option<String>,
    pub exe_path: Option<String>,
    /// Window class name, when known (desktop/system detection).
    pub class_name: Option<String>,
    pub is_own_process: bool,
    pub is_top_level: bool,
    pub has_owner: bool,
    pub has_caption: bool,
    pub is_tool_window: bool,
    pub is_visible: bool,
    pub is_cloaked: bool,
    pub is_minimized: bool,
    pub is_fullscreen: bool,
    pub integrity: Integrity,
}

impl Default for WindowFacts {
    /// A plain, standard-caption, medium-integrity app window with
    /// no identity yet — tests fill in the identity.
    fn default() -> Self {
        WindowFacts {
            exe_name: None,
            exe_path: None,
            class_name: None,
            is_own_process: false,
            is_top_level: true,
            has_owner: false,
            has_caption: true,
            is_tool_window: false,
            is_visible: true,
            is_cloaked: false,
            is_minimized: false,
            is_fullscreen: false,
            integrity: Integrity::Medium,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExcludeReason {
    MasterOff,
    OwnProcess,
    UnresolvedProcess,
    ElevatedOrUnknownIntegrity,
    SystemWindow,
    GameOrAnticheat,
    Fullscreen,
    NoStandardCaption,
    ToolOrOwnedWindow,
    NotVisibleOrCloaked,
    NotAllowlisted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Never touch this window. The reason is for logs/tests, not
    /// shown as an error to the user.
    Excluded(ExcludeReason),
    /// User opted this app in. `overlay` may still be false for
    /// known custom-caption apps even when the entry asks for it.
    Allowed { harmonize: bool, overlay: bool },
}

impl Decision {
    pub fn harmonize(self) -> bool {
        matches!(
            self,
            Decision::Allowed {
                harmonize: true,
                ..
            }
        )
    }

    pub fn overlay(self) -> bool {
        matches!(self, Decision::Allowed { overlay: true, .. })
    }
}

/// System/shell processes that are never touched, even if a user
/// hand-edits them into the allowlist.
const SYSTEM_EXES: &[&str] = &[
    "dwm.exe",
    "csrss.exe",
    "winlogon.exe",
    "wininit.exe",
    "consent.exe",
    "logonui.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchui.exe",
    "textinputhost.exe",
    "ctfmon.exe",
    "sihost.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
    "applicationframehost.exe",
    "fontdrvhost.exe",
    "lsass.exe",
    "services.exe",
    "smss.exe",
    "registry.exe",
    "secure system.exe",
    "systemsettings.exe",
    "lockapp.exe",
    "zylunara.exe",
    "zylunara-files.exe",
    "zylunara-apps.exe",
];

/// Window classes that are desktop/shell surfaces, not app windows.
const SYSTEM_CLASSES: &[&str] = &[
    "progman",
    "workerw",
    "shell_traywnd",
    "shell_secondarytraywnd",
    "dv2controlhost",
    "windows.ui.core.corewindow",
];

/// Anticheat / game-protection processes: never overlay, never
/// message, no interaction surface at all.
const ANTICHEAT_EXES: &[&str] = &[
    "easyanticheat.exe",
    "easyanticheat_eos.exe",
    "beservice.exe",
    "battleye.exe",
    "vgc.exe",
    "vgk.exe",
    "faceitservice.exe",
    "faceitclient.exe",
    "ricochet.exe",
    "mhyprot.exe",
    "xigncode3.exe",
    "gameguard.exe",
    "nprotect.exe",
    "punkbuster.exe",
    "pbcl.exe",
];

/// Apps known to draw their own caption (tabs/menus where the
/// overlay would sit). Harmonisation may still apply; the overlay
/// is refused regardless of the allowlist entry.
const CUSTOM_CAPTION_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "arc.exe",
    "code.exe",
    "cursor.exe",
    "discord.exe",
    "slack.exe",
    "teams.exe",
    "ms-teams.exe",
    "spotify.exe",
    "telegram.exe",
    "whatsapp.exe",
    "winword.exe",
    "excel.exe",
    "powerpnt.exe",
    "outlook.exe",
    "windowsterminal.exe",
    "wt.exe",
    "notion.exe",
    "obsidian.exe",
    "figma.exe",
    "steam.exe",
    "epicgameslauncher.exe",
];

fn name_in(list: &[&str], exe_name: &str) -> bool {
    list.contains(&exe_name)
}

/// The whole Phase 6 policy in one pure function.
///
/// Order matters: hard exclusions are checked before the allowlist,
/// so no settings value can re-enable a game, an elevated app, or
/// a system window.
pub fn decide(master_enabled: bool, entries: &[AllowlistEntry], facts: &WindowFacts) -> Decision {
    if !master_enabled {
        return Decision::Excluded(ExcludeReason::MasterOff);
    }
    if facts.is_own_process {
        return Decision::Excluded(ExcludeReason::OwnProcess);
    }
    let (Some(raw_name), Some(_path)) = (&facts.exe_name, &facts.exe_path) else {
        // Identity must be resolvable; a window we cannot attribute
        // to an executable is never touched.
        return Decision::Excluded(ExcludeReason::UnresolvedProcess);
    };
    let exe_name = normalize_exe_name(raw_name);
    if !is_plausible_exe_name(&exe_name) {
        return Decision::Excluded(ExcludeReason::UnresolvedProcess);
    }
    if matches!(
        facts.integrity,
        Integrity::Unknown | Integrity::High | Integrity::System
    ) {
        return Decision::Excluded(ExcludeReason::ElevatedOrUnknownIntegrity);
    }
    if name_in(SYSTEM_EXES, &exe_name)
        || facts
            .class_name
            .as_deref()
            .map(|c| c.to_ascii_lowercase())
            .is_some_and(|c| name_in(SYSTEM_CLASSES, &c))
    {
        return Decision::Excluded(ExcludeReason::SystemWindow);
    }
    if name_in(ANTICHEAT_EXES, &exe_name) {
        return Decision::Excluded(ExcludeReason::GameOrAnticheat);
    }
    if facts.is_fullscreen {
        return Decision::Excluded(ExcludeReason::Fullscreen);
    }
    if !facts.has_caption {
        return Decision::Excluded(ExcludeReason::NoStandardCaption);
    }
    if !facts.is_top_level || facts.has_owner || facts.is_tool_window {
        return Decision::Excluded(ExcludeReason::ToolOrOwnedWindow);
    }
    if !facts.is_visible || facts.is_cloaked {
        return Decision::Excluded(ExcludeReason::NotVisibleOrCloaked);
    }
    let Some(entry) = entries.iter().find(|entry| entry.matches(facts)) else {
        return Decision::Excluded(ExcludeReason::NotAllowlisted);
    };
    let overlay = entry.overlay && !name_in(CUSTOM_CAPTION_EXES, &exe_name);
    Decision::Allowed {
        harmonize: entry.harmonize,
        overlay,
    }
}

/// Whether the shell menu may offer "enable title bar for this
/// app": the window must pass every hard exclusion (master switch
/// and allowlist membership aside). Used to label/disable the item
/// honestly instead of offering something policy would refuse.
pub fn eligible_for_opt_in(facts: &WindowFacts) -> bool {
    // Probe with a synthetic entry that matches this exact window;
    // if policy still excludes it, a real entry would too.
    let (Some(name), Some(path)) = (&facts.exe_name, &facts.exe_path) else {
        return false;
    };
    let probe = [AllowlistEntry::new(name, Some(path), true, true)];
    matches!(decide(true, &probe, facts), Decision::Allowed { .. })
}

/// True when an entry already covers this window (menu shows the
/// "disable" wording).
pub fn is_allowlisted(entries: &[AllowlistEntry], facts: &WindowFacts) -> bool {
    entries.iter().any(|entry| entry.matches(facts))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(exe: &str) -> WindowFacts {
        WindowFacts {
            exe_name: Some(exe.to_string()),
            exe_path: Some(format!("C:\\Apps\\{exe}")),
            ..WindowFacts::default()
        }
    }

    fn entry(exe: &str) -> AllowlistEntry {
        AllowlistEntry::new(exe, Some(&format!("C:\\Apps\\{exe}")), true, true)
    }

    #[test]
    fn default_is_off_for_everything() {
        let f = facts("notepad.exe");
        assert_eq!(
            decide(false, &[entry("notepad.exe")], &f),
            Decision::Excluded(ExcludeReason::MasterOff)
        );
        assert_eq!(
            decide(true, &[], &f),
            Decision::Excluded(ExcludeReason::NotAllowlisted)
        );
    }

    #[test]
    fn allowlisted_classic_app_gets_both_features() {
        let f = facts("notepad.exe");
        let decision = decide(true, &[entry("notepad.exe")], &f);
        assert_eq!(
            decision,
            Decision::Allowed {
                harmonize: true,
                overlay: true
            }
        );
        assert!(decision.harmonize() && decision.overlay());
    }

    #[test]
    fn path_pinned_entry_rejects_same_name_elsewhere() {
        let mut f = facts("notepad.exe");
        f.exe_path = Some("D:\\Downloads\\notepad.exe".to_string());
        assert_eq!(
            decide(true, &[entry("notepad.exe")], &f),
            Decision::Excluded(ExcludeReason::NotAllowlisted)
        );
        // Name-only hand-edited entry matches anywhere (documented).
        let loose = AllowlistEntry::new("notepad.exe", None, true, false);
        assert!(decide(true, &[loose], &f).harmonize());
    }

    #[test]
    fn hard_exclusions_cannot_be_overridden_by_allowlist() {
        // Even with an explicit entry for each, policy refuses.
        for exe in [
            "dwm.exe",
            "consent.exe",
            "easyanticheat.exe",
            "beservice.exe",
            "zylunara.exe",
        ] {
            let f = facts(exe);
            assert!(
                matches!(decide(true, &[entry(exe)], &f), Decision::Excluded(_)),
                "{exe} must stay excluded"
            );
            assert!(!eligible_for_opt_in(&f), "{exe} must not be offered");
        }
    }

    #[test]
    fn elevated_and_unknown_integrity_excluded() {
        for integrity in [Integrity::Unknown, Integrity::High, Integrity::System] {
            let mut f = facts("notepad.exe");
            f.integrity = integrity;
            assert_eq!(
                decide(true, &[entry("notepad.exe")], &f),
                Decision::Excluded(ExcludeReason::ElevatedOrUnknownIntegrity)
            );
        }
        let mut f = facts("notepad.exe");
        f.integrity = Integrity::Low;
        assert!(decide(true, &[entry("notepad.exe")], &f).overlay());
    }

    #[test]
    fn fullscreen_captionless_tool_owned_cloaked_excluded() {
        let cases: Vec<(WindowFacts, ExcludeReason)> = vec![
            (
                WindowFacts {
                    is_fullscreen: true,
                    ..facts("game.exe")
                },
                ExcludeReason::Fullscreen,
            ),
            (
                WindowFacts {
                    has_caption: false,
                    ..facts("app.exe")
                },
                ExcludeReason::NoStandardCaption,
            ),
            (
                WindowFacts {
                    is_tool_window: true,
                    ..facts("app.exe")
                },
                ExcludeReason::ToolOrOwnedWindow,
            ),
            (
                WindowFacts {
                    has_owner: true,
                    ..facts("app.exe")
                },
                ExcludeReason::ToolOrOwnedWindow,
            ),
            (
                WindowFacts {
                    is_cloaked: true,
                    ..facts("app.exe")
                },
                ExcludeReason::NotVisibleOrCloaked,
            ),
            (
                WindowFacts {
                    is_visible: false,
                    ..facts("app.exe")
                },
                ExcludeReason::NotVisibleOrCloaked,
            ),
        ];
        for (f, reason) in cases {
            let exe = f.exe_name.clone().unwrap();
            assert_eq!(decide(true, &[entry(&exe)], &f), Decision::Excluded(reason));
        }
    }

    #[test]
    fn unresolved_or_own_process_excluded() {
        let mut f = facts("app.exe");
        f.exe_path = None;
        assert_eq!(
            decide(true, &[entry("app.exe")], &f),
            Decision::Excluded(ExcludeReason::UnresolvedProcess)
        );
        let mut f = facts("app.exe");
        f.is_own_process = true;
        assert_eq!(
            decide(true, &[entry("app.exe")], &f),
            Decision::Excluded(ExcludeReason::OwnProcess)
        );
        // Desktop window class is a system surface even for explorer.
        let mut f = facts("explorer.exe");
        f.class_name = Some("Progman".to_string());
        assert_eq!(
            decide(true, &[entry("explorer.exe")], &f),
            Decision::Excluded(ExcludeReason::SystemWindow)
        );
    }

    #[test]
    fn custom_caption_apps_get_harmonize_but_no_overlay() {
        let f = facts("chrome.exe");
        assert_eq!(
            decide(true, &[entry("chrome.exe")], &f),
            Decision::Allowed {
                harmonize: true,
                overlay: false
            }
        );
        // Still eligible to opt in (for harmonisation).
        assert!(eligible_for_opt_in(&f));
    }

    #[test]
    fn minimized_window_may_harmonize_policy_wise() {
        // Visibility of the overlay while minimized is the state
        // machine's job (titlebar.rs); policy itself allows it.
        let mut f = facts("notepad.exe");
        f.is_minimized = true;
        assert!(decide(true, &[entry("notepad.exe")], &f).harmonize());
    }

    #[test]
    fn setting_round_trip_and_lenient_parse() {
        let e = AllowlistEntry::new(
            "Notepad.EXE",
            Some("C:\\Windows\\System32\\notepad.exe"),
            true,
            false,
        );
        assert_eq!(
            e.to_setting(),
            "notepad.exe|c:/windows/system32/notepad.exe|harmonize"
        );
        assert_eq!(AllowlistEntry::parse_setting(&e.to_setting()), Some(e));
        assert_eq!(
            AllowlistEntry::parse_setting("calc.exe"),
            Some(AllowlistEntry::new("calc.exe", None, true, true))
        );
        assert_eq!(
            AllowlistEntry::parse_setting("calc.exe||tombol"),
            Some(AllowlistEntry::new("calc.exe", None, false, true))
        );
        for bad in [
            "",
            "notepad",
            ".exe",
            "a/b.exe",
            "calc.exe||terbang",
            "calc.exe|p|overlay|extra",
        ] {
            assert_eq!(AllowlistEntry::parse_setting(bad), None, "{bad:?}");
        }
    }
}
