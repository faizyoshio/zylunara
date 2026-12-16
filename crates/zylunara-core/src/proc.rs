//! Process monitor model (Phase 7 activity monitor).
//!
//! The Windows layer enumerates processes (Toolhelp / `NtQuerySystemInformation`
//! / PDH, its choice) and hands this module plain [`ProcSample`] snapshots.
//! Everything here is a pure function over those snapshots: CPU% math,
//! sorting, filtering, the never-killable protection policy, the system
//! summary, and locale-aware formatting. No Win32, no I/O — unit-testable
//! on any OS.
//!
//! CPU% convention (decided): **normalized to 0–100 across all logical
//! CPUs**, like Windows Task Manager. One fully busy logical CPU on an
//! 8-core machine reads 12.5%, and 100% means every logical CPU was busy
//! for the whole sampling interval. Per-process percentages therefore sum
//! to (approximately) the system total from [`system_cpu_percent`].

use std::cmp::Ordering;
use std::collections::HashMap;

use crate::i18n::Locale;

/// One process as observed in a single enumeration snapshot.
///
/// `cpu_time_ms` is cumulative kernel + user CPU time since process start
/// (e.g. from `GetProcessTimes`, converted from 100 ns ticks to ms). It is
/// only ever used as a delta between two snapshots; its absolute value is
/// meaningless for display.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcSample {
    pub pid: u32,
    /// Executable file name, e.g. `notepad.exe`. A full image path is also
    /// accepted everywhere a name is consumed; only the base name is used
    /// for display-side matching (see [`protected_reason`] for the one
    /// place the directory part matters).
    pub name: String,
    /// Cumulative kernel + user CPU time, milliseconds.
    pub cpu_time_ms: u64,
    /// Working set size, bytes.
    pub working_set_bytes: u64,
    pub threads: u32,
    pub handles: u32,
    /// Owning user, e.g. `MASON-PC\Mason` or `SYSTEM`. May be empty when
    /// the platform layer could not resolve it.
    pub user: String,
    /// Process creation time as raw FILETIME ticks (100 ns since
    /// 1601), 0 when unknown. Together with the PID this identifies a
    /// process *instance*: a reused PID has a different creation time.
    /// The kill path re-reads it from the opened handle and refuses to
    /// terminate when it differs from the confirmed row (audit M3).
    pub creation_time_ticks: u64,
}

/// One display row: a [`ProcSample`] plus its computed CPU percentage.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcRow {
    pub pid: u32,
    pub name: String,
    pub cpu_time_ms: u64,
    pub working_set_bytes: u64,
    pub threads: u32,
    pub handles: u32,
    pub user: String,
    /// Creation-time ticks copied from the sample; see
    /// [`ProcSample::creation_time_ticks`].
    pub creation_time_ticks: u64,
    /// Normalized CPU usage over the sampling interval, 0.0–100.0 across
    /// all logical CPUs (see module docs). `None` when it cannot be known
    /// yet: first time this PID is seen, PID reuse detected, or a zero
    /// sampling interval. Render `None` as "—" via [`format_percent`],
    /// never as 0% — 0% is a real measurement, `None` is "no data".
    pub cpu_percent: Option<f64>,
}

impl ProcRow {
    /// Build a row from a sample with an already-known CPU percentage.
    pub fn from_sample(sample: &ProcSample, cpu_percent: Option<f64>) -> ProcRow {
        ProcRow {
            pid: sample.pid,
            name: sample.name.clone(),
            cpu_time_ms: sample.cpu_time_ms,
            working_set_bytes: sample.working_set_bytes,
            threads: sample.threads,
            handles: sample.handles,
            user: sample.user.clone(),
            creation_time_ticks: sample.creation_time_ticks,
            cpu_percent,
        }
    }
}

/// Lowercased base name of an executable name or path, with a single
/// trailing `.exe` removed: `C:\Windows\System32\LSASS.EXE` → `lsass`,
/// `Registry` → `registry`, `lsass.exe.exe` → `lsass.exe` (an impostor
/// name, deliberately not equal to `lsass`).
fn base_name_key(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let lowered = base
        .trim()
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase();
    match lowered.strip_suffix(".exe") {
        Some(stripped) => stripped.to_string(),
        None => lowered,
    }
}

/// Turn two snapshots into display rows, preserving `curr` order.
///
/// `wall_delta_ms` is the elapsed wall-clock time between the snapshots
/// and `logical_cpus` the number of logical processors; together they are
/// the denominator of the normalized percentage:
///
/// ```text
/// cpu_percent = (curr.cpu_time_ms - prev.cpu_time_ms) * 100
///               / (wall_delta_ms * logical_cpus)        clamped to 0..=100
/// ```
///
/// `cpu_percent` is `None` (no data, not zero) when:
/// - the PID was not present in `prev` (first sample of that process),
/// - `cpu_time_ms` decreased, or the executable name changed, for the
///   same PID — both mean the PID was reused by a new process and the
///   delta would be garbage,
/// - `wall_delta_ms` or `logical_cpus` is zero.
///
/// Duplicate PIDs inside `prev` (should not happen from a real snapshot)
/// keep the first occurrence.
pub fn compute_rows(
    prev: &[ProcSample],
    curr: &[ProcSample],
    wall_delta_ms: u64,
    logical_cpus: u32,
) -> Vec<ProcRow> {
    let mut prev_by_pid: HashMap<u32, &ProcSample> = HashMap::with_capacity(prev.len());
    for sample in prev {
        prev_by_pid.entry(sample.pid).or_insert(sample);
    }

    let capacity_ms = wall_delta_ms as f64 * logical_cpus as f64;

    curr.iter()
        .map(|sample| {
            let cpu_percent = prev_by_pid.get(&sample.pid).and_then(|before| {
                if capacity_ms <= 0.0 {
                    return None;
                }
                // PID-reuse guards: a live process's cumulative CPU time
                // never goes backwards and its image name never changes.
                if sample.cpu_time_ms < before.cpu_time_ms {
                    return None;
                }
                if base_name_key(&sample.name) != base_name_key(&before.name) {
                    return None;
                }
                // Same PID and name but a different creation time is
                // still a different process instance (PID reuse).
                if sample.creation_time_ticks != 0
                    && before.creation_time_ticks != 0
                    && sample.creation_time_ticks != before.creation_time_ticks
                {
                    return None;
                }
                let delta_ms = (sample.cpu_time_ms - before.cpu_time_ms) as f64;
                let percent = delta_ms * 100.0 / capacity_ms;
                if percent.is_finite() {
                    Some(percent.clamp(0.0, 100.0))
                } else {
                    None
                }
            });
            ProcRow::from_sample(sample, cpu_percent)
        })
        .collect()
}

/// Column a process list can be sorted by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcSort {
    Cpu,
    Memory,
    Name,
    Pid,
    Threads,
    User,
}

/// Sort rows in place by `sort`, ascending or descending.
///
/// - [`ProcSort::Cpu`] rows with `cpu_percent: None` (no data yet) always
///   sort last, in both directions — "unknown" is not "zero".
/// - [`ProcSort::Name`] compares case-insensitively on the base name.
/// - Ties are broken deterministically by name (ascending), then PID
///   (ascending), regardless of direction, so equal rows never jitter
///   between refreshes.
pub fn sort_rows(rows: &mut [ProcRow], sort: ProcSort, ascending: bool) {
    rows.sort_by(|a, b| {
        let primary = match sort {
            ProcSort::Cpu => match (a.cpu_percent, b.cpu_percent) {
                (Some(x), Some(y)) => directed(x.total_cmp(&y), ascending),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
            ProcSort::Memory => directed(a.working_set_bytes.cmp(&b.working_set_bytes), ascending),
            ProcSort::Name => directed(
                base_name_key(&a.name).cmp(&base_name_key(&b.name)),
                ascending,
            ),
            ProcSort::Pid => directed(a.pid.cmp(&b.pid), ascending),
            ProcSort::Threads => directed(a.threads.cmp(&b.threads), ascending),
            // Unknown owner (empty) always sorts last, both ways:
            // "could not resolve" is not an account name.
            ProcSort::User => match (a.user.is_empty(), b.user.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => directed(
                    a.user
                        .to_ascii_lowercase()
                        .cmp(&b.user.to_ascii_lowercase()),
                    ascending,
                ),
            },
        };
        primary
            .then_with(|| base_name_key(&a.name).cmp(&base_name_key(&b.name)))
            .then_with(|| a.pid.cmp(&b.pid))
    });
}

fn directed(ordering: Ordering, ascending: bool) -> Ordering {
    if ascending {
        ordering
    } else {
        ordering.reverse()
    }
}

/// Rows whose name contains `query` (case-insensitive substring of the
/// full name as stored) or whose decimal PID contains `query`.
///
/// The query is trimmed; an empty query returns every row. Order is
/// preserved. Matching is substring, so `12` matches PIDs 12, 123 and 912
/// alike — that is the expected behaviour for a live search box.
pub fn filter_rows<'a>(rows: &'a [ProcRow], query: &str) -> Vec<&'a ProcRow> {
    let needle = query.trim().to_ascii_lowercase();
    if needle.is_empty() {
        return rows.iter().collect();
    }
    rows.iter()
        .filter(|row| {
            row.name.to_ascii_lowercase().contains(&needle)
                || row.user.to_ascii_lowercase().contains(&needle)
                || row.pid.to_string().contains(&needle)
        })
        .collect()
}

/// Why a process must never be offered a "kill" action.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtectedReason {
    /// PID 0, the System Idle Process.
    SystemIdle,
    /// PID 4, the System process.
    System,
    /// A critical Windows system process (smss, csrss, wininit, winlogon,
    /// services, lsass, dwm, conhost, the shell-experience hosts, the
    /// Defender/antimalware services, Registry, Memory Compression,
    /// Secure System, …). Ending one bugchecks, force-logs-off, or
    /// blinds the machine.
    CriticalSystemProcess,
    /// `svchost.exe`, the generic service host. Protected as a class
    /// (decided): this model cannot tell which services a given host
    /// carries, and ending one can take down grouped critical services
    /// (networking, audio, Windows Update, …) with no warning. Users who
    /// really need to stop a service should use the Services console.
    ServiceHost,
    /// A Zylunara process: this monitor itself, the shell, the file
    /// manager, another built-in app — any `zylunara*.exe` (verified
    /// against the install directory when a full path is known).
    OwnProcess,
    /// The Windows shell process (`explorer.exe`); killing it from
    /// inside the replacement shell would strand the desktop.
    ShellProcess,
}

impl ProtectedReason {
    /// Short user-facing explanation, for a disabled kill button's tooltip.
    pub fn label(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (ProtectedReason::SystemIdle, Locale::Id) => "Proses idle sistem",
            (ProtectedReason::SystemIdle, Locale::En) => "System idle process",
            (ProtectedReason::System, Locale::Id) => "Proses sistem Windows",
            (ProtectedReason::System, Locale::En) => "Windows system process",
            (ProtectedReason::CriticalSystemProcess, Locale::Id) => "Proses sistem kritis Windows",
            (ProtectedReason::CriticalSystemProcess, Locale::En) => {
                "Critical Windows system process"
            }
            (ProtectedReason::ServiceHost, Locale::Id) => "Host layanan Windows (svchost)",
            (ProtectedReason::ServiceHost, Locale::En) => "Windows service host (svchost)",
            (ProtectedReason::OwnProcess, Locale::Id) => "Proses Zylunara sendiri",
            (ProtectedReason::OwnProcess, Locale::En) => "Zylunara's own process",
            (ProtectedReason::ShellProcess, Locale::Id) => "Proses shell Windows",
            (ProtectedReason::ShellProcess, Locale::En) => "Windows shell process",
        }
    }
}

/// Whether name-based protection applies to `name`.
///
/// A bare file name (`lsass.exe`) always qualifies — that is what a
/// process snapshot normally carries, and failing safe is right there.
/// But when the caller passes a full path, some directory segment must
/// look like a Windows system location: `System32`/`SysWOW64` for most
/// critical processes, `SystemApps` for the shell-experience hosts,
/// `Windows` for `explorer.exe` (which lives directly in the Windows
/// directory), and `Windows Defender` for `MsMpEng.exe` and friends
/// (which live under Program Files / ProgramData). An impostor at
/// `C:\Users\Mason\Downloads\lsass.exe` has none of those segments
/// and is exactly the kind of process the user may need to kill, so it
/// is *not* protected by name. (PID-based protection — 0, 4, own —
/// applies regardless of path.)
fn name_protection_applies(name: &str) -> bool {
    if !name.contains(['\\', '/']) {
        return true;
    }
    name.split(['\\', '/']).any(|segment| {
        matches!(
            segment.trim().to_ascii_lowercase().as_str(),
            "system32"
                | "syswow64"
                | "systemapps"
                | "windows"
                | "windows defender"
                | "microsoft antimalware"
                | "windows security"
        )
    })
}

/// Normalize a directory for comparison: forward slashes become
/// backslashes, a `\\?\` verbatim prefix and trailing separators are
/// dropped, and the result is lowercased (Windows paths are
/// case-insensitive).
fn normalize_dir(dir: &str) -> String {
    let dir = dir.trim().replace('/', "\\");
    let dir = dir.strip_prefix(r"\\?\").unwrap_or(&dir);
    dir.trim_end_matches('\\').to_ascii_lowercase()
}

/// Parent directory of a full image path, or `None` for a bare name.
fn parent_dir(path: &str) -> Option<&str> {
    path.rfind(['\\', '/']).map(|index| &path[..index])
}

/// True for any Zylunara binary name: `zylunara.exe`,
/// `zylunara-files.exe`, `zylunara-apps.exe`, future helpers — the
/// base name (`.exe` stripped) starts with `zylunara`.
fn is_zylunara_name(name: &str) -> bool {
    base_name_key(name).starts_with("zylunara")
}

/// The reason `name`/`pid` is protected from killing, or `None` if it
/// may be killed. This is the full policy (audit H2/M3):
///
/// * PID 0/4 and `own_pid` are always protected.
/// * `explorer.exe` is protected by name/path, not by a guessed PID:
///   a bare name qualifies, a full path must sit in a Windows system
///   location (see [`name_protection_applies`]).
/// * Every `zylunara*.exe` is protected. When `name` is a full path
///   *and* `install_dir` is known, the image must actually live in
///   `install_dir` — an impostor `zylunara-evil.exe` in Downloads
///   stays killable. With a bare snapshot name there is no path to
///   verify, so the name alone protects (fail-safe for the list UI;
///   the kill path re-checks with the real image path).
/// * The critical-system and service-host name lists apply as before.
///
/// `own_pid` is the monitor's own PID; pass 0 when unknown (0 never
/// matches as own — PID 0 is the idle process, protected as such).
/// `install_dir` is the directory this Zylunara install runs from.
pub fn protected_reason_for(
    name: &str,
    pid: u32,
    own_pid: u32,
    install_dir: Option<&str>,
) -> Option<ProtectedReason> {
    match pid {
        0 => return Some(ProtectedReason::SystemIdle),
        4 => return Some(ProtectedReason::System),
        _ => {}
    }
    if own_pid != 0 && pid == own_pid {
        return Some(ProtectedReason::OwnProcess);
    }
    if is_zylunara_name(name) {
        let verified = match (parent_dir(name), install_dir) {
            (Some(parent), Some(install)) => normalize_dir(parent) == normalize_dir(install),
            // Bare name, or no install dir to check against: the name
            // alone protects (see the doc comment).
            _ => true,
        };
        if verified {
            return Some(ProtectedReason::OwnProcess);
        }
        // A zylunara-named impostor outside the install dir falls
        // through to the ordinary name lists (which will not match).
    }
    if !name_protection_applies(name) {
        return None;
    }
    match base_name_key(name).as_str() {
        "system idle process" => Some(ProtectedReason::SystemIdle),
        "system" => Some(ProtectedReason::System),
        "explorer" => Some(ProtectedReason::ShellProcess),
        "registry"
        | "smss"
        | "csrss"
        | "wininit"
        | "winlogon"
        | "services"
        | "lsass"
        | "memory compression"
        | "secure system"
        // Desktop/session infrastructure: killing dwm, the font or
        // console hosts, or the shell-experience hosts strands or
        // blinds the session even when it does not bugcheck.
        | "dwm"
        | "fontdrvhost"
        | "conhost"
        | "dllhost"
        | "taskhostw"
        | "sihost"
        | "ctfmon"
        | "runtimebroker"
        | "searchhost"
        | "startmenuexperiencehost"
        | "shellexperiencehost"
        | "textinputhost"
        | "audiodg"
        // Antimalware / security services: ending these from a
        // process list is never the right tool.
        | "msmpeng"
        | "nissrv"
        | "mpdefendercoreservice"
        | "securityhealthservice"
        | "securityhealthsystray"
        | "securityhealthhost"
        | "mssense"
        | "sense"
        | "smartscreen" => Some(ProtectedReason::CriticalSystemProcess),
        "svchost" => Some(ProtectedReason::ServiceHost),
        _ => None,
    }
}

/// True when the process must never be offered a kill action; see
/// [`protected_reason_for`].
pub fn is_protected_for(name: &str, pid: u32, own_pid: u32, install_dir: Option<&str>) -> bool {
    protected_reason_for(name, pid, own_pid, install_dir).is_some()
}

/// Legacy entry point kept for callers that only know a shell PID.
/// `shell_pid` is still honoured when non-zero, but `explorer.exe`
/// and every `zylunara*.exe` are now protected by name/path as well,
/// so passing the *Zylunara* shell's PID here (the Phase 7 bug) no
/// longer leaves explorer killable. Prefer [`protected_reason_for`],
/// which also verifies the install directory.
pub fn protected_reason(
    name: &str,
    pid: u32,
    own_pid: u32,
    shell_pid: u32,
) -> Option<ProtectedReason> {
    if shell_pid != 0 && pid == shell_pid && pid != 0 && pid != 4 {
        // Preserve the old precedence (own before shell) for the
        // PID-only check, then fall through to the name policy.
        if own_pid == 0 || pid != own_pid {
            return Some(ProtectedReason::ShellProcess);
        }
    }
    protected_reason_for(name, pid, own_pid, None)
}

/// True when the process must never be offered a kill action.
pub fn is_protected(name: &str, pid: u32, own_pid: u32, shell_pid: u32) -> bool {
    protected_reason(name, pid, own_pid, shell_pid).is_some()
}

/// True when the process may be killed. The exact negation of
/// [`is_protected`], provided so UI code reads positively.
pub fn is_killable(name: &str, pid: u32, own_pid: u32, shell_pid: u32) -> bool {
    !is_protected(name, pid, own_pid, shell_pid)
}

/// Kill-identity check for audit M3 (PID-reuse TOCTOU). The host
/// opens the process handle first, then reads the image path and
/// creation time *from that handle*; this decides whether the handle
/// still refers to the process instance the user confirmed.
///
/// * Base names must match (case-insensitive, `.exe` optional).
/// * When the confirmed row has a creation time, the handle's must
///   be known and equal — an unreadable creation time fails closed.
/// * When the row's creation time is unknown (0), the name alone
///   decides; callers should capture creation times so this stays a
///   fallback, not the norm.
pub fn kill_identity_matches(
    expected_name: &str,
    expected_creation_ticks: u64,
    actual_image_path: &str,
    actual_creation_ticks: u64,
) -> bool {
    if base_name_key(expected_name) != base_name_key(actual_image_path) {
        return false;
    }
    if expected_creation_ticks == 0 {
        return true;
    }
    actual_creation_ticks == expected_creation_ticks
}

/// Whole-system CPU usage, 0.0–100.0, from idle/total counter deltas.
///
/// `total` must be kernel + user time summed over all logical CPUs —
/// exactly what `GetSystemTimes` returns as `kernel + user` (its kernel
/// figure already includes idle). Because both counters are already
/// summed over every CPU, the result is normalized and must **not** be
/// divided by the CPU count again.
///
/// Returns `None` when either counter went backwards or the total did not
/// advance. An idle delta larger than the total delta (sampling skew
/// between counters) clamps to 0% rather than failing.
pub fn system_cpu_percent(
    prev_idle_ms: u64,
    prev_total_ms: u64,
    curr_idle_ms: u64,
    curr_total_ms: u64,
) -> Option<f64> {
    let idle_delta = curr_idle_ms.checked_sub(prev_idle_ms)?;
    let total_delta = curr_total_ms.checked_sub(prev_total_ms)?;
    if total_delta == 0 {
        return None;
    }
    let busy_delta = total_delta.saturating_sub(idle_delta);
    let percent = busy_delta as f64 * 100.0 / total_delta as f64;
    if percent.is_finite() {
        Some(percent.clamp(0.0, 100.0))
    } else {
        None
    }
}

/// Header summary for the activity monitor.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SystemSummary {
    /// Whole-system CPU usage 0.0–100.0, `None` before the second sample.
    pub cpu_percent: Option<f64>,
    pub memory_total_bytes: u64,
    /// Physical memory in use. Clamped to `memory_total_bytes` when a
    /// total is known, so the header never shows more used than exists.
    pub memory_used_bytes: u64,
    /// `memory_used_bytes` as 0.0–100.0 of the total; `None` when the
    /// total is unknown (0).
    pub memory_percent: Option<f64>,
    pub process_count: usize,
    pub thread_count: u64,
    pub handle_count: u64,
    /// Sum of the rows' working sets. Shared pages are counted once per
    /// process that maps them, so this can exceed physical memory in use;
    /// it is a per-process accounting figure, not a substitute for
    /// `memory_used_bytes`.
    pub working_set_bytes: u64,
}

/// Build a [`SystemSummary`] from display rows plus the platform layer's
/// CPU percentage (from [`system_cpu_percent`]) and physical memory figures.
pub fn summarize_system(
    rows: &[ProcRow],
    cpu_percent: Option<f64>,
    memory_total_bytes: u64,
    memory_used_bytes: u64,
) -> SystemSummary {
    let memory_used_bytes = if memory_total_bytes > 0 {
        memory_used_bytes.min(memory_total_bytes)
    } else {
        memory_used_bytes
    };
    let memory_percent = if memory_total_bytes > 0 {
        Some((memory_used_bytes as f64 * 100.0 / memory_total_bytes as f64).clamp(0.0, 100.0))
    } else {
        None
    };
    SystemSummary {
        cpu_percent: cpu_percent
            .filter(|percent| percent.is_finite())
            .map(|percent| percent.clamp(0.0, 100.0)),
        memory_total_bytes,
        memory_used_bytes,
        memory_percent,
        process_count: rows.len(),
        thread_count: rows
            .iter()
            .fold(0u64, |sum, row| sum.saturating_add(row.threads as u64)),
        handle_count: rows
            .iter()
            .fold(0u64, |sum, row| sum.saturating_add(row.handles as u64)),
        working_set_bytes: rows
            .iter()
            .fold(0u64, |sum, row| sum.saturating_add(row.working_set_bytes)),
    }
}

/// Format a byte count with binary units, Task-Manager style:
/// `512 B`, `1,5 KB` (id) / `1.5 KB` (en), `198 MB`, `16,9 GB`.
///
/// One decimal below 100 of a unit, none at or above it; a value that
/// would round up to `1024 KB` is promoted to `1,0 MB` instead.
/// Indonesian uses a decimal comma and dot thousands grouping, English
/// the reverse.
pub fn format_bytes(bytes: u64, locale: Locale) -> String {
    const UNITS: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    // Promote values that would display as "1024 KB" after rounding.
    loop {
        let decimals = decimals_for(value, unit);
        let factor = 10f64.powi(decimals as i32);
        let rounded = (value * factor).round() / factor;
        if rounded >= 1024.0 && unit + 1 < UNITS.len() {
            value /= 1024.0;
            unit += 1;
        } else {
            break;
        }
    }
    let unit_label = UNITS.get(unit).copied().unwrap_or("B");
    format!(
        "{} {}",
        format_decimal(value, decimals_for(value, unit), locale),
        unit_label
    )
}

fn decimals_for(value: f64, unit: usize) -> usize {
    if unit == 0 || value >= 100.0 {
        0
    } else {
        1
    }
}

/// Format a percentage with one decimal: `12,3%` (id) / `12.3%` (en).
/// `None` or a non-finite value renders as `—` (no data yet); finite
/// values are clamped to 0–100 for display.
pub fn format_percent(percent: Option<f64>, locale: Locale) -> String {
    match percent {
        Some(value) if value.is_finite() => {
            format!("{}%", format_decimal(value.clamp(0.0, 100.0), 1, locale))
        }
        _ => "—".to_string(),
    }
}

/// Decimal formatting with locale separators and thousands grouping of the
/// integer part. `value` is expected finite and non-negative (all callers
/// clamp); anything else degrades to `0`.
fn format_decimal(value: f64, decimals: usize, locale: Locale) -> String {
    let value = if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    };
    let raw = format!("{:.*}", decimals, value);
    let (integer, fraction) = match raw.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (raw.as_str(), None),
    };
    let (group_sep, decimal_sep) = match locale {
        Locale::Id => ('.', ','),
        Locale::En => (',', '.'),
    };
    let mut grouped = String::with_capacity(integer.len() + integer.len() / 3);
    for (index, ch) in integer.chars().enumerate() {
        if index > 0 && (integer.len() - index) % 3 == 0 {
            grouped.push(group_sep);
        }
        grouped.push(ch);
    }
    match fraction {
        Some(fraction) if decimals > 0 => {
            format!("{}{}{}", grouped, decimal_sep, fraction)
        }
        _ => grouped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(pid: u32, name: &str, cpu_time_ms: u64) -> ProcSample {
        ProcSample {
            pid,
            name: name.to_string(),
            cpu_time_ms,
            working_set_bytes: 0,
            threads: 1,
            handles: 0,
            user: String::new(),
            creation_time_ticks: 0,
        }
    }

    fn row(pid: u32, name: &str, cpu_percent: Option<f64>) -> ProcRow {
        let mut row = ProcRow::from_sample(&sample(pid, name, 0), cpu_percent);
        row.working_set_bytes = pid as u64 * 1024;
        row.threads = pid;
        row
    }

    #[test]
    fn cpu_math_is_normalized_across_all_cpus() {
        // 500 ms of CPU in a 1000 ms interval on 4 logical CPUs = 12.5%.
        let prev = [sample(10, "app.exe", 1000)];
        let curr = [sample(10, "app.exe", 1500)];
        let rows = compute_rows(&prev, &curr, 1000, 4);
        assert_eq!(rows[0].cpu_percent, Some(12.5));

        // One fully busy CPU out of one = 100%; out of eight = 12.5%.
        let curr = [sample(10, "app.exe", 2000)];
        assert_eq!(
            compute_rows(&prev, &curr, 1000, 1)[0].cpu_percent,
            Some(100.0)
        );
        assert_eq!(
            compute_rows(&prev, &curr, 1000, 8)[0].cpu_percent,
            Some(12.5)
        );

        // No CPU time consumed is a real 0%, not None.
        assert_eq!(
            compute_rows(&prev, &prev, 1000, 4)[0].cpu_percent,
            Some(0.0)
        );
    }

    #[test]
    fn first_sample_has_no_cpu_percent() {
        let curr = [sample(10, "app.exe", 5000)];
        assert_eq!(compute_rows(&[], &curr, 1000, 4)[0].cpu_percent, None);

        // A process that appeared between snapshots is None while the
        // already-known one gets a value; order follows `curr`.
        let prev = [sample(10, "app.exe", 1000)];
        let curr = [sample(11, "new.exe", 10), sample(10, "app.exe", 1100)];
        let rows = compute_rows(&prev, &curr, 1000, 1);
        assert_eq!(rows[0].pid, 11);
        assert_eq!(rows[0].cpu_percent, None);
        assert_eq!(rows[1].cpu_percent, Some(10.0));
    }

    #[test]
    fn pid_reuse_is_detected() {
        let prev = [sample(10, "app.exe", 5000)];
        // CPU time went backwards: a new process owns PID 10 now.
        let curr = [sample(10, "app.exe", 100)];
        assert_eq!(compute_rows(&prev, &curr, 1000, 4)[0].cpu_percent, None);
        // Name changed even though CPU time grew: also reuse.
        let curr = [sample(10, "other.exe", 6000)];
        assert_eq!(compute_rows(&prev, &curr, 1000, 4)[0].cpu_percent, None);
        // Same base name via a full path is not reuse.
        let curr = [sample(10, "C:\\Apps\\APP.EXE", 5500)];
        assert_eq!(
            compute_rows(&prev, &curr, 1000, 1)[0].cpu_percent,
            Some(50.0)
        );
    }

    #[test]
    fn cpu_percent_clamps_and_zero_interval_is_none() {
        let prev = [sample(10, "app.exe", 0)];
        // More CPU time than the interval can hold (clock skew, counter
        // granularity) clamps to 100 instead of showing 400%.
        let curr = [sample(10, "app.exe", 4000)];
        assert_eq!(
            compute_rows(&prev, &curr, 1000, 1)[0].cpu_percent,
            Some(100.0)
        );
        assert_eq!(compute_rows(&prev, &curr, 0, 4)[0].cpu_percent, None);
        assert_eq!(compute_rows(&prev, &curr, 1000, 0)[0].cpu_percent, None);
    }

    #[test]
    fn sort_by_each_column() {
        let mut rows = vec![
            row(30, "beta.exe", Some(5.0)),
            row(10, "Alpha.exe", Some(50.0)),
            row(20, "gamma.exe", None),
        ];

        sort_rows(&mut rows, ProcSort::Cpu, false);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [10, 30, 20]); // None last when descending

        sort_rows(&mut rows, ProcSort::Cpu, true);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [30, 10, 20]); // …and still last when ascending

        sort_rows(&mut rows, ProcSort::Name, true);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [10, 30, 20]); // case-insensitive

        sort_rows(&mut rows, ProcSort::Pid, false);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [30, 20, 10]);

        // row() ties memory and threads to pid, so both follow it.
        sort_rows(&mut rows, ProcSort::Memory, true);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [10, 20, 30]);
        sort_rows(&mut rows, ProcSort::Threads, false);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [30, 20, 10]);
    }

    #[test]
    fn sort_ties_break_by_name_then_pid() {
        let mut rows = vec![
            row(9, "zeta.exe", Some(10.0)),
            row(8, "alpha.exe", Some(10.0)),
            row(7, "alpha.exe", Some(10.0)),
        ];
        sort_rows(&mut rows, ProcSort::Cpu, false);
        let pids: Vec<u32> = rows.iter().map(|r| r.pid).collect();
        assert_eq!(pids, [7, 8, 9]);
    }

    #[test]
    fn filter_matches_name_and_pid_substrings() {
        let rows = vec![
            row(123, "Notepad.exe", None),
            row(912, "chrome.exe", None),
            row(55, "code.exe", None),
        ];
        let pids =
            |query: &str| -> Vec<u32> { filter_rows(&rows, query).iter().map(|r| r.pid).collect() };
        assert_eq!(pids("note"), [123]);
        assert_eq!(pids("CHROME"), [912]);
        assert_eq!(pids("12"), [123, 912]);
        assert_eq!(pids(""), [123, 912, 55]);
        assert_eq!(pids("   "), [123, 912, 55]);
        assert!(pids("missing").is_empty());
    }

    #[test]
    fn protected_system_processes() {
        assert_eq!(
            protected_reason("System Idle Process", 0, 100, 200),
            Some(ProtectedReason::SystemIdle)
        );
        assert_eq!(
            protected_reason("System", 4, 100, 200),
            Some(ProtectedReason::System)
        );
        for name in [
            "Registry",
            "smss.exe",
            "csrss.exe",
            "wininit.exe",
            "winlogon.exe",
            "services.exe",
            "lsass.exe",
            "Memory Compression",
            "Secure System",
        ] {
            assert_eq!(
                protected_reason(name, 500, 100, 200),
                Some(ProtectedReason::CriticalSystemProcess),
                "{name} must be protected"
            );
        }
        assert_eq!(
            protected_reason("svchost.exe", 500, 100, 200),
            Some(ProtectedReason::ServiceHost)
        );
    }

    #[test]
    fn protected_matching_is_case_insensitive_and_path_aware() {
        assert!(is_protected("LSASS.EXE", 500, 100, 200));
        assert!(is_protected(
            "C:\\Windows\\System32\\LSASS.EXE",
            500,
            100,
            200
        ));
        assert!(is_protected(
            "c:/windows/syswow64/svchost.exe",
            500,
            100,
            200
        ));
        assert!(is_protected("  csrss.exe  ", 500, 100, 200));
        // Impostors: a critical name outside a system directory, or a
        // double extension, is killable.
        assert!(!is_protected(
            "C:\\Users\\Mason\\Downloads\\lsass.exe",
            500,
            100,
            200
        ));
        assert!(!is_protected("lsass.exe.exe", 500, 100, 200));
        assert!(!is_protected("notepad.exe", 500, 100, 200));
        assert!(is_killable("notepad.exe", 500, 100, 200));
    }

    #[test]
    fn own_and_shell_processes_are_protected() {
        assert_eq!(
            protected_reason("zylunara.exe", 100, 100, 200),
            Some(ProtectedReason::OwnProcess)
        );
        assert_eq!(
            protected_reason("explorer.exe", 200, 100, 200),
            Some(ProtectedReason::ShellProcess)
        );
        // explorer is protected by name (audit H2), whatever PID it
        // has and whatever shell_pid the caller guessed.
        assert_eq!(
            protected_reason("explorer.exe", 300, 100, 200),
            Some(ProtectedReason::ShellProcess)
        );
        assert!(is_protected("explorer.exe", 300, 100, 0));
        // Unknown own/shell PIDs (0) protect nothing extra.
        assert!(!is_protected("notepad.exe", 500, 0, 0));
    }

    #[test]
    fn explorer_and_all_zylunara_binaries_are_protected() {
        // H2: explorer by bare name and by real path; an impostor
        // explorer outside a Windows directory stays killable.
        assert_eq!(
            protected_reason_for("explorer.exe", 300, 100, None),
            Some(ProtectedReason::ShellProcess)
        );
        assert_eq!(
            protected_reason_for(r"C:\Windows\explorer.exe", 300, 100, None),
            Some(ProtectedReason::ShellProcess)
        );
        assert!(!is_protected_for(
            r"C:\Users\Mason\Downloads\explorer.exe",
            300,
            100,
            None
        ));
        // Every zylunara*.exe, not just the first zylunara.exe.
        for name in [
            "zylunara.exe",
            "zylunara-files.exe",
            "zylunara-apps.exe",
            "ZYLUNARA-HELPER.EXE",
        ] {
            assert_eq!(
                protected_reason_for(name, 400, 100, None),
                Some(ProtectedReason::OwnProcess),
                "{name} must be protected"
            );
        }
        // With a full path and a known install dir, only the real
        // install is protected; a same-named impostor is killable.
        let install = Some(r"C:\Program Files\Zylunara");
        assert!(is_protected_for(
            r"C:\Program Files\Zylunara\zylunara-files.exe",
            400,
            100,
            install
        ));
        assert!(is_protected_for(
            r"\\?\c:/program files/zylunara/zylunara.exe",
            400,
            100,
            install
        ));
        assert!(!is_protected_for(
            r"C:\Users\Mason\Downloads\zylunara-files.exe",
            400,
            100,
            install
        ));
        // Bare snapshot names still protect even with an install dir
        // known (no path to verify in the list UI).
        assert!(is_protected_for("zylunara-apps.exe", 400, 100, install));
    }

    #[test]
    fn expanded_critical_process_list_is_protected() {
        for name in [
            "dwm.exe",
            "fontdrvhost.exe",
            "conhost.exe",
            "dllhost.exe",
            "taskhostw.exe",
            "sihost.exe",
            "ctfmon.exe",
            "RuntimeBroker.exe",
            "SearchHost.exe",
            "StartMenuExperienceHost.exe",
            "ShellExperienceHost.exe",
            "MsMpEng.exe",
            "NisSrv.exe",
            "SecurityHealthService.exe",
            "MpDefenderCoreService.exe",
            "MsSense.exe",
        ] {
            assert_eq!(
                protected_reason_for(name, 500, 100, None),
                Some(ProtectedReason::CriticalSystemProcess),
                "{name} must be protected"
            );
        }
        // Real install locations for the non-System32 ones.
        assert!(is_protected_for(
            r"C:\Windows\SystemApps\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\StartMenuExperienceHost.exe",
            500,
            100,
            None
        ));
        assert!(is_protected_for(
            r"C:\ProgramData\Microsoft\Windows Defender\Platform\4.18\MsMpEng.exe",
            500,
            100,
            None
        ));
        assert!(is_protected_for(
            r"C:\Windows\System32\dwm.exe",
            500,
            100,
            None
        ));
        // Impostors in Downloads remain killable.
        assert!(!is_protected_for(
            r"C:\Users\Mason\Downloads\dwm.exe",
            500,
            100,
            None
        ));
        assert!(!is_protected_for(
            r"C:\Users\Mason\Downloads\MsMpEng.exe",
            500,
            100,
            None
        ));
    }

    #[test]
    fn kill_identity_requires_same_instance() {
        // Same name and creation time: the confirmed process.
        assert!(kill_identity_matches(
            "notepad.exe",
            123_456,
            r"C:\Windows\System32\notepad.exe",
            123_456
        ));
        // PID reused by a new instance of the same binary: refuse.
        assert!(!kill_identity_matches(
            "notepad.exe",
            123_456,
            r"C:\Windows\System32\notepad.exe",
            999_999
        ));
        // PID reused by a different (protected) binary: refuse.
        assert!(!kill_identity_matches(
            "notepad.exe",
            123_456,
            r"C:\Windows\explorer.exe",
            123_456
        ));
        // Creation time unreadable from the handle: fail closed when
        // the confirmed row had one.
        assert!(!kill_identity_matches(
            "notepad.exe",
            123_456,
            r"C:\Windows\System32\notepad.exe",
            0
        ));
        // Row without a creation time falls back to the name.
        assert!(kill_identity_matches(
            "notepad.exe",
            0,
            r"C:\Windows\System32\NOTEPAD.EXE",
            42
        ));
    }

    #[test]
    fn system_cpu_percent_from_idle_and_total() {
        // Idle advanced 250 of 1000 total → 75% busy.
        assert_eq!(system_cpu_percent(1000, 4000, 1250, 5000), Some(75.0));
        assert_eq!(system_cpu_percent(0, 0, 1000, 1000), Some(0.0));
        assert_eq!(system_cpu_percent(0, 0, 0, 1000), Some(100.0));
        // No advance, or counters going backwards: no data.
        assert_eq!(system_cpu_percent(100, 100, 100, 100), None);
        assert_eq!(system_cpu_percent(100, 100, 50, 200), None);
        assert_eq!(system_cpu_percent(100, 100, 150, 50), None);
        // Idle outrunning total (sampling skew) clamps to 0.
        assert_eq!(system_cpu_percent(0, 0, 1100, 1000), Some(0.0));
    }

    #[test]
    fn summarize_system_aggregates_rows() {
        let mut a = row(10, "a.exe", Some(10.0));
        a.working_set_bytes = 300;
        a.threads = 3;
        a.handles = 30;
        let mut b = row(20, "b.exe", None);
        b.working_set_bytes = 700;
        b.threads = 7;
        b.handles = 70;

        let summary = summarize_system(&[a, b], Some(42.0), 2000, 1000);
        assert_eq!(summary.cpu_percent, Some(42.0));
        assert_eq!(summary.memory_percent, Some(50.0));
        assert_eq!(summary.process_count, 2);
        assert_eq!(summary.thread_count, 10);
        assert_eq!(summary.handle_count, 100);
        assert_eq!(summary.working_set_bytes, 1000);

        // Unknown total: no memory percent, used kept as reported.
        let summary = summarize_system(&[], None, 0, 1000);
        assert_eq!(summary.memory_percent, None);
        assert_eq!(summary.memory_used_bytes, 1000);
        assert_eq!(summary.cpu_percent, None);

        // Used above total clamps instead of showing >100%.
        let summary = summarize_system(&[], Some(150.0), 1000, 2000);
        assert_eq!(summary.memory_used_bytes, 1000);
        assert_eq!(summary.memory_percent, Some(100.0));
        assert_eq!(summary.cpu_percent, Some(100.0));
    }

    #[test]
    fn format_bytes_in_both_locales() {
        assert_eq!(format_bytes(0, Locale::Id), "0 B");
        assert_eq!(format_bytes(512, Locale::En), "512 B");
        assert_eq!(format_bytes(1024, Locale::Id), "1,0 KB");
        assert_eq!(format_bytes(1024, Locale::En), "1.0 KB");
        assert_eq!(format_bytes(1536, Locale::Id), "1,5 KB");
        assert_eq!(format_bytes(198 * 1024 * 1024, Locale::Id), "198 MB");
        assert_eq!(format_bytes(16_870_000_000, Locale::Id), "15,7 GB");
        assert_eq!(format_bytes(16_870_000_000, Locale::En), "15.7 GB");
        // Would round to "1024 KB"; promoted to MB instead.
        assert_eq!(format_bytes(1024 * 1024 - 1, Locale::En), "1.0 MB");
        assert_eq!(format_bytes(1024 * 1024 - 1, Locale::Id), "1,0 MB");
    }

    #[test]
    fn format_percent_in_both_locales() {
        assert_eq!(format_percent(Some(12.34), Locale::Id), "12,3%");
        assert_eq!(format_percent(Some(12.34), Locale::En), "12.3%");
        assert_eq!(format_percent(Some(0.0), Locale::Id), "0,0%");
        assert_eq!(format_percent(Some(100.0), Locale::En), "100.0%");
        assert_eq!(format_percent(None, Locale::Id), "—");
        assert_eq!(format_percent(Some(f64::NAN), Locale::En), "—");
        assert_eq!(format_percent(Some(150.0), Locale::En), "100.0%");
        assert_eq!(format_percent(Some(-5.0), Locale::Id), "0,0%");
    }

    #[test]
    fn user_sort_unknown_last_and_filter_matches_user() {
        let mut a = row(1, "a.exe", None);
        a.user = "PC\\Mason".into();
        let mut b = row(2, "b.exe", None);
        b.user = String::new();
        let mut c = row(3, "c.exe", None);
        c.user = "SYSTEM".into();
        let mut rows = vec![b, a, c];
        sort_rows(&mut rows, ProcSort::User, true);
        assert_eq!(
            rows.iter().map(|r| r.pid).collect::<Vec<_>>(),
            vec![1, 3, 2]
        );
        sort_rows(&mut rows, ProcSort::User, false);
        assert_eq!(rows.last().map(|r| r.pid), Some(2));
        assert_eq!(filter_rows(&rows, "mason").len(), 1);
        assert_eq!(filter_rows(&rows, "system").len(), 1);
    }
}
