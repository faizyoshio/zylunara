//! Dock launch targets: what a click on a Dock tile starts.
//!
//! Phase 2a ships a small set of safe built-in Windows apps. The model
//! (id, localized labels, command + args, placeholder glyph and tile
//! color) lives in core; the Windows layer only executes the command
//! through ShellExecuteW. No target here needs admin rights, touches
//! the registry, or starts anything destructive.

use crate::i18n::{self, Locale};
use crate::theme::Color;
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchTarget {
    /// Stable identifier, never a display string.
    pub id: &'static str,
    /// Executable name or shell URI handed to ShellExecuteW.
    pub command: &'static str,
    pub args: &'static [&'static str],
    /// Placeholder tile glyph (initials) until real icons exist.
    pub glyph: &'static str,
    /// Placeholder tile color, original to this project.
    pub tile_color: Color,
    /// Process image names that mean "this app is running", for the
    /// Dock running indicator. Lowercase, with `.exe`.
    pub process_names: &'static [&'static str],
}

impl LaunchTarget {
    /// Display label from i18n: the target id IS the i18n key
    /// (`app.explorer`, ...), so Dock and search never drift apart.
    pub fn label(&self, locale: Locale) -> Cow<'static, str> {
        i18n::t(locale, self.id)
    }
}

/// The Phase 2a default Dock contents, in display order.
pub const DEFAULT_TARGETS: &[LaunchTarget] = &[
    LaunchTarget {
        id: "app.explorer",
        command: "explorer.exe",
        args: &[],
        glyph: "Be",
        tile_color: Color::rgba(245, 176, 65, 255),
        process_names: &["zylunara-files.exe", "explorer.exe"],
    },
    LaunchTarget {
        id: "app.notepad",
        command: "notepad.exe",
        args: &[],
        glyph: "Ca",
        tile_color: Color::rgba(96, 165, 250, 255),
        process_names: &["notepad.exe"],
    },
    LaunchTarget {
        id: "app.calculator",
        command: "calc.exe",
        args: &[],
        glyph: "Ka",
        tile_color: Color::rgba(52, 199, 123, 255),
        process_names: &["calculatorapp.exe", "calculator.exe", "calc.exe"],
    },
    LaunchTarget {
        id: "app.settings",
        command: "ms-settings:",
        args: &[],
        glyph: "Pe",
        tile_color: Color::rgba(167, 139, 250, 255),
        process_names: &["systemsettings.exe"],
    },
];

/// One top-level window as reported by the platform layer: which
/// process owns it and what its title says. Core only matches; the
/// platform layer enumerates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningWindow {
    /// Process image name or full path, any case (e.g. from
    /// `QueryFullProcessImageNameW`).
    pub process_name: String,
    pub title: String,
}

fn normalize_process_name(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    base.trim().to_ascii_lowercase()
}

impl LaunchTarget {
    /// Does this window belong to the target? Process image name is
    /// the primary signal (case-insensitive, path-insensitive). As a
    /// fallback for shell-hosted apps whose process name is generic,
    /// an exact window-title match against either locale label counts —
    /// exact only, so a folder named "Berkas" or a document titled
    /// "Catatan — Notepad" never lights the wrong tile.
    pub fn matches_window(&self, window: &RunningWindow) -> bool {
        let process = normalize_process_name(&window.process_name);
        if self.process_names.contains(&process.as_str()) {
            return true;
        }
        let title = window.title.trim();
        !title.is_empty()
            && (title.eq_ignore_ascii_case(&self.label(Locale::Id))
                || title.eq_ignore_ascii_case(&self.label(Locale::En)))
    }
}

/// Running flags for a set of targets given the current top-level
/// windows, in target order. The platform layer calls this on a slow
/// timer and redraws the Dock only when the flags change.
pub fn running_flags(targets: &[LaunchTarget], windows: &[RunningWindow]) -> Vec<bool> {
    targets
        .iter()
        .map(|target| windows.iter().any(|w| target.matches_window(w)))
        .collect()
}

/// Exact-title match against any target label (either locale).
/// Used by the host NAMECHANGE pre-filter: a window renaming itself
/// to/from a Dock label is the only rename that can change running
/// flags for a known non-target process. Exact only, mirroring
/// [`LaunchTarget::matches_window`].
pub fn title_matches_any_target(targets: &[LaunchTarget], title: &str) -> bool {
    let title = title.trim();
    !title.is_empty()
        && targets.iter().any(|t| {
            title.eq_ignore_ascii_case(&t.label(Locale::Id))
                || title.eq_ignore_ascii_case(&t.label(Locale::En))
        })
}

/// Is this process image name/path a Dock target process?
pub fn is_target_process(targets: &[LaunchTarget], process_name: &str) -> bool {
    let process = normalize_process_name(process_name);
    targets
        .iter()
        .any(|t| t.process_names.contains(&process.as_str()))
}

/// Trailing-debounce gate for WinEvent-driven running-indicator
/// refreshes (Phase 9.1). Pure state machine over a monotonic ms
/// clock the host supplies; the host arms a one-shot timer for the
/// delay [`RunningRefreshGate::on_event`] returns.
///
/// Policy: refresh 200 ms after the last event (trailing), but at
/// most 1000 ms after the first event of a burst (max-wait), so a
/// sustained window churn still refreshes >= 1 Hz and a single
/// open/close lands in ~200 ms instead of the old <=2 s poll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunningRefreshGate {
    first_event_ms: Option<u64>,
    last_event_ms: u64,
    timer_armed_for_ms: Option<u64>,
}

pub const RUNNING_DEBOUNCE_MS: u64 = 200;
pub const RUNNING_MAX_WAIT_MS: u64 = 1000;

impl RunningRefreshGate {
    pub const fn new() -> Self {
        Self {
            first_event_ms: None,
            last_event_ms: 0,
            timer_armed_for_ms: None,
        }
    }

    /// Record an event at `now_ms`. Returns `Some(delay_ms)` when
    /// the host should (re)arm its one-shot timer, `None` when the
    /// already-armed timer fires soon enough.
    pub fn on_event(&mut self, now_ms: u64) -> Option<u64> {
        if self.first_event_ms.is_none() {
            self.first_event_ms = Some(now_ms);
        }
        self.last_event_ms = now_ms;
        let first = self.first_event_ms.unwrap_or(now_ms);
        let deadline = (now_ms + RUNNING_DEBOUNCE_MS).min(first + RUNNING_MAX_WAIT_MS);
        if self.timer_armed_for_ms == Some(deadline) {
            return None;
        }
        self.timer_armed_for_ms = Some(deadline);
        Some(deadline.saturating_sub(now_ms))
    }

    /// Timer fired at `now_ms`: true = run the refresh now and
    /// reset. False = a later event pushed the deadline out; the
    /// host re-arms via the delay from [`Self::pending_delay`].
    pub fn on_timer(&mut self, now_ms: u64) -> bool {
        match self.timer_armed_for_ms {
            Some(deadline) if now_ms + 1 >= deadline => {
                *self = Self::default();
                true
            }
            Some(_) => false,
            None => false,
        }
    }

    /// Delay until the armed deadline, if any (for re-arming after
    /// an early timer fire).
    pub fn pending_delay(&self, now_ms: u64) -> Option<u64> {
        self.timer_armed_for_ms
            .map(|deadline| deadline.saturating_sub(now_ms))
    }

    pub fn is_pending(&self) -> bool {
        self.first_event_ms.is_some()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

// ---------------------------------------------------------------------------
// DockEntry model (0.19.0): the Dock is no longer just the four
// built-ins. Entries come from three sources — built-in targets,
// installed-app candidates the host discovered (Start Menu etc.),
// and pinned ids persisted in settings — and core decides the
// default selection and running-state matching for all of them.
// ---------------------------------------------------------------------------

/// Hard cap on Dock entries (pinned + trailing built-ins).
pub const MAX_DOCK_ITEMS: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DockLaunch {
    /// Id of a built-in [`LaunchTarget`] (`app.explorer`, ...).
    Builtin(&'static str),
    /// Path handed to ShellExecuteW (a `.lnk`, an `.exe`, ...).
    Shell(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockEntry {
    /// Stable identifier: a built-in id, a candidate id, or
    /// `app.lnk:<path>` for a pinned shortcut. This is what
    /// `Settings::dock_pins` persists.
    pub id: String,
    pub title: String,
    pub launch: DockLaunch,
    /// File whose icon the host should extract, if any.
    pub icon_path: Option<String>,
    /// Real executable behind a shortcut, when known. Drives
    /// running-state matching for shell entries.
    pub target_path: Option<String>,
    /// Fallback tile glyph (initials) when no icon is available.
    pub glyph: String,
    pub tile_color: Color,
    /// Process image names that mean "running", lowercase `.exe`.
    pub process_names: Vec<String>,
    pub pinned: bool,
}

/// One installed app the host found, offered as a Dock candidate.
/// `launch_path` is what ShellExecuteW opens (usually a `.lnk`);
/// `target_path` is the executable behind it when the host could
/// resolve it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockCandidate {
    pub id: String,
    pub title: String,
    pub launch_path: String,
    pub target_path: Option<String>,
    pub usage_count: u32,
}

/// Neutral tile color for shell entries (original to this project).
const SHELL_TILE_COLOR: Color = Color::rgba(58, 58, 64, 255);

fn glyph_for_title(title: &str) -> String {
    title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect())
        .unwrap_or_else(|| "?".to_string())
}

/// Process basenames shared by unrelated apps (updaters,
/// installers, shell hosts). They must never enter a candidate
/// entry's `process_names`: Discord's `Update.exe` and Slack's
/// `Update.exe` are different programs, and matching either by
/// basename alone lights the wrong tile. Such entries still match
/// by exact target path / guarded subtree (see
/// [`DockEntry::matches_window`]).
const GENERIC_PROCESS_NAMES: &[&str] = &[
    "update.exe",
    "setup.exe",
    "install.exe",
    "installer.exe",
    "launcher.exe",
    "rundll32.exe",
    "explorer.exe",
    "applicationframehost.exe",
    "dllhost.exe",
    "svchost.exe",
];

/// Parent-folder names shared by many unrelated apps. A target
/// directly inside one of these (e.g.
/// `...\\AppData\\Local\\Programs\\Foo.exe`) must not claim the
/// whole subtree — every other app installed beside it would
/// count as "running". Exact-path matches still count.
const SHARED_PARENT_FOLDERS: &[&str] = &[
    "programs",
    "local",
    "roaming",
    "appdata",
    "temp",
    "windows",
    "system32",
    "program files",
    "program files (x86)",
    "users",
    "public",
];

fn path_basename(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

/// Normalize a Windows path for comparison: forward slashes,
/// lowercase, no trailing slash.
fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

impl DockEntry {
    pub fn from_target(t: &LaunchTarget, locale: Locale) -> Self {
        DockEntry {
            id: t.id.to_string(),
            title: t.label(locale).into_owned(),
            launch: DockLaunch::Builtin(t.id),
            icon_path: None,
            target_path: None,
            glyph: t.glyph.to_string(),
            tile_color: t.tile_color,
            process_names: t.process_names.iter().map(|s| s.to_string()).collect(),
            pinned: true,
        }
    }

    /// Does this window belong to the entry?
    ///
    /// Signals, in order: process basename in `process_names`
    /// (only when the entry has no `target_path`, or the window
    /// reports a bare process name with no path — a full path
    /// whose basename merely coincides with another install's
    /// executable must not match); process path exactly equal to
    /// `target_path`
    /// (case-insensitive); process path inside the subtree of
    /// `target_path`'s parent folder (updater-style installs like
    /// Discord, whose shortcut targets `Update.exe` but which runs
    /// from `app-<version>\Discord.exe`) — with guards so a broad
    /// parent (`C:\Program Files`, `C:\Windows\System32`, a drive
    /// root, anything shallower than 4 components) never claims
    /// every process under it. An exact window-title match against
    /// either locale label counts *only* for built-ins, whose
    /// labels are ours; a shell entry titled "Discord" must not
    /// light up for a browser tab or document with that title.
    pub fn matches_window(&self, w: &RunningWindow) -> bool {
        if self.basename_matches(&w.process_name) {
            return true;
        }
        if self.path_matches_target(&w.process_name) {
            return true;
        }
        if let DockLaunch::Builtin(id) = self.launch {
            let title = w.title.trim();
            if title.is_empty() {
                return false;
            }
            return match DEFAULT_TARGETS.iter().find(|t| t.id == id) {
                Some(target) => {
                    title.eq_ignore_ascii_case(&target.label(Locale::Id))
                        || title.eq_ignore_ascii_case(&target.label(Locale::En))
                }
                None => title.eq_ignore_ascii_case(self.title.trim()),
            };
        }
        false
    }

    /// Basename match against `process_names`, gated so a full
    /// process path can never match an entry that knows its real
    /// `target_path` by basename alone — that entry must match by
    /// exact path / subtree instead. Basename matching remains
    /// for entries without a target path (built-ins) and for
    /// windows reporting a bare process name (no separator).
    fn basename_matches(&self, process_name: &str) -> bool {
        if self.target_path.is_some() && process_name.contains(['\\', '/']) {
            return false;
        }
        let process = normalize_process_name(process_name);
        self.process_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&process))
    }

    /// Exact-path or guarded-subtree match of a process path
    /// against this entry's `target_path`.
    fn path_matches_target(&self, process_name: &str) -> bool {
        let Some(target) = &self.target_path else {
            return false;
        };
        if !process_name.contains(['\\', '/']) {
            return false;
        }
        let process_path = normalize_path(process_name);
        let target_path = normalize_path(target);
        if process_path == target_path {
            return true;
        }
        let Some((parent, _)) = target_path.rsplit_once('/') else {
            return false;
        };
        if matches!(
            parent,
            "c:/program files" | "c:/program files (x86)" | "c:/windows/system32"
        ) {
            return false;
        }
        // A shared parent folder (Programs, Local, Roaming, ...)
        // holds many unrelated apps; never claim its subtree.
        // `parent` is normalized (lowercase, forward slashes).
        let parent_name = parent.rsplit('/').next().unwrap_or(parent);
        if SHARED_PARENT_FOLDERS.contains(&parent_name) {
            return false;
        }
        // Drive root ("c:") and shallow folders are too broad to
        // claim a whole subtree; require at least 4 components
        // (e.g. c:/users/<user>/appdata/local/discord).
        if parent.split('/').filter(|c| !c.is_empty()).count() < 4 {
            return false;
        }
        process_path
            .strip_prefix(parent)
            .is_some_and(|rest| rest.starts_with('/'))
    }
}

/// Entry for an installed-app candidate. `pinned` starts `false`:
/// a candidate is not pinned until selection or a pin id says so.
pub fn entry_from_candidate(c: &DockCandidate) -> DockEntry {
    DockEntry {
        id: c.id.clone(),
        title: c.title.clone(),
        launch: DockLaunch::Shell(c.launch_path.clone()),
        // The shortcut itself, not the resolved target: the
        // shell serves the shortcut's real icon (custom icon /
        // index respected), while targets like Discord's
        // Update.exe carry a generic host icon (audit M2).
        icon_path: Some(c.launch_path.clone()),
        target_path: c.target_path.clone(),
        glyph: glyph_for_title(&c.title),
        tile_color: SHELL_TILE_COLOR,
        process_names: c
            .target_path
            .as_deref()
            .map(|target| normalize_process_name(path_basename(target)))
            .filter(|name| !GENERIC_PROCESS_NAMES.contains(&name.as_str()))
            .into_iter()
            .collect(),
        pinned: false,
    }
}

/// Rebuild a pinned entry from its persisted id: a built-in id, a
/// candidate id the host still knows, or `app.lnk:<path>` for a
/// shortcut whose candidate is gone (title from the file stem).
/// Anything else is `None` (stale pin; the host drops it).
/// The result is always `pinned: true`.
pub fn entry_from_pin_id(
    id: &str,
    locale: Locale,
    candidates: &[DockCandidate],
) -> Option<DockEntry> {
    if let Some(target) = DEFAULT_TARGETS.iter().find(|t| t.id == id) {
        return Some(DockEntry::from_target(target, locale));
    }
    if let Some(candidate) = candidates.iter().find(|c| c.id == id) {
        let mut entry = entry_from_candidate(candidate);
        entry.pinned = true;
        return Some(entry);
    }
    let path = id.strip_prefix("app.lnk:")?;
    if !is_valid_lnk_path(path) {
        return None;
    }
    let base = path_basename(path);
    let stem = match base.rsplit_once('.') {
        Some((stem, _ext)) if !stem.is_empty() => stem,
        _ => base,
    };
    Some(DockEntry {
        id: id.to_string(),
        title: stem.to_string(),
        launch: DockLaunch::Shell(path.to_string()),
        icon_path: Some(path.to_string()),
        target_path: None,
        glyph: glyph_for_title(stem),
        tile_color: SHELL_TILE_COLOR,
        process_names: Vec::new(),
        pinned: true,
    })
}

/// A persisted `app.lnk:` pin must name an absolute drive-letter
/// shortcut path (`C:\\...\\Foo.lnk` or `C:/.../Foo.lnk`,
/// extension case-insensitive). Bare names, UNC paths, and direct
/// `.exe`/`.bat`/other targets are rejected: the pin id comes
/// from a settings file the user (or another program) can edit,
/// and ShellExecuteW on an arbitrary executable path from it
/// would turn a stale pin into a launch vector.
fn is_valid_lnk_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || (bytes[2] != b'\\' && bytes[2] != b'/')
    {
        return false;
    }
    let base = path_basename(path);
    // Non-empty stem plus a `.lnk` extension (any case).
    base.len() > 4 && base[base.len() - 4..].eq_ignore_ascii_case(".lnk")
}

fn normalize_title(title: &str) -> String {
    title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Category name matches a normalized title exactly, or as a whole
/// leading word ("discord" matches "discord ptb", never
/// "discordia").
fn title_matches_category(normalized_title: &str, category: &str) -> bool {
    normalized_title == category
        || normalized_title
            .strip_prefix(category)
            .is_some_and(|rest| rest.starts_with(' '))
}

/// Titles that are never a real app worth a Dock slot: help /
/// readme / documentation / manual / website / release-notes /
/// uninstall shortcuts that installers scatter through the Start
/// Menu. Matched as whole words (or the "release notes" phrase)
/// on the normalized title, so "7-Zip Help" and "Uninstall Foo"
/// are junk but "HelpDesk" is not.
fn is_junk_title(normalized_title: &str) -> bool {
    const JUNK_WORDS: &[&str] = &[
        "help",
        "readme",
        "documentation",
        "manual",
        "website",
        "uninstall",
        "uninstaller",
    ];
    let tokens: Vec<&str> = normalized_title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    tokens.iter().any(|t| JUNK_WORDS.contains(t))
        || tokens.windows(2).any(|w| w == ["release", "notes"])
}

/// Default Dock when the user has never customized pins:
/// Berkas first; then one installed app per category (browser,
/// editor, chat, Steam, Spotify, Windows Terminal). Category
/// names are tried in priority order (names outer, candidates
/// inner), so Chrome wins the browser slot even when Firefox
/// comes first in host order; a candidate matches a name by
/// normalized title or by its target executable basename
/// (`chrome.exe`, `code.exe`, `wt.exe`, ...), so a shortcut
/// titled just "Chrome" or pointing at `chrome.exe` still
/// counts. Then remaining candidates *with usage* fill up to
/// `max_items - 3` (usage desc, title asc) — zero-usage apps
/// are never filled in alphabetically, and junk titles
/// (help/readme/uninstall/...) never take a slot. Finally
/// Catatan, Kalkulator, Pengaturan. Titles are deduped
/// (normalized), including against the built-ins, so a
/// "Notepad" shortcut never doubles Catatan. With no candidates
/// this is exactly the old four built-ins. `max_items` is
/// clamped to `4..=MAX_DOCK_ITEMS`; every entry is
/// `pinned: true`.
pub fn select_default_dock(
    candidates: &[DockCandidate],
    locale: Locale,
    max_items: usize,
) -> Vec<DockEntry> {
    // (title name, target executable basename) in priority order.
    const CATEGORIES: &[&[(&str, &str)]] = &[
        &[
            ("google chrome", "chrome.exe"),
            ("chrome", "chrome.exe"),
            ("microsoft edge", "msedge.exe"),
            ("mozilla firefox", "firefox.exe"),
            ("firefox", "firefox.exe"),
            ("brave", "brave.exe"),
            ("arc", "arc.exe"),
            ("opera", "opera.exe"),
            ("vivaldi", "vivaldi.exe"),
        ],
        &[("visual studio code", "code.exe"), ("cursor", "cursor.exe")],
        &[
            ("discord", "discord.exe"),
            ("telegram", "telegram.exe"),
            ("whatsapp", "whatsapp.exe"),
        ],
        &[("steam", "steam.exe")],
        &[("spotify", "spotify.exe")],
        &[
            ("windows terminal", "windowsterminal.exe"),
            ("windows terminal", "wt.exe"),
        ],
    ];
    let max_items = max_items.clamp(4, MAX_DOCK_ITEMS);
    // Slots before the three trailing built-ins.
    let budget = max_items - 3;

    let mut entries: Vec<DockEntry> = Vec::new();
    let mut used_titles: Vec<String> = DEFAULT_TARGETS
        .iter()
        .flat_map(|t| {
            [
                normalize_title(&t.label(Locale::Id)),
                normalize_title(&t.label(Locale::En)),
            ]
        })
        .collect();
    let mut used_ids: Vec<String> = Vec::new();

    entries.push(DockEntry::from_target(&DEFAULT_TARGETS[0], locale));

    let take = |candidate: &DockCandidate,
                entries: &mut Vec<DockEntry>,
                used_titles: &mut Vec<String>,
                used_ids: &mut Vec<String>| {
        let mut entry = entry_from_candidate(candidate);
        entry.pinned = true;
        used_titles.push(normalize_title(&candidate.title));
        used_ids.push(candidate.id.clone());
        entries.push(entry);
    };

    'categories: for category in CATEGORIES {
        if entries.len() >= budget {
            break;
        }
        // Names outer, candidates inner: priority order is real,
        // so a lower-priority browser listed first by the host
        // never beats Chrome. Per name, a title match wins over
        // an executable-basename match.
        for (name, exe) in *category {
            let eligible = |c: &&DockCandidate| {
                !used_ids.contains(&c.id)
                    && !used_titles.contains(&normalize_title(&c.title))
                    && !is_junk_title(&normalize_title(&c.title))
            };
            let found = candidates
                .iter()
                .find(|c| eligible(c) && title_matches_category(&normalize_title(&c.title), name))
                .or_else(|| {
                    candidates.iter().find(|c| {
                        eligible(c)
                            && c.target_path.as_deref().is_some_and(|target| {
                                path_basename(target).eq_ignore_ascii_case(exe)
                            })
                    })
                });
            if let Some(candidate) = found {
                take(candidate, &mut entries, &mut used_titles, &mut used_ids);
                continue 'categories;
            }
        }
    }

    if entries.len() < budget {
        // Fill only with apps the user actually uses: no
        // alphabetical zero-usage fill, no junk titles.
        let mut rest: Vec<&DockCandidate> = candidates
            .iter()
            .filter(|c| {
                !used_ids.contains(&c.id)
                    && c.usage_count > 0
                    && !is_junk_title(&normalize_title(&c.title))
            })
            .collect();
        rest.sort_by(|a, b| {
            b.usage_count
                .cmp(&a.usage_count)
                .then_with(|| normalize_title(&a.title).cmp(&normalize_title(&b.title)))
                .then_with(|| a.id.cmp(&b.id))
        });
        for candidate in rest {
            if entries.len() >= budget {
                break;
            }
            if used_titles.contains(&normalize_title(&candidate.title)) {
                continue;
            }
            take(candidate, &mut entries, &mut used_titles, &mut used_ids);
        }
    }

    for target in &DEFAULT_TARGETS[1..] {
        entries.push(DockEntry::from_target(target, locale));
    }
    entries
}

/// Running flags for Dock entries, in entry order.
pub fn running_flags_entries(entries: &[DockEntry], windows: &[RunningWindow]) -> Vec<bool> {
    entries
        .iter()
        .map(|entry| windows.iter().any(|w| entry.matches_window(w)))
        .collect()
}

/// Is this process image name/path relevant to any Dock entry?
/// Host pre-filter for WinEvent refreshes: basename match, or a
/// path that exact/subtree-matches an entry's target.
pub fn is_entry_process(entries: &[DockEntry], process_name: &str) -> bool {
    entries.iter().any(|entry| {
        entry.basename_matches(process_name) || entry.path_matches_target(process_name)
    })
}

/// Exact-title match against any *built-in* entry label (either
/// locale). Shell entries never match by title; see
/// [`DockEntry::matches_window`].
pub fn title_matches_any_entry(entries: &[DockEntry], title: &str) -> bool {
    let title = title.trim();
    !title.is_empty()
        && entries.iter().any(|entry| match entry.launch {
            DockLaunch::Builtin(id) => match DEFAULT_TARGETS.iter().find(|t| t.id == id) {
                Some(target) => {
                    title.eq_ignore_ascii_case(&target.label(Locale::Id))
                        || title.eq_ignore_ascii_case(&target.label(Locale::En))
                }
                None => title.eq_ignore_ascii_case(entry.title.trim()),
            },
            DockLaunch::Shell(_) => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn defaults_are_unique_and_complete() {
        let mut ids = HashSet::new();
        for target in DEFAULT_TARGETS {
            assert!(ids.insert(target.id), "duplicate id {}", target.id);
            assert!(!target.command.is_empty());
            assert!(!target.label(Locale::Id).is_empty());
            assert!(!target.label(Locale::En).is_empty());
            assert!(!target.glyph.is_empty());
        }
        assert_eq!(DEFAULT_TARGETS.len(), 4);
    }

    #[test]
    fn labels_follow_locale() {
        let calc = &DEFAULT_TARGETS[2];
        assert_eq!(calc.label(Locale::Id), "Kalkulator");
        assert_eq!(calc.label(Locale::En), "Calculator");
    }

    fn window(process: &str, title: &str) -> RunningWindow {
        RunningWindow {
            process_name: process.to_string(),
            title: title.to_string(),
        }
    }

    #[test]
    fn running_match_by_process_name() {
        let windows = vec![
            window(r"C:\Windows\System32\notepad.exe", "tanpa judul"),
            window("CalculatorApp.exe", "Calculator"),
            window("chrome.exe", "Kalkulator - Google Chrome"),
        ];
        let flags = running_flags(DEFAULT_TARGETS, &windows);
        // Explorer no, Notepad yes, Calculator yes, Settings no —
        // a browser tab titled "Kalkulator" must not count.
        assert_eq!(flags, [false, true, true, false]);
    }

    #[test]
    fn running_match_by_exact_title_fallback() {
        // Settings hosted by a generic frame process: exact title wins.
        let windows = vec![window("ApplicationFrameHost.exe", "Settings")];
        let flags = running_flags(DEFAULT_TARGETS, &windows);
        assert_eq!(flags, [false, false, false, true]);
        // Substring titles do not count.
        let windows = vec![window("ApplicationFrameHost.exe", "Settings - System")];
        assert_eq!(running_flags(DEFAULT_TARGETS, &windows), [false; 4]);
    }

    #[test]
    fn running_flags_empty_windows_all_false() {
        assert_eq!(running_flags(DEFAULT_TARGETS, &[]), [false; 4]);
        assert!(running_flags(&[], &[window("notepad.exe", "")]).is_empty());
    }

    #[test]
    fn title_matches_any_target_is_exact() {
        assert!(title_matches_any_target(DEFAULT_TARGETS, "Kalkulator"));
        assert!(title_matches_any_target(DEFAULT_TARGETS, " settings "));
        assert!(!title_matches_any_target(
            DEFAULT_TARGETS,
            "Kalkulator - Chrome"
        ));
        assert!(!title_matches_any_target(DEFAULT_TARGETS, ""));
        assert!(!title_matches_any_target(&[], "Kalkulator"));
        assert!(is_target_process(
            DEFAULT_TARGETS,
            r"C:\Windows\notepad.exe"
        ));
        assert!(!is_target_process(DEFAULT_TARGETS, "chrome.exe"));
    }

    #[test]
    fn refresh_gate_debounce_and_max_wait() {
        let mut gate = RunningRefreshGate::new();
        assert!(!gate.is_pending());
        assert_eq!(gate.on_event(0), Some(200));
        // Same deadline: no re-arm needed.
        assert_eq!(gate.on_event(0), None);
        // Later event pushes trailing deadline.
        assert_eq!(gate.on_event(150), Some(200));
        assert!(!gate.on_timer(200));
        assert_eq!(gate.pending_delay(200), Some(150));
        assert!(gate.on_timer(350));
        assert!(!gate.is_pending());
        assert!(!gate.on_timer(400));
        // Sustained storm: max-wait caps at first + 1000.
        let mut gate = RunningRefreshGate::new();
        let mut now = 0;
        let mut last_delay = gate.on_event(now);
        while now < 900 {
            now += 150;
            last_delay = gate.on_event(now);
        }
        assert_eq!(last_delay, Some(100)); // deadline 1000, now 900
        assert!(gate.on_timer(1000));
    }

    fn candidate(id: &str, title: &str, usage: u32) -> DockCandidate {
        DockCandidate {
            id: id.to_string(),
            title: title.to_string(),
            launch_path: format!(r"C:\Start Menu\{title}.lnk"),
            target_path: Some(format!(r"C:\Apps\{title}\{title}.exe")),
            usage_count: usage,
        }
    }

    fn titles(entries: &[DockEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.title.as_str()).collect()
    }

    #[test]
    fn select_default_dock_categories_then_builtins() {
        let candidates = vec![
            candidate("c.spotify", "Spotify", 100),
            candidate("c.chrome", "Google Chrome", 1),
            candidate("c.discord", "Discord", 5),
            candidate("c.code", "Visual Studio Code", 5),
            candidate("c.steam", "Steam", 5),
            candidate("c.random", "Random App", 999),
            candidate("c.edge", "Microsoft Edge", 50),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, MAX_DOCK_ITEMS);
        assert_eq!(
            titles(&entries),
            [
                "Berkas",
                "Google Chrome",
                "Visual Studio Code",
                "Discord",
                "Steam",
                "Spotify",
                // Fill slot: highest usage among the rest.
                "Random App",
                "Catatan",
                "Kalkulator",
                "Pengaturan",
            ]
        );
        assert!(entries.iter().all(|e| e.pinned));
        assert_eq!(entries[0].launch, DockLaunch::Builtin("app.explorer"));
        assert!(matches!(entries[1].launch, DockLaunch::Shell(_)));
        // Edge lost the browser slot to Chrome (higher priority
        // name) and the fill slot to Random App.
        assert!(!titles(&entries).contains(&"Microsoft Edge"));
    }

    #[test]
    fn select_default_dock_fallback_is_old_four_builtins() {
        for max in [0, 4, MAX_DOCK_ITEMS, 100] {
            let entries = select_default_dock(&[], Locale::Id, max);
            assert_eq!(
                titles(&entries),
                ["Berkas", "Catatan", "Kalkulator", "Pengaturan"],
                "max={max}"
            );
            assert!(entries.iter().all(|e| e.pinned));
        }
        // max_items=4 leaves no room for candidates at all.
        let entries =
            select_default_dock(&[candidate("c.chrome", "Google Chrome", 10)], Locale::En, 4);
        assert_eq!(
            titles(&entries),
            ["File Explorer", "Notepad", "Calculator", "Settings"]
        );
        // Cap: never more than MAX_DOCK_ITEMS.
        let many: Vec<DockCandidate> = (0..30)
            .map(|i| candidate(&format!("c.{i}"), &format!("App {i}"), i))
            .collect();
        assert_eq!(
            select_default_dock(&many, Locale::Id, 100).len(),
            MAX_DOCK_ITEMS
        );
    }

    #[test]
    fn select_default_dock_usage_fill_and_dedupe() {
        let candidates = vec![
            candidate("c.zeta", "Zeta", 10),
            candidate("c.alpha", "alpha", 10),
            candidate("c.beta", "Beta", 30),
            // Duplicate normalized title: only the first survives.
            candidate("c.beta2", " BETA ", 99),
            // Built-in title duplicate never doubles Catatan.
            candidate("c.notepad", "Notepad", 99),
            candidate("c.gamma", "Gamma", 1),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, 8);
        // Budget 5 before trailing built-ins: Berkas + 4 fills,
        // usage desc then title asc; the BETA dupe is skipped even
        // at usage 99 because Beta (earlier in usage order... no:
        // BETA sorts first at 99 and takes the title, Beta is the
        // duplicate that gets skipped).
        assert_eq!(
            titles(&entries),
            [
                "Berkas",
                " BETA ",
                "alpha",
                "Zeta",
                "Gamma",
                "Catatan",
                "Kalkulator",
                "Pengaturan",
            ]
        );
    }

    #[test]
    fn category_match_is_whole_word_prefix() {
        // "Discordia" is not Discord; "Discord PTB" is.
        let candidates = vec![
            candidate("c.discordia", "Discordia", 100),
            candidate("c.ptb", "Discord PTB", 1),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, 6);
        assert_eq!(entries[1].title, "Discord PTB");
        // Firefox without the Mozilla prefix still counts as browser.
        let entries = select_default_dock(
            &[candidate("c.ff", "Firefox", 1)],
            Locale::Id,
            MAX_DOCK_ITEMS,
        );
        assert_eq!(entries[1].title, "Firefox");
    }

    #[test]
    fn category_priority_beats_host_order_and_bare_chrome_matches() {
        // Firefox first (and most used), Edge second, Chrome
        // last: Chrome still wins the browser slot. max 5 leaves
        // room for exactly one candidate, so no fill interferes.
        let candidates = vec![
            candidate("c.firefox", "Mozilla Firefox", 100),
            candidate("c.edge", "Microsoft Edge", 50),
            candidate("c.chrome", "Google Chrome", 1),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, 5);
        assert_eq!(
            titles(&entries),
            [
                "Berkas",
                "Google Chrome",
                "Catatan",
                "Kalkulator",
                "Pengaturan"
            ]
        );
        // Bare "Chrome" title (no target to match by exe) counts.
        let bare = DockCandidate {
            target_path: None,
            ..candidate("c.bare", "Chrome", 0)
        };
        let entries = select_default_dock(
            &[candidate("c.firefox", "Firefox", 100), bare],
            Locale::Id,
            5,
        );
        assert_eq!(entries[1].title, "Chrome");
    }

    #[test]
    fn category_matches_target_executable_basename() {
        // Title says nothing useful; the target exe does
        // (case-insensitive basename). Chrome.exe beats the
        // Firefox title because "google chrome" is tried first.
        let web = DockCandidate {
            target_path: Some(r"C:\Program Files\Google\Chrome\Application\CHROME.EXE".to_string()),
            ..candidate("c.web", "Web", 0)
        };
        let entries = select_default_dock(
            &[candidate("c.firefox", "Firefox", 100), web],
            Locale::Id,
            5,
        );
        assert_eq!(entries[1].title, "Web");
        // code.exe / wt.exe map to editor / terminal categories.
        let editor = DockCandidate {
            target_path: Some(r"C:\Users\M\AppData\Local\Programs\Code\Code.exe".into()),
            ..candidate("c.editor", "Editor", 0)
        };
        let term = DockCandidate {
            target_path: Some(r"C:\Users\M\AppData\Local\Microsoft\WindowsApps\wt.exe".into()),
            ..candidate("c.term", "Terminal", 0)
        };
        let entries = select_default_dock(&[term, editor], Locale::Id, 6);
        // Editor category comes before terminal in priority order.
        assert_eq!(
            titles(&entries),
            [
                "Berkas",
                "Editor",
                "Terminal",
                "Catatan",
                "Kalkulator",
                "Pengaturan"
            ]
        );
    }

    #[test]
    fn fill_skips_zero_usage_and_junk_titles() {
        // Zero-usage everything: no alphabetical fill at all.
        let candidates = vec![
            candidate("c.help", "7-Zip Help", 0),
            candidate("c.zip", "7-Zip", 0),
            candidate("c.aaa", "AAA App", 0),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, MAX_DOCK_ITEMS);
        assert_eq!(
            titles(&entries),
            ["Berkas", "Catatan", "Kalkulator", "Pengaturan"]
        );
        // Junk is excluded even with usage; real used apps fill
        // in usage order.
        let candidates = vec![
            candidate("c.help", "Foo Help", 99),
            candidate("c.uninstall", "Uninstall Foo", 99),
            candidate("c.notes", "Bar Release Notes", 99),
            candidate("c.readme", "Readme", 99),
            candidate("c.website", "Foo Website", 99),
            candidate("c.beta", "Beta App", 5),
            candidate("c.alpha", "Alpha App", 10),
            candidate("c.zero", "Zero App", 0),
        ];
        let entries = select_default_dock(&candidates, Locale::Id, MAX_DOCK_ITEMS);
        assert_eq!(
            titles(&entries),
            [
                "Berkas",
                "Alpha App",
                "Beta App",
                "Catatan",
                "Kalkulator",
                "Pengaturan"
            ]
        );
    }

    #[test]
    fn entry_from_candidate_fields() {
        let c = DockCandidate {
            id: "app.lnk:C:\\x\\Discord.lnk".to_string(),
            title: "Discord".to_string(),
            launch_path: r"C:\x\Discord.lnk".to_string(),
            target_path: Some(r"C:\Users\M\AppData\Local\Discord\Update.exe".to_string()),
            usage_count: 3,
        };
        let entry = entry_from_candidate(&c);
        assert_eq!(
            entry.launch,
            DockLaunch::Shell(r"C:\x\Discord.lnk".to_string())
        );
        // Icon comes from the shortcut, never Update.exe.
        assert_eq!(entry.icon_path.as_deref(), Some(r"C:\x\Discord.lnk"));
        assert_eq!(entry.glyph, "D");
        assert_eq!(entry.tile_color, Color::rgba(58, 58, 64, 255));
        // `Update.exe` is a generic updater basename shared with
        // other apps: it must not enter `process_names` (running
        // state comes from the target path instead).
        assert!(entry.process_names.is_empty());
        assert!(!entry.pinned);
        // No target: icon falls back to the launch path, no
        // process names to match on.
        let c = DockCandidate {
            target_path: None,
            ..c
        };
        let entry = entry_from_candidate(&c);
        assert_eq!(entry.icon_path.as_deref(), Some(r"C:\x\Discord.lnk"));
        assert!(entry.process_names.is_empty());
    }

    #[test]
    fn entry_from_pin_id_sources() {
        let candidates = vec![candidate("c.chrome", "Google Chrome", 1)];
        // Built-in id.
        let entry = entry_from_pin_id("app.calculator", Locale::Id, &candidates).unwrap();
        assert_eq!(entry.title, "Kalkulator");
        assert_eq!(entry.launch, DockLaunch::Builtin("app.calculator"));
        assert!(entry.pinned);
        // Candidate id.
        let entry = entry_from_pin_id("c.chrome", Locale::Id, &candidates).unwrap();
        assert_eq!(entry.title, "Google Chrome");
        assert!(entry.pinned);
        // Shortcut pin without a candidate: title from file stem.
        let entry = entry_from_pin_id(
            r"app.lnk:C:\Users\M\Start Menu\Foo Bar.lnk",
            Locale::Id,
            &[],
        )
        .unwrap();
        assert_eq!(entry.title, "Foo Bar");
        assert_eq!(
            entry.launch,
            DockLaunch::Shell(r"C:\Users\M\Start Menu\Foo Bar.lnk".to_string())
        );
        assert_eq!(
            entry.icon_path.as_deref(),
            Some(r"C:\Users\M\Start Menu\Foo Bar.lnk")
        );
        assert!(entry.pinned);
        // Unknown / empty pins are stale.
        assert!(entry_from_pin_id("app.unknown", Locale::Id, &candidates).is_none());
        assert!(entry_from_pin_id("app.lnk:", Locale::Id, &[]).is_none());
        assert!(entry_from_pin_id("", Locale::Id, &[]).is_none());
        // Forward slashes and an uppercase extension are fine.
        let entry = entry_from_pin_id("app.lnk:D:/Apps/Foo Bar.LNK", Locale::Id, &[]).unwrap();
        assert_eq!(entry.title, "Foo Bar");
        // Bare names, UNC paths, drive-relative paths, and direct
        // executable/batch targets are not valid shortcut pins.
        for bad in [
            "app.lnk:Foo.lnk",
            r"app.lnk:\\server\share\Foo.lnk",
            r"app.lnk:C:Foo.lnk",
            r"app.lnk:C:\Apps\Foo.exe",
            r"app.lnk:C:\Apps\Foo.bat",
            r"app.lnk:C:\Apps\Foo.lnk.exe",
            r"app.lnk:C:\.lnk",
            r"app.lnk:relative\Foo.lnk",
        ] {
            assert!(
                entry_from_pin_id(bad, Locale::Id, &[]).is_none(),
                "must reject {bad}"
            );
        }
    }

    #[test]
    fn running_match_no_false_positives() {
        // Generic basenames never enter process_names; a specific
        // one does.
        for generic in GENERIC_PROCESS_NAMES {
            let c = DockCandidate {
                target_path: Some(format!(r"C:\Apps\Foo\{generic}")),
                ..candidate("c.foo", "Foo", 0)
            };
            assert!(
                entry_from_candidate(&c).process_names.is_empty(),
                "{generic} must be excluded"
            );
        }
        let c = DockCandidate {
            target_path: Some(r"C:\Program Files\Google\Chrome\Application\chrome.exe".into()),
            ..candidate("c.chrome", "Google Chrome", 0)
        };
        let chrome = entry_from_candidate(&c);
        assert_eq!(chrome.process_names, ["chrome.exe"]);
        // Exact target path matches; the same basename from a
        // different install does not; a bare name still does.
        assert!(chrome.matches_window(&window(
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            ""
        )));
        assert!(!chrome.matches_window(&window(r"D:\Other\chrome.exe", "")));
        assert!(chrome.matches_window(&window("chrome.exe", "")));
        assert!(!is_entry_process(
            std::slice::from_ref(&chrome),
            r"D:\Other\chrome.exe"
        ));

        // Discord's Update.exe must not light up for Slack's.
        let c = DockCandidate {
            target_path: Some(r"C:\Users\M\AppData\Local\Discord\Update.exe".into()),
            ..candidate("c.discord", "Discord", 0)
        };
        let discord = entry_from_candidate(&c);
        assert!(!discord.matches_window(&window(r"C:\Users\M\AppData\Local\Slack\Update.exe", "")));
        assert!(discord.matches_window(&window(r"C:\Users\M\AppData\Local\Discord\Update.exe", "")));

        // A target directly in a shared folder (Local\\Programs)
        // claims neither siblings nor their subtrees; exact path
        // still matches.
        let c = DockCandidate {
            target_path: Some(r"C:\Users\M\AppData\Local\Programs\Foo.exe".into()),
            ..candidate("c.foo", "Foo", 0)
        };
        let foo = entry_from_candidate(&c);
        assert!(!foo.matches_window(&window(
            r"C:\Users\M\AppData\Local\Programs\Bar\Bar.exe",
            ""
        )));
        assert!(!foo.matches_window(&window(r"C:\Users\M\AppData\Local\Programs\Other.exe", "")));
        assert!(foo.matches_window(&window(r"C:\Users\M\AppData\Local\Programs\Foo.exe", "")));
    }

    #[test]
    fn matches_window_subtree_and_guards() {
        let c = DockCandidate {
            id: "c.discord".to_string(),
            title: "Discord".to_string(),
            launch_path: r"C:\x\Discord.lnk".to_string(),
            target_path: Some(r"C:\Users\Mason\AppData\Local\Discord\Update.exe".to_string()),
            usage_count: 0,
        };
        let entry = entry_from_candidate(&c);
        // Updater-style: real process lives in a versioned subfolder.
        assert!(entry.matches_window(&window(
            r"C:\Users\Mason\AppData\Local\Discord\app-1.0.9012\Discord.exe",
            "Discord"
        )));
        // Exact target path matches too.
        assert!(entry.matches_window(&window(
            r"c:\users\mason\appdata\local\discord\update.exe",
            ""
        )));
        // Sibling folder does not.
        assert!(!entry.matches_window(&window(
            r"C:\Users\Mason\AppData\Local\DiscordPTB\app-1.0\Discord.exe",
            "Discord"
        )));

        // Guard: a Program Files parent must not claim other apps.
        let c = DockCandidate {
            target_path: Some(r"C:\Program Files\Discord\Update.exe".to_string()),
            ..c.clone()
        };
        let entry = entry_from_candidate(&c);
        assert!(!entry.matches_window(&window(r"C:\Program Files\Other\Discord.exe", "Discord")));
        assert!(!entry.matches_window(&window(
            r"C:\Program Files\Discord\app-1.0\Discord.exe",
            "Discord"
        )));
        // ...but the exact target still matches there.
        assert!(entry.matches_window(&window(r"C:\Program Files\Discord\Update.exe", "")));
    }

    #[test]
    fn shell_entry_never_matches_by_title() {
        let entry = entry_from_candidate(&candidate("c.discord", "Discord", 0));
        assert!(!entry.matches_window(&window("chrome.exe", "Discord")));
        assert!(!title_matches_any_entry(
            std::slice::from_ref(&entry),
            "Discord"
        ));
        // Built-ins still match by exact label, either locale.
        let builtin = DockEntry::from_target(&DEFAULT_TARGETS[3], Locale::Id);
        assert!(builtin.matches_window(&window("ApplicationFrameHost.exe", "Settings")));
        assert!(title_matches_any_entry(&[entry, builtin], "Pengaturan"));
        // Exact target path and a bare process name still light
        // the shell entry; the same basename under a different
        // install path does not (basename is gated when a target
        // path is known).
        let entry = entry_from_candidate(&candidate("c.discord", "Discord", 0));
        assert!(entry.matches_window(&window(r"C:\Apps\Discord\Discord.exe", "whatever")));
        assert!(entry.matches_window(&window("discord.exe", "whatever")));
        assert!(!entry.matches_window(&window(r"D:\Apps\Discord\Discord.exe", "whatever")));
        assert!(is_entry_process(&[entry], "discord.exe"));
        assert!(!is_entry_process(
            &[entry_from_candidate(&candidate("c.x", "Xyz", 0))],
            "chrome.exe"
        ));
    }

    #[test]
    fn running_flags_entries_order() {
        let entries = select_default_dock(
            &[candidate("c.chrome", "Google Chrome", 1)],
            Locale::Id,
            MAX_DOCK_ITEMS,
        );
        let windows = vec![
            window(r"C:\Apps\Google Chrome\Google Chrome.exe", "tab"),
            window("notepad.exe", "Catatan"),
        ];
        let flags = running_flags_entries(&entries, &windows);
        assert_eq!(flags.len(), entries.len());
        assert!(!flags[0], "Berkas not running");
        assert!(flags[1], "Chrome running");
        // Catatan is second-to-last group start: index len-3.
        assert!(flags[entries.len() - 3], "Catatan running");
        assert!(!flags[entries.len() - 1], "Pengaturan not running");
    }
}
