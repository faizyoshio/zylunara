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
}
