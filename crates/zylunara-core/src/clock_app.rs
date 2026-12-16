//! Clock app state machines: stopwatch, countdown timer, alarms, and
//! world-clock zones (Phase 7).
//!
//! Like the rest of core, nothing here reads a clock or touches the
//! file system. Every method takes the current time as an argument:
//!
//! * monotonic milliseconds (`u64`, only ever compared by difference,
//!   so any epoch works — e.g. `GetTickCount64` on Windows), and
//! * wall-clock milliseconds (`i64`, Unix epoch) where an absolute
//!   deadline must survive an app restart, plus broken-down local
//!   values ([`BrokenDownTime`]) where calendar fields matter.
//!
//! Weekday conventions are the one trap in this module, so they are
//! spelled out at every boundary: [`BrokenDownTime::weekday`] follows
//! Win32 (0 = Sunday .. 6 = Saturday, see `clock.rs`), while alarm
//! weekday masks use bit 0 = Monday .. bit 6 = Sunday. Use
//! [`weekday_mon0_from_win32`] / [`weekday_win32_from_mon0`] to cross
//! between them, or the `*_at` convenience methods that take a
//! [`BrokenDownTime`] directly.
//!
//! Persistence is a lenient TOML subset in the same spirit as
//! `settings_file`: [`clock_to_toml`] writes it, [`parse_clock_toml`]
//! reads it back, collecting warnings instead of failing. Nothing in
//! this module panics on hostile input; out-of-range values are
//! clamped, saturated, or skipped with a warning.

use crate::clock::BrokenDownTime;
use crate::i18n::Locale;

pub const MINUTES_PER_DAY: u32 = 24 * 60;
/// Labels longer than this are truncated (chars, not bytes).
const MAX_LABEL_CHARS: usize = 120;
/// Sanity caps for parsed files, so a corrupt/hostile file cannot make
/// the shell allocate unbounded lists. `MAX_ALARMS` is public so the
/// UI cap and the parse cap are the same number (audit M8): the UI
/// must never create alarm 129 that the next load would drop.
pub const MAX_ALARMS: usize = 128;
const MAX_ZONES: usize = 64;
const MAX_ENTRY_INDEX: u32 = 9_999;

// ---------------------------------------------------------------------
// Weekday / broken-down helpers
// ---------------------------------------------------------------------

/// Win32 weekday (0 = Sunday .. 6 = Saturday, as in
/// [`BrokenDownTime`]) to Monday-first weekday (0 = Monday ..
/// 6 = Sunday, as used by alarm masks).
pub fn weekday_mon0_from_win32(weekday: u32) -> u32 {
    (weekday % 7 + 6) % 7
}

/// Monday-first weekday (0 = Monday .. 6 = Sunday) to Win32 weekday
/// (0 = Sunday .. 6 = Saturday).
pub fn weekday_win32_from_mon0(weekday: u32) -> u32 {
    (weekday % 7 + 1) % 7
}

/// Minutes since midnight for a broken-down time, fields clamped the
/// same way `clock::format_clock` clamps them.
pub fn minutes_of_day(time: &BrokenDownTime) -> u32 {
    (time.hour % 24) * 60 + (time.minute % 60)
}

/// A stamp that is unique per calendar date (`YYYYMMDD` as a number),
/// used as the "already fired today" guard key for alarms. Only
/// equality matters; do not do arithmetic on it.
pub fn day_stamp(time: &BrokenDownTime) -> i64 {
    i64::from(time.year) * 10_000
        + i64::from(time.month.clamp(1, 12)) * 100
        + i64::from(time.day.clamp(1, 31))
}

fn truncate_label(label: &str) -> String {
    label.trim().chars().take(MAX_LABEL_CHARS).collect()
}

// ---------------------------------------------------------------------
// Formatting helpers
// ---------------------------------------------------------------------

/// Stopwatch display: `MM:SS.cc`, growing to `H:MM:SS.cc` past an
/// hour. Centiseconds are truncated, matching how a running display
/// behaves (it never shows a time that has not elapsed yet).
pub fn format_stopwatch_ms(ms: u64) -> String {
    let centiseconds = (ms % 1_000) / 10;
    let total_seconds = ms / 1_000;
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3_600;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}.{centiseconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}.{centiseconds:02}")
    }
}

/// Countdown display: `MM:SS`, growing to `H:MM:SS` past an hour.
/// Rounds *up* to the next second, so a timer with 1 ms left still
/// shows `00:01` and only reaches `00:00` when it has truly finished.
pub fn format_countdown_ms(ms: u64) -> String {
    let total_seconds = ms.div_ceil(1_000);
    let seconds = total_seconds % 60;
    let minutes = (total_seconds / 60) % 60;
    let hours = total_seconds / 3_600;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

/// Wall-clock `HH:MM` in the locale's convention, mirroring
/// `clock::format_clock`: Indonesian `07.00` (24-hour, dot), English
/// `7:00 AM`.
pub fn format_hm(locale: Locale, hour: u32, minute: u32) -> String {
    let hour = hour % 24;
    let minute = minute % 60;
    match locale {
        Locale::Id => format!("{hour:02}.{minute:02}"),
        Locale::En => {
            let (hour12, suffix) = match hour {
                0 => (12, "AM"),
                1..=11 => (hour, "AM"),
                12 => (12, "PM"),
                h => (h - 12, "PM"),
            };
            format!("{hour12}:{minute:02} {suffix}")
        }
    }
}

/// UTC offset display: `UTC+07:00`, `UTC-05:00`, plain `UTC` for zero.
pub fn format_offset_minutes(offset_minutes: i32) -> String {
    let offset = offset_minutes.clamp(-12 * 60, 14 * 60);
    if offset == 0 {
        return "UTC".to_string();
    }
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", abs / 60, abs % 60)
}

// ---------------------------------------------------------------------
// Stopwatch
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopwatchState {
    Idle,
    Running,
    Paused,
}

/// One recorded lap. `split_ms` is the total elapsed time when the
/// lap was taken; `delta_ms` is the time since the previous lap (or
/// since start, for the first lap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lap {
    /// 1-based lap number.
    pub index: u32,
    pub split_ms: u64,
    pub delta_ms: u64,
}

/// Stopwatch driven by injected monotonic milliseconds. Paused time
/// never counts: elapsed is accumulated across run segments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stopwatch {
    state: StopwatchState,
    /// Elapsed time banked from finished run segments.
    accumulated_ms: u64,
    /// Monotonic start of the current run segment, when running.
    started_at_ms: Option<u64>,
    laps: Vec<Lap>,
}

impl Default for Stopwatch {
    fn default() -> Self {
        Stopwatch::new()
    }
}

impl Stopwatch {
    pub fn new() -> Stopwatch {
        Stopwatch {
            state: StopwatchState::Idle,
            accumulated_ms: 0,
            started_at_ms: None,
            laps: Vec::new(),
        }
    }

    pub fn state(&self) -> StopwatchState {
        self.state
    }

    pub fn is_running(&self) -> bool {
        self.state == StopwatchState::Running
    }

    /// Start from idle. Returns `false` (and changes nothing) when
    /// already running or paused — use [`Stopwatch::resume`] for the
    /// paused case, so a stray double-tap cannot reset the clock.
    pub fn start(&mut self, now_ms: u64) -> bool {
        if self.state != StopwatchState::Idle {
            return false;
        }
        self.state = StopwatchState::Running;
        self.started_at_ms = Some(now_ms);
        true
    }

    /// Pause a running stopwatch, banking the current segment.
    pub fn pause(&mut self, now_ms: u64) -> bool {
        if self.state != StopwatchState::Running {
            return false;
        }
        self.accumulated_ms = self.elapsed_ms(now_ms);
        self.started_at_ms = None;
        self.state = StopwatchState::Paused;
        true
    }

    /// Resume a paused stopwatch; the paused gap is not counted.
    pub fn resume(&mut self, now_ms: u64) -> bool {
        if self.state != StopwatchState::Paused {
            return false;
        }
        self.started_at_ms = Some(now_ms);
        self.state = StopwatchState::Running;
        true
    }

    /// Back to idle: elapsed zero, laps cleared.
    pub fn reset(&mut self) {
        self.state = StopwatchState::Idle;
        self.accumulated_ms = 0;
        self.started_at_ms = None;
        self.laps.clear();
    }

    /// Elapsed milliseconds at monotonic time `now_ms`. A `now_ms`
    /// earlier than the segment start (which a real monotonic clock
    /// never produces) saturates to the banked time instead of
    /// underflowing.
    pub fn elapsed_ms(&self, now_ms: u64) -> u64 {
        match (self.state, self.started_at_ms) {
            (StopwatchState::Running, Some(started_at)) => self
                .accumulated_ms
                .saturating_add(now_ms.saturating_sub(started_at)),
            _ => self.accumulated_ms,
        }
    }

    /// Record a lap at `now_ms`. Only valid while running; returns
    /// the recorded lap, or `None` when idle/paused.
    pub fn lap(&mut self, now_ms: u64) -> Option<Lap> {
        if self.state != StopwatchState::Running {
            return None;
        }
        let split_ms = self.elapsed_ms(now_ms);
        let previous_split = match self.laps.last() {
            Some(previous) => previous.split_ms,
            None => 0,
        };
        let lap = Lap {
            index: (self.laps.len() as u32).saturating_add(1),
            split_ms,
            delta_ms: split_ms.saturating_sub(previous_split),
        };
        self.laps.push(lap);
        Some(lap)
    }

    pub fn laps(&self) -> &[Lap] {
        &self.laps
    }

    /// Fastest lap by delta, for highlighting in the UI. `None` with
    /// fewer than two laps (a single lap is trivially fastest and
    /// highlighting it would be noise).
    pub fn fastest_lap(&self) -> Option<Lap> {
        if self.laps.len() < 2 {
            return None;
        }
        self.laps.iter().min_by_key(|lap| lap.delta_ms).copied()
    }

    /// Slowest lap by delta; see [`Stopwatch::fastest_lap`].
    pub fn slowest_lap(&self) -> Option<Lap> {
        if self.laps.len() < 2 {
            return None;
        }
        self.laps.iter().max_by_key(|lap| lap.delta_ms).copied()
    }
}

// ---------------------------------------------------------------------
// Countdown
// ---------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownState {
    Idle,
    Running,
    Paused,
    Finished,
}

/// How a countdown is stored so it can be restored after a restart.
/// A running countdown persists its absolute wall-clock deadline
/// (immune to how long the app was closed); a paused one persists
/// the remaining time (paused time must not count, even across
/// restarts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistedCountdownKind {
    Running { end_wall_ms: i64 },
    Paused { remaining_ms: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PersistedCountdown {
    /// Original duration, kept so the UI progress ring and a
    /// "restart timer" action still know the full length.
    pub duration_ms: u64,
    pub kind: PersistedCountdownKind,
}

/// Countdown timer. Running time is measured on the monotonic clock
/// (so wall-clock adjustments mid-run do not stretch or shrink it),
/// while the absolute wall deadline is tracked alongside purely for
/// persistence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Countdown {
    duration_ms: u64,
    state: CountdownState,
    /// Remaining time at the moment the current segment started
    /// (running), was paused, or was set (idle).
    remaining_at_anchor_ms: u64,
    started_at_mono_ms: Option<u64>,
    end_wall_ms: Option<i64>,
    /// Set when a restored countdown had already expired while the
    /// app was closed, so the UI can say so instead of silently
    /// showing a finished timer.
    restored_expired: bool,
}

impl Default for Countdown {
    fn default() -> Self {
        Countdown::new(0)
    }
}

impl Countdown {
    pub fn new(duration_ms: u64) -> Countdown {
        Countdown {
            duration_ms,
            state: CountdownState::Idle,
            remaining_at_anchor_ms: duration_ms,
            started_at_mono_ms: None,
            end_wall_ms: None,
            restored_expired: false,
        }
    }

    pub fn duration_ms(&self) -> u64 {
        self.duration_ms
    }

    /// Set a new duration and return to idle, whatever the current
    /// state. This matches a duration picker: choosing a new length
    /// abandons the current run.
    pub fn set_duration(&mut self, duration_ms: u64) {
        self.duration_ms = duration_ms;
        self.reset();
    }

    /// Back to idle with the full duration remaining.
    pub fn reset(&mut self) {
        self.state = CountdownState::Idle;
        self.remaining_at_anchor_ms = self.duration_ms;
        self.started_at_mono_ms = None;
        self.end_wall_ms = None;
        self.restored_expired = false;
    }

    /// State at monotonic time `now_mono_ms`. A running countdown
    /// whose remaining time has reached zero reports `Finished`
    /// here even before [`Countdown::update`] is called.
    pub fn state_at(&self, now_mono_ms: u64) -> CountdownState {
        if self.state == CountdownState::Running && self.remaining_ms(now_mono_ms) == 0 {
            CountdownState::Finished
        } else {
            self.state
        }
    }

    /// Start (from idle or finished, at full duration) or resume
    /// (from paused). Returns `false` when already running. A zero
    /// duration finishes immediately.
    pub fn start(&mut self, now_mono_ms: u64, now_wall_ms: i64) -> bool {
        match self.state {
            CountdownState::Running => false,
            CountdownState::Paused => self.resume(now_mono_ms, now_wall_ms),
            CountdownState::Idle | CountdownState::Finished => {
                self.remaining_at_anchor_ms = self.duration_ms;
                self.restored_expired = false;
                self.begin_segment(now_mono_ms, now_wall_ms);
                true
            }
        }
    }

    /// Pause a running countdown. The wall deadline is dropped:
    /// while paused there is no absolute end time to persist.
    /// Returns `false` when not running, including when the timer
    /// had already reached zero (it transitions to finished).
    pub fn pause(&mut self, now_mono_ms: u64) -> bool {
        if self.state != CountdownState::Running {
            return false;
        }
        let remaining = self.remaining_ms(now_mono_ms);
        self.started_at_mono_ms = None;
        self.end_wall_ms = None;
        self.remaining_at_anchor_ms = remaining;
        if remaining == 0 {
            self.state = CountdownState::Finished;
            false
        } else {
            self.state = CountdownState::Paused;
            true
        }
    }

    /// Resume a paused countdown, recomputing the wall deadline
    /// from the remaining time.
    pub fn resume(&mut self, now_mono_ms: u64, now_wall_ms: i64) -> bool {
        if self.state != CountdownState::Paused {
            return false;
        }
        self.begin_segment(now_mono_ms, now_wall_ms);
        true
    }

    fn begin_segment(&mut self, now_mono_ms: u64, now_wall_ms: i64) {
        if self.remaining_at_anchor_ms == 0 {
            self.state = CountdownState::Finished;
            self.started_at_mono_ms = None;
            self.end_wall_ms = None;
            return;
        }
        self.state = CountdownState::Running;
        self.started_at_mono_ms = Some(now_mono_ms);
        let remaining_i64 = self.remaining_at_anchor_ms.min(i64::MAX as u64) as i64;
        self.end_wall_ms = Some(now_wall_ms.saturating_add(remaining_i64));
    }

    /// Remaining milliseconds at monotonic time `now_mono_ms`,
    /// saturating at zero.
    pub fn remaining_ms(&self, now_mono_ms: u64) -> u64 {
        match (self.state, self.started_at_mono_ms) {
            (CountdownState::Running, Some(started_at)) => self
                .remaining_at_anchor_ms
                .saturating_sub(now_mono_ms.saturating_sub(started_at)),
            (CountdownState::Finished, _) => 0,
            _ => self.remaining_at_anchor_ms,
        }
    }

    pub fn elapsed_ms(&self, now_mono_ms: u64) -> u64 {
        self.duration_ms
            .saturating_sub(self.remaining_ms(now_mono_ms))
    }

    /// Elapsed fraction in `0.0..=1.0`, for a progress ring.
    pub fn progress(&self, now_mono_ms: u64) -> f32 {
        if self.duration_ms == 0 {
            return if self.is_finished(now_mono_ms) {
                1.0
            } else {
                0.0
            };
        }
        let fraction = self.elapsed_ms(now_mono_ms) as f64 / self.duration_ms as f64;
        fraction.clamp(0.0, 1.0) as f32
    }

    pub fn is_finished(&self, now_mono_ms: u64) -> bool {
        self.state_at(now_mono_ms) == CountdownState::Finished
    }

    pub fn is_running(&self, now_mono_ms: u64) -> bool {
        self.state_at(now_mono_ms) == CountdownState::Running
    }

    /// Absolute wall-clock deadline (Unix epoch ms) while running,
    /// for persistence. `None` when idle, paused, or finished.
    pub fn end_wall_ms(&self) -> Option<i64> {
        match self.state {
            CountdownState::Running => self.end_wall_ms,
            _ => None,
        }
    }

    /// Advance the stored state: if a running countdown has reached
    /// zero at `now_mono_ms`, transition to finished and return
    /// `true` exactly once (the moment the UI should ring). Every
    /// other call returns `false`.
    pub fn update(&mut self, now_mono_ms: u64) -> bool {
        if self.state == CountdownState::Running && self.remaining_ms(now_mono_ms) == 0 {
            self.state = CountdownState::Finished;
            self.remaining_at_anchor_ms = 0;
            self.started_at_mono_ms = None;
            self.end_wall_ms = None;
            true
        } else {
            false
        }
    }

    /// Snapshot for persistence at monotonic time `now_mono_ms`.
    /// `None` when idle or finished (nothing to restore; the chosen
    /// duration is persisted separately in [`ClockPersist`]).
    pub fn to_persisted(&self, now_mono_ms: u64) -> Option<PersistedCountdown> {
        match self.state_at(now_mono_ms) {
            CountdownState::Running => match self.end_wall_ms {
                Some(end_wall_ms) => Some(PersistedCountdown {
                    duration_ms: self.duration_ms,
                    kind: PersistedCountdownKind::Running { end_wall_ms },
                }),
                // Running without a wall deadline should not happen;
                // fall back to persisting the remaining time.
                None => Some(PersistedCountdown {
                    duration_ms: self.duration_ms,
                    kind: PersistedCountdownKind::Paused {
                        remaining_ms: self.remaining_ms(now_mono_ms),
                    },
                }),
            },
            CountdownState::Paused => Some(PersistedCountdown {
                duration_ms: self.duration_ms,
                kind: PersistedCountdownKind::Paused {
                    remaining_ms: self.remaining_at_anchor_ms,
                },
            }),
            CountdownState::Idle | CountdownState::Finished => None,
        }
    }

    /// Restore a running countdown from its persisted wall deadline.
    ///
    /// `now_mono_ms` is required in addition to the two wall values:
    /// remaining time is measured on the monotonic clock, so the
    /// restored segment must be anchored to it. If the deadline has
    /// already passed (`end_wall_ms <= now_wall_ms`), the result is
    /// finished with [`Countdown::restored_expired`] set. The
    /// original duration is unknown from a bare deadline, so it is
    /// taken as the remaining time; use [`Countdown::restore`] when
    /// a [`PersistedCountdown`] is available.
    pub fn from_persisted(end_wall_ms: i64, now_wall_ms: i64, now_mono_ms: u64) -> Countdown {
        let remaining = end_wall_ms.saturating_sub(now_wall_ms);
        if remaining <= 0 {
            Countdown {
                duration_ms: 0,
                state: CountdownState::Finished,
                remaining_at_anchor_ms: 0,
                started_at_mono_ms: None,
                end_wall_ms: None,
                restored_expired: true,
            }
        } else {
            let remaining_ms = remaining as u64;
            Countdown {
                duration_ms: remaining_ms,
                state: CountdownState::Running,
                remaining_at_anchor_ms: remaining_ms,
                started_at_mono_ms: Some(now_mono_ms),
                end_wall_ms: Some(end_wall_ms),
                restored_expired: false,
            }
        }
    }

    /// Restore from a [`PersistedCountdown`] snapshot, preserving the
    /// original duration. Expired-while-closed handling is the same
    /// as [`Countdown::from_persisted`]; a paused snapshot restores
    /// as paused with its remaining time intact, however long the
    /// app was closed.
    pub fn restore(
        persisted: &PersistedCountdown,
        now_wall_ms: i64,
        now_mono_ms: u64,
    ) -> Countdown {
        match persisted.kind {
            PersistedCountdownKind::Running { end_wall_ms } => {
                let mut countdown =
                    Countdown::from_persisted(end_wall_ms, now_wall_ms, now_mono_ms);
                countdown.duration_ms = persisted.duration_ms;
                countdown
            }
            PersistedCountdownKind::Paused { remaining_ms } => {
                if remaining_ms == 0 {
                    Countdown {
                        duration_ms: persisted.duration_ms,
                        state: CountdownState::Finished,
                        remaining_at_anchor_ms: 0,
                        started_at_mono_ms: None,
                        end_wall_ms: None,
                        restored_expired: true,
                    }
                } else {
                    Countdown {
                        duration_ms: persisted.duration_ms,
                        state: CountdownState::Paused,
                        remaining_at_anchor_ms: remaining_ms,
                        started_at_mono_ms: None,
                        end_wall_ms: None,
                        restored_expired: false,
                    }
                }
            }
        }
    }

    /// True when this countdown was restored after its deadline had
    /// already passed while the app was closed.
    pub fn restored_expired(&self) -> bool {
        self.restored_expired
    }
}

// ---------------------------------------------------------------------
// Alarms
// ---------------------------------------------------------------------

/// Weekday mask bits: bit 0 = Monday .. bit 6 = Sunday.
pub const MASK_MON: u8 = 1 << 0;
pub const MASK_TUE: u8 = 1 << 1;
pub const MASK_WED: u8 = 1 << 2;
pub const MASK_THU: u8 = 1 << 3;
pub const MASK_FRI: u8 = 1 << 4;
pub const MASK_SAT: u8 = 1 << 5;
pub const MASK_SUN: u8 = 1 << 6;
/// Mask value for a one-time alarm (fires at the next occurrence of
/// its time, then disables itself).
pub const MASK_ONCE: u8 = 0;
pub const MASK_EVERY_DAY: u8 = 0x7F;
pub const MASK_WEEKDAYS: u8 = MASK_MON | MASK_TUE | MASK_WED | MASK_THU | MASK_FRI;
pub const MASK_WEEKEND: u8 = MASK_SAT | MASK_SUN;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alarm {
    /// Stable identity chosen by the caller; must be unique among
    /// alarms (the parser drops later duplicates).
    pub id: u64,
    /// 0..=23.
    pub hour: u32,
    /// 0..=59.
    pub minute: u32,
    pub label: String,
    /// Bit 0 = Monday .. bit 6 = Sunday; 0 = one-time.
    pub weekday_mask: u8,
    pub enabled: bool,
    /// Day stamp ([`day_stamp`]) of the last firing, persisted with
    /// the alarm (audit M8) so restarting the app inside the alarm
    /// minute / grace window does not ring it again. `None` = never
    /// fired (or a file written before this field existed).
    pub last_fired_stamp: Option<i64>,
}

impl Alarm {
    /// A new enabled one-time alarm. Hour/minute are taken modulo
    /// 24/60 and the label is trimmed/truncated, so construction
    /// never produces an out-of-range alarm.
    pub fn new(id: u64, hour: u32, minute: u32, label: impl Into<String>) -> Alarm {
        Alarm {
            id,
            hour: hour % 24,
            minute: minute % 60,
            label: truncate_label(&label.into()),
            weekday_mask: MASK_ONCE,
            enabled: true,
            last_fired_stamp: None,
        }
    }

    pub fn with_last_fired_stamp(mut self, stamp: Option<i64>) -> Alarm {
        self.last_fired_stamp = stamp;
        self
    }

    pub fn with_weekday_mask(mut self, weekday_mask: u8) -> Alarm {
        self.weekday_mask = weekday_mask & MASK_EVERY_DAY;
        self
    }

    pub fn with_enabled(mut self, enabled: bool) -> Alarm {
        self.enabled = enabled;
        self
    }

    /// Repair out-of-range fields in place (used after parsing,
    /// where fields arrive one at a time).
    pub fn sanitized(mut self) -> Alarm {
        self.hour %= 24;
        self.minute %= 60;
        self.weekday_mask &= MASK_EVERY_DAY;
        self.label = truncate_label(&self.label);
        self
    }

    pub fn is_once(&self) -> bool {
        self.weekday_mask == MASK_ONCE
    }

    /// Does this alarm repeat on the given Monday-first weekday?
    /// One-time alarms repeat on no weekday (they fire at the next
    /// occurrence of their time, whatever day that is).
    pub fn repeats_on(&self, weekday_mon0: u32) -> bool {
        self.weekday_mask & (1u8 << (weekday_mon0 % 7)) != 0
    }

    pub fn minutes_of_day(&self) -> u32 {
        (self.hour % 24) * 60 + (self.minute % 60)
    }

    /// Next firing strictly in the future; see [`next_fire`].
    pub fn next_fire(&self, now_weekday_mon0: u32, now_minutes_of_day: u32) -> Option<NextFire> {
        next_fire(self, now_weekday_mon0, now_minutes_of_day)
    }

    pub fn next_fire_minutes(&self, now_weekday_mon0: u32, now_minutes_of_day: u32) -> Option<u32> {
        next_fire_minutes(self, now_weekday_mon0, now_minutes_of_day)
    }

    /// Next firing from a broken-down local time (Win32 weekday
    /// convention, converted internally).
    pub fn next_fire_at(&self, now: &BrokenDownTime) -> Option<NextFire> {
        next_fire(
            self,
            weekday_mon0_from_win32(now.weekday),
            minutes_of_day(now),
        )
    }

    /// Is this alarm due in the current minute, given the day stamp
    /// of its last firing? The `last_fired_stamp` guard (see
    /// [`day_stamp`] and [`AlarmScheduler`]) ensures one firing per
    /// day even if the caller polls several times within the minute.
    pub fn is_due(
        &self,
        now_weekday_mon0: u32,
        now_minutes_of_day: u32,
        today_stamp: i64,
        last_fired_stamp: Option<i64>,
    ) -> bool {
        self.is_due_within(
            now_weekday_mon0,
            now_minutes_of_day,
            today_stamp,
            last_fired_stamp,
            0,
        )
    }

    /// Like [`Alarm::is_due`], but also fires when the caller wakes
    /// up to `grace_minutes` late (e.g. the machine slept through
    /// the alarm minute). The grace window does not cross midnight:
    /// an alarm at 23:59 checked at 00:01 the next day is missed,
    /// not fired late.
    pub fn is_due_within(
        &self,
        now_weekday_mon0: u32,
        now_minutes_of_day: u32,
        today_stamp: i64,
        last_fired_stamp: Option<i64>,
        grace_minutes: u32,
    ) -> bool {
        if !self.enabled || last_fired_stamp == Some(today_stamp) {
            return false;
        }
        if !self.is_once() && !self.repeats_on(now_weekday_mon0) {
            return false;
        }
        let now = now_minutes_of_day % MINUTES_PER_DAY;
        let alarm = self.minutes_of_day();
        now >= alarm && now - alarm <= grace_minutes.min(MINUTES_PER_DAY)
    }

    /// Due check from a broken-down local time.
    pub fn is_due_at(&self, now: &BrokenDownTime, last_fired_stamp: Option<i64>) -> bool {
        self.is_due(
            weekday_mon0_from_win32(now.weekday),
            minutes_of_day(now),
            day_stamp(now),
            last_fired_stamp,
        )
    }

    /// Record that the alarm fired: one-time alarms disable
    /// themselves, repeating alarms stay enabled.
    pub fn on_fired(&mut self) {
        if self.is_once() {
            self.enabled = false;
        }
    }
}

/// The next occurrence of an alarm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextFire {
    /// Whole minutes from now until the firing minute starts.
    pub minutes_until: u32,
    /// 0 = today, 1 = tomorrow, up to 7 (same weekday next week).
    pub days_ahead: u32,
    /// Monday-first weekday of the firing day.
    pub weekday_mon0: u32,
}

/// Next firing of `alarm`, strictly in the future.
///
/// "Strictly" matters because the inputs have minute resolution: at
/// exactly the alarm minute the firing is already due (see
/// [`Alarm::is_due`]), so the *next* one is the following occurrence
/// — tomorrow for a daily/one-time alarm, the next masked weekday
/// otherwise, wrapping across the week boundary as needed. A
/// one-time alarm whose time has passed today fires tomorrow.
/// Disabled alarms return `None`.
pub fn next_fire(
    alarm: &Alarm,
    now_weekday_mon0: u32,
    now_minutes_of_day: u32,
) -> Option<NextFire> {
    if !alarm.enabled {
        return None;
    }
    let now_weekday = now_weekday_mon0 % 7;
    let now_minutes = now_minutes_of_day % MINUTES_PER_DAY;
    let alarm_minutes = alarm.minutes_of_day();
    for days_ahead in 0..=7u32 {
        let weekday = (now_weekday + days_ahead) % 7;
        if !alarm.is_once() && !alarm.repeats_on(weekday) {
            continue;
        }
        if days_ahead == 0 && alarm_minutes <= now_minutes {
            continue;
        }
        let minutes_until = days_ahead * MINUTES_PER_DAY + alarm_minutes - now_minutes;
        return Some(NextFire {
            minutes_until,
            days_ahead,
            weekday_mon0: weekday,
        });
    }
    None
}

/// Minutes until the next firing; see [`next_fire`].
pub fn next_fire_minutes(
    alarm: &Alarm,
    now_weekday_mon0: u32,
    now_minutes_of_day: u32,
) -> Option<u32> {
    next_fire(alarm, now_weekday_mon0, now_minutes_of_day).map(|fire| fire.minutes_until)
}

/// Tracks the last-fired day stamp per alarm id and polls a set of
/// alarms, so each alarm fires at most once per day no matter how
/// often the platform layer polls. The stamps are persisted on the
/// alarms themselves ([`Alarm::last_fired_stamp`], audit M8): seed a
/// fresh scheduler with [`AlarmScheduler::from_alarms`] after loading
/// and the restart-inside-the-alarm-minute case stays silent; poll
/// writes the stamp back onto each fired alarm so the next save
/// carries it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlarmScheduler {
    last_fired: Vec<(u64, i64)>,
}

impl AlarmScheduler {
    pub fn new() -> AlarmScheduler {
        AlarmScheduler {
            last_fired: Vec::new(),
        }
    }

    /// Seed from the persisted stamps on `alarms` (after loading the
    /// clock file), so an alarm that already fired today does not
    /// fire again after a restart.
    pub fn from_alarms(alarms: &[Alarm]) -> AlarmScheduler {
        let mut scheduler = AlarmScheduler::new();
        for alarm in alarms {
            if let Some(stamp) = alarm.last_fired_stamp {
                scheduler.mark_fired(alarm.id, stamp);
            }
        }
        scheduler
    }

    /// All tracked (alarm id, day stamp) pairs, for persistence or
    /// inspection.
    pub fn entries(&self) -> &[(u64, i64)] {
        &self.last_fired
    }

    /// Copy tracked stamps back onto `alarms` (matched by id), so a
    /// save serializes them. A stamp already on the alarm is only
    /// replaced by a newer tracked one.
    pub fn sync_last_fired(&self, alarms: &mut [Alarm]) {
        for alarm in alarms.iter_mut() {
            if let Some(stamp) = self.last_fired_stamp(alarm.id) {
                alarm.last_fired_stamp = Some(match alarm.last_fired_stamp {
                    Some(existing) => existing.max(stamp),
                    None => stamp,
                });
            }
        }
    }

    pub fn last_fired_stamp(&self, alarm_id: u64) -> Option<i64> {
        self.last_fired
            .iter()
            .find(|(id, _)| *id == alarm_id)
            .map(|(_, stamp)| *stamp)
    }

    pub fn mark_fired(&mut self, alarm_id: u64, today_stamp: i64) {
        for entry in self.last_fired.iter_mut() {
            if entry.0 == alarm_id {
                entry.1 = today_stamp;
                return;
            }
        }
        self.last_fired.push((alarm_id, today_stamp));
    }

    /// Forget an alarm's guard entry (call when the alarm is
    /// deleted, so a future alarm reusing the id is not suppressed).
    pub fn forget(&mut self, alarm_id: u64) {
        self.last_fired.retain(|(id, _)| *id != alarm_id);
    }

    /// Poll all alarms for the current minute. Returns the ids that
    /// fired; fired one-time alarms are disabled in place.
    pub fn poll(
        &mut self,
        alarms: &mut [Alarm],
        now_weekday_mon0: u32,
        now_minutes_of_day: u32,
        today_stamp: i64,
    ) -> Vec<u64> {
        self.poll_with_grace(alarms, now_weekday_mon0, now_minutes_of_day, today_stamp, 0)
    }

    /// Like [`AlarmScheduler::poll`], with a late-wake grace window;
    /// see [`Alarm::is_due_within`].
    pub fn poll_with_grace(
        &mut self,
        alarms: &mut [Alarm],
        now_weekday_mon0: u32,
        now_minutes_of_day: u32,
        today_stamp: i64,
        grace_minutes: u32,
    ) -> Vec<u64> {
        let mut fired = Vec::new();
        for alarm in alarms.iter_mut() {
            // The persisted stamp on the alarm counts even if this
            // scheduler was not seeded from it.
            let last = match (self.last_fired_stamp(alarm.id), alarm.last_fired_stamp) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (tracked, persisted) => tracked.or(persisted),
            };
            if alarm.is_due_within(
                now_weekday_mon0,
                now_minutes_of_day,
                today_stamp,
                last,
                grace_minutes,
            ) {
                self.mark_fired(alarm.id, today_stamp);
                alarm.last_fired_stamp = Some(today_stamp);
                alarm.on_fired();
                fired.push(alarm.id);
            }
        }
        fired
    }

    /// Poll from a broken-down local time.
    pub fn poll_at(&mut self, alarms: &mut [Alarm], now: &BrokenDownTime) -> Vec<u64> {
        self.poll(
            alarms,
            weekday_mon0_from_win32(now.weekday),
            minutes_of_day(now),
            day_stamp(now),
        )
    }
}

/// Snooze duration for a ringing alarm.
pub const SNOOZE_MS: i64 = 9 * 60 * 1000;

/// When a snoozed alarm rings again (unix ms).
pub fn snooze_until_ms(now_unix_ms: i64) -> i64 {
    now_unix_ms.saturating_add(SNOOZE_MS)
}

/// Is a persisted snooze due? Grace window after wake-from-sleep:
/// due if expiry passed within the last `grace_ms`; older than
/// that is stale and dropped instead of ringing hours late.
pub fn snooze_due(until_unix_ms: i64, now_unix_ms: i64, grace_ms: i64) -> bool {
    now_unix_ms >= until_unix_ms && now_unix_ms - until_unix_ms <= grace_ms.max(0)
}

// ---------------------------------------------------------------------
// World clock zones
// ---------------------------------------------------------------------

/// A fixed UTC offset with a display label. Offsets are standard
/// time only — there is no DST rule engine in core, so zones that
/// observe DST (London, New York, Sydney) will be an hour off during
/// their summer time unless the platform layer adjusts the offset.
/// Indonesian zones never observe DST.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldZone {
    pub label: String,
    /// Minutes east of UTC, clamped to -720..=840 (-12:00..=+14:00).
    pub utc_offset_minutes: i32,
}

impl WorldZone {
    pub fn new(label: impl Into<String>, utc_offset_minutes: i32) -> WorldZone {
        let offset = utc_offset_minutes.clamp(-12 * 60, 14 * 60);
        let label = truncate_label(&label.into());
        WorldZone {
            label: if label.is_empty() {
                format_offset_minutes(offset)
            } else {
                label
            },
            utc_offset_minutes: offset,
        }
    }

    pub fn sanitized(self) -> WorldZone {
        WorldZone::new(self.label, self.utc_offset_minutes)
    }

    /// The preset zone list; see [`preset_zones`].
    pub fn presets() -> Vec<WorldZone> {
        preset_zones()
    }

    /// Local time in this zone for a UTC broken-down time.
    pub fn local_time(&self, utc: &BrokenDownTime) -> ZonedTime {
        zone_local_time(self, utc)
    }
}

/// Preset zones: the three Indonesian zones first (the shell's home
/// audience), then a few world cities at standard-time offsets.
pub fn preset_zones() -> Vec<WorldZone> {
    vec![
        WorldZone::new("Jakarta (WIB)", 7 * 60),
        WorldZone::new("Makassar (WITA)", 8 * 60),
        WorldZone::new("Jayapura (WIT)", 9 * 60),
        WorldZone::new("London", 0),
        WorldZone::new("New York", -5 * 60),
        WorldZone::new("Tokyo", 9 * 60),
        WorldZone::new("Sydney", 10 * 60),
    ]
}

/// A broken-down local time plus how many days it shifted from the
/// UTC date (-1, 0, or +1 for real-world offsets), for "kemarin /
/// besok" style annotations. `time.weekday` keeps the Win32
/// convention of [`BrokenDownTime`] (0 = Sunday).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ZonedTime {
    pub time: BrokenDownTime,
    pub day_shift: i32,
}

/// Convert a UTC broken-down time to a zone's local time, handling
/// minute offsets, day wrap in both directions, weekday shift, and
/// month/year boundaries (including leap years). Out-of-range input
/// fields are clamped first, as in `clock::format_clock`.
pub fn zone_local_time(zone: &WorldZone, utc: &BrokenDownTime) -> ZonedTime {
    let offset = zone.utc_offset_minutes.clamp(-12 * 60, 14 * 60);
    let utc_minutes = (utc.hour % 24) as i32 * 60 + (utc.minute % 60) as i32;
    let total = utc_minutes + offset;
    let day_shift = total.div_euclid(MINUTES_PER_DAY as i32);
    let minute_of_day = total.rem_euclid(MINUTES_PER_DAY as i32);

    let month = utc.month.clamp(1, 12);
    let day = utc.day.clamp(1, days_in_month(utc.year, month));
    let days = days_from_civil(i64::from(utc.year), month, day) + i64::from(day_shift);
    let (year, month, day) = civil_from_days(days);
    let weekday = (i64::from(utc.weekday % 7) + i64::from(day_shift)).rem_euclid(7) as u32;

    ZonedTime {
        time: BrokenDownTime {
            year: year.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
            month,
            day,
            weekday,
            hour: (minute_of_day / 60) as u32,
            minute: (minute_of_day % 60) as u32,
            second: utc.second % 60,
        },
        day_shift,
    }
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 31,
    }
}

/// Days since 1970-01-01 for a civil date (Howard Hinnant's
/// algorithm, public domain). Exact for all proleptic Gregorian
/// dates, including negative years.
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year.rem_euclid(400); // 0..=399
    let month_prime = i64::from((month + 9) % 12); // Mar=0 .. Feb=11
    let day_of_year = (153 * month_prime + 2) / 5 + i64::from(day) - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Inverse of [`days_from_civil`].
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let days = days + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097); // 0..=146096
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let mut year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153; // Mar=0 .. Feb=11
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    if month <= 2 {
        year += 1;
    }
    (year, month, day)
}

// ---------------------------------------------------------------------
// Persistence: lenient TOML subset
// ---------------------------------------------------------------------

/// Everything the clock app persists: alarms, the countdown snapshot
/// (if one is running/paused), the last chosen countdown duration
/// (kept even when no countdown is active, so the picker remembers),
/// and the world-clock zone list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockPersist {
    pub alarms: Vec<Alarm>,
    pub countdown: Option<PersistedCountdown>,
    pub countdown_duration_ms: u64,
    pub zones: Vec<WorldZone>,
}

impl Default for ClockPersist {
    fn default() -> Self {
        ClockPersist {
            alarms: Vec::new(),
            countdown: None,
            countdown_duration_ms: 0,
            zones: preset_zones(),
        }
    }
}

impl ClockPersist {
    /// Capture the current app state for saving. `now_mono_ms` is
    /// only used to decide whether a running countdown has already
    /// finished (finished countdowns are not persisted).
    pub fn capture(
        alarms: Vec<Alarm>,
        countdown: &Countdown,
        now_mono_ms: u64,
        zones: Vec<WorldZone>,
    ) -> ClockPersist {
        ClockPersist {
            alarms,
            countdown: countdown.to_persisted(now_mono_ms),
            countdown_duration_ms: countdown.duration_ms(),
            zones,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedClock {
    pub data: ClockPersist,
    /// Human-readable problems, one per bad line/key. Empty = clean.
    pub warnings: Vec<String>,
}

fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if ch.is_control() => out.push(' '),
            ch => out.push(ch),
        }
    }
    out
}

/// Serialize as the TOML subset [`parse_clock_toml`] reads. Alarms
/// and zones are numbered entries (`alarm_1_time = "07:00"`, …) so a
/// human can edit one field without breaking the rest, and so the
/// parser can warn per-field instead of dropping whole entries.
pub fn clock_to_toml(data: &ClockPersist) -> String {
    let mut out = String::new();
    out.push_str(
        "# Jam Zylunara: alarm, timer, dan jam dunia — boleh diedit tangan.\n\
         # Nilai yang rusak diabaikan, aplikasi tetap jalan.\n\
         \n\
         version = 1\n",
    );

    let duration_ms = match &data.countdown {
        Some(countdown) if data.countdown_duration_ms == 0 => countdown.duration_ms,
        _ => data.countdown_duration_ms,
    };
    out.push_str(&format!("countdown_duration_ms = {duration_ms}\n"));
    match &data.countdown {
        Some(PersistedCountdown {
            kind: PersistedCountdownKind::Running { end_wall_ms },
            ..
        }) => {
            out.push_str("countdown_state = \"running\"\n");
            out.push_str(&format!("countdown_end_wall_ms = {end_wall_ms}\n"));
        }
        Some(PersistedCountdown {
            kind: PersistedCountdownKind::Paused { remaining_ms },
            ..
        }) => {
            out.push_str("countdown_state = \"paused\"\n");
            out.push_str(&format!("countdown_remaining_ms = {remaining_ms}\n"));
        }
        None => out.push_str("countdown_state = \"none\"\n"),
    }

    out.push_str(&format!("\nalarm_count = {}\n", data.alarms.len()));
    out.push_str(
        "# weekday_mask: bit 0=Senin .. bit 6=Minggu, 0=sekali saja, \
         127=setiap hari, 31=hari kerja, 96=akhir pekan\n",
    );
    for (index, alarm) in data.alarms.iter().enumerate() {
        let n = index + 1;
        let alarm = alarm.clone().sanitized();
        out.push_str(&format!(
            "alarm_{n}_id = {}\n\
             alarm_{n}_time = \"{:02}:{:02}\"\n\
             alarm_{n}_label = \"{}\"\n\
             alarm_{n}_weekday_mask = {}\n\
             alarm_{n}_enabled = {}\n",
            alarm.id,
            alarm.hour,
            alarm.minute,
            escape_string(&alarm.label),
            alarm.weekday_mask,
            alarm.enabled,
        ));
        if let Some(stamp) = alarm.last_fired_stamp {
            out.push_str(&format!("alarm_{n}_last_fired_stamp = {stamp}\n"));
        }
    }

    out.push_str(&format!("\nzone_count = {}\n", data.zones.len()));
    out.push_str("# offset dalam menit dari UTC, mis. WIB = 420, New York = -300\n");
    for (index, zone) in data.zones.iter().enumerate() {
        let n = index + 1;
        let zone = zone.clone().sanitized();
        out.push_str(&format!(
            "zone_{n}_label = \"{}\"\n\
             zone_{n}_offset_minutes = {}\n",
            escape_string(&zone.label),
            zone.utc_offset_minutes,
        ));
    }
    out
}

fn strip_comment(line: &str) -> &str {
    // A `#` inside a quoted string is not a comment; `\"` inside a
    // string does not end it.
    let mut in_string = false;
    let mut escaped = false;
    for (i, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_string => escaped = true,
            '"' => in_string = !in_string,
            '#' if !in_string => return line[..i].trim_end(),
            _ => {}
        }
    }
    line.trim_end()
}

/// Parse a quoted string value. Double quotes process backslash
/// escapes; single quotes are literal. Unquoted values are rejected
/// here (callers that accept bare values handle them separately).
fn parse_string(value: &str) -> Option<String> {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        return Some(inner.to_string());
    }
    let inner = value.strip_prefix('"').and_then(|v| v.strip_suffix('"'))?;
    let mut out = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    Some(out)
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "ya" => Some(true),
        "false" | "tidak" => Some(false),
        _ => None,
    }
}

/// Integer value, lenient about TOML digit separators (`1_000`) and
/// accidental quotes (`"42"`).
fn parse_i64(value: &str) -> Option<i64> {
    let value = value.trim();
    let unquoted = match parse_string(value) {
        Some(inner) => inner,
        None => value.to_string(),
    };
    unquoted.trim().replace('_', "").parse::<i64>().ok()
}

fn parse_u64(value: &str) -> Option<u64> {
    match parse_i64(value) {
        Some(v) if v >= 0 => Some(v as u64),
        _ => None,
    }
}

/// `"07:00"` (also `7.00`, bare or quoted) to (hour, minute).
fn parse_time_hm(value: &str) -> Option<(u32, u32)> {
    let text = match parse_string(value) {
        Some(inner) => inner,
        None => value.trim().to_string(),
    };
    let (hour, minute) = text
        .trim()
        .split_once(':')
        .or_else(|| text.trim().split_once('.'))?;
    let hour: u32 = hour.trim().parse().ok()?;
    let minute: u32 = minute.trim().parse().ok()?;
    if hour <= 23 && minute <= 59 {
        Some((hour, minute))
    } else {
        None
    }
}

/// Weekday mask from a number (0..=127) or a hand-written name list
/// like `"sen,rab,jum"`, `"mon-fri"` is *not* supported, but
/// `"weekdays"` / `"hari kerja"` style words are.
fn parse_weekday_mask(value: &str) -> Option<u8> {
    if let Some(number) = parse_i64(value) {
        if (0..=i64::from(MASK_EVERY_DAY)).contains(&number) {
            return Some(number as u8);
        }
        return None;
    }
    let text = parse_string(value)?;
    let mut mask: u8 = 0;
    let mut saw_token = false;
    for token in text
        .to_ascii_lowercase()
        .split([',', ';', '+', '|', ' ', '\t'])
    {
        let token = token.trim();
        if token.is_empty() {
            continue;
        }
        saw_token = true;
        mask |= match token {
            "mon" | "sen" | "senin" | "monday" => MASK_MON,
            "tue" | "sel" | "selasa" | "tuesday" => MASK_TUE,
            "wed" | "rab" | "rabu" | "wednesday" => MASK_WED,
            "thu" | "kam" | "kamis" | "thursday" => MASK_THU,
            "fri" | "jum" | "jumat" | "friday" => MASK_FRI,
            "sat" | "sab" | "sabtu" | "saturday" => MASK_SAT,
            "sun" | "min" | "minggu" | "sunday" => MASK_SUN,
            "daily" | "harian" | "setiap-hari" => MASK_EVERY_DAY,
            "weekdays" | "kerja" | "hari-kerja" => MASK_WEEKDAYS,
            "weekend" | "akhir-pekan" => MASK_WEEKEND,
            "once" | "sekali" => MASK_ONCE,
            _ => return None,
        };
    }
    if saw_token {
        Some(mask)
    } else {
        None
    }
}

#[derive(Default)]
struct PartialAlarm {
    index: u32,
    id: Option<u64>,
    time: Option<(u32, u32)>,
    label: Option<String>,
    weekday_mask: Option<u8>,
    enabled: Option<bool>,
    last_fired_stamp: Option<i64>,
}

#[derive(Default)]
struct PartialZone {
    index: u32,
    label: Option<String>,
    offset_minutes: Option<i32>,
}

/// Split an indexed key like `alarm_3_time` into (`alarm`, 3, `time`).
fn split_indexed_key(key: &str) -> Option<(&str, u32, &str)> {
    let (kind, rest) = key.split_once('_')?;
    let (index, field) = rest.split_once('_')?;
    let index: u32 = index.parse().ok()?;
    if index == 0 || index > MAX_ENTRY_INDEX {
        return None;
    }
    Some((kind, index, field))
}

/// Parse the TOML subset. Always succeeds: recognizable keys are
/// applied, everything else becomes a warning. An absent zone list
/// falls back to [`preset_zones`]; an explicit `zone_count = 0`
/// keeps the list empty (the user deleted every zone).
pub fn parse_clock_toml(input: &str) -> ParsedClock {
    let mut warnings: Vec<String> = Vec::new();
    let mut version: Option<i64> = None;
    let mut saw_any_key = false;
    let mut alarm_count: Option<i64> = None;
    let mut zone_count: Option<i64> = None;
    let mut countdown_duration_ms: Option<u64> = None;
    let mut countdown_end_wall_ms: Option<i64> = None;
    let mut countdown_remaining_ms: Option<u64> = None;
    let mut countdown_state: Option<String> = None;
    let mut partial_alarms: Vec<PartialAlarm> = Vec::new();
    let mut partial_zones: Vec<PartialZone> = Vec::new();
    let mut saw_zone_key = false;

    for (line_index, raw_line) in input.lines().enumerate() {
        let line_no = line_index + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() || (line.starts_with('[') && line.ends_with(']')) {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            warnings.push(format!("baris {line_no}: bukan key = value, diabaikan"));
            continue;
        };
        saw_any_key = true;
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();

        macro_rules! bad {
            () => {
                warnings.push(format!(
                    "baris {line_no}: nilai {key} tidak dikenal ({value}), diabaikan"
                ))
            };
        }

        match key.as_str() {
            "version" => match parse_i64(value) {
                Some(v) => version = Some(v),
                None => bad!(),
            },
            "alarm_count" => match parse_i64(value) {
                Some(v) if v >= 0 => alarm_count = Some(v),
                _ => bad!(),
            },
            "zone_count" => match parse_i64(value) {
                Some(v) if v >= 0 => zone_count = Some(v),
                _ => bad!(),
            },
            "countdown_duration_ms" => match parse_u64(value) {
                Some(v) => countdown_duration_ms = Some(v),
                None => bad!(),
            },
            "countdown_end_wall_ms" => match parse_i64(value) {
                Some(v) => countdown_end_wall_ms = Some(v),
                None => bad!(),
            },
            "countdown_remaining_ms" => match parse_u64(value) {
                Some(v) => countdown_remaining_ms = Some(v),
                None => bad!(),
            },
            "countdown_state" => match parse_string(value) {
                Some(state) => countdown_state = Some(state.to_ascii_lowercase()),
                None => bad!(),
            },
            _ => match split_indexed_key(&key) {
                Some(("alarm", index, field)) => {
                    let entry = match partial_alarms.iter_mut().find(|e| e.index == index) {
                        Some(entry) => entry,
                        None => {
                            partial_alarms.push(PartialAlarm {
                                index,
                                ..PartialAlarm::default()
                            });
                            match partial_alarms.last_mut() {
                                Some(entry) => entry,
                                None => continue,
                            }
                        }
                    };
                    match field {
                        "id" => match parse_u64(value) {
                            Some(v) => entry.id = Some(v),
                            None => bad!(),
                        },
                        "time" => match parse_time_hm(value) {
                            Some(time) => entry.time = Some(time),
                            None => bad!(),
                        },
                        "label" => match parse_string(value) {
                            Some(label) => entry.label = Some(label),
                            None => bad!(),
                        },
                        "weekday_mask" | "mask" => match parse_weekday_mask(value) {
                            Some(mask) => entry.weekday_mask = Some(mask),
                            None => bad!(),
                        },
                        "enabled" => match parse_bool(value) {
                            Some(enabled) => entry.enabled = Some(enabled),
                            None => bad!(),
                        },
                        "last_fired_stamp" | "last_fired" => match parse_i64(value) {
                            Some(stamp) => entry.last_fired_stamp = Some(stamp),
                            None => bad!(),
                        },
                        _ => warnings.push(format!(
                            "baris {line_no}: kunci {key} tidak dikenal, diabaikan"
                        )),
                    }
                }
                Some(("zone", index, field)) => {
                    saw_zone_key = true;
                    let entry = match partial_zones.iter_mut().find(|e| e.index == index) {
                        Some(entry) => entry,
                        None => {
                            partial_zones.push(PartialZone {
                                index,
                                ..PartialZone::default()
                            });
                            match partial_zones.last_mut() {
                                Some(entry) => entry,
                                None => continue,
                            }
                        }
                    };
                    match field {
                        "label" => match parse_string(value) {
                            Some(label) => entry.label = Some(label),
                            None => bad!(),
                        },
                        "offset_minutes" | "offset" => match parse_i64(value) {
                            Some(v) if (-12 * 60..=14 * 60).contains(&v) => {
                                entry.offset_minutes = Some(v as i32)
                            }
                            _ => bad!(),
                        },
                        _ => warnings.push(format!(
                            "baris {line_no}: kunci {key} tidak dikenal, diabaikan"
                        )),
                    }
                }
                _ => warnings.push(format!(
                    "baris {line_no}: kunci {key} tidak dikenal, diabaikan"
                )),
            },
        }
    }

    match version {
        Some(1) => {}
        Some(other) => warnings.push(format!(
            "version = {other} tidak dikenal, dibaca sebisanya sebagai version 1"
        )),
        None if saw_any_key => {
            warnings.push("version tidak ada, dibaca sebagai version 1".to_string())
        }
        None => {}
    }

    // --- alarms ---------------------------------------------------
    partial_alarms.sort_by_key(|entry| entry.index);
    if let Some(count) = alarm_count {
        if count != partial_alarms.len() as i64 {
            warnings.push(format!(
                "alarm_count = {count} tapi ada {} entri alarm, entri yang ada dipakai",
                partial_alarms.len()
            ));
        }
    }
    let mut alarms: Vec<Alarm> = Vec::new();
    for entry in partial_alarms {
        let Some((hour, minute)) = entry.time else {
            warnings.push(format!(
                "alarm_{} tidak punya waktu yang valid, diabaikan",
                entry.index
            ));
            continue;
        };
        let id = entry.id.unwrap_or_else(|| u64::from(entry.index));
        if alarms.iter().any(|alarm| alarm.id == id) {
            warnings.push(format!("alarm_{} id {id} duplikat, diabaikan", entry.index));
            continue;
        }
        alarms.push(
            Alarm {
                id,
                hour,
                minute,
                label: entry.label.unwrap_or_default(),
                weekday_mask: entry.weekday_mask.unwrap_or(MASK_ONCE),
                enabled: entry.enabled.unwrap_or(true),
                last_fired_stamp: entry.last_fired_stamp,
            }
            .sanitized(),
        );
    }
    if alarms.len() > MAX_ALARMS {
        warnings.push(format!("alarm lebih dari {MAX_ALARMS}, sisanya diabaikan"));
        alarms.truncate(MAX_ALARMS);
    }

    // --- zones ------------------------------------------------------
    partial_zones.sort_by_key(|entry| entry.index);
    if let Some(count) = zone_count {
        if count != partial_zones.len() as i64 {
            warnings.push(format!(
                "zone_count = {count} tapi ada {} entri zone, entri yang ada dipakai",
                partial_zones.len()
            ));
        }
    }
    let mut zones: Vec<WorldZone> = Vec::new();
    for entry in partial_zones {
        let (Some(label), Some(offset)) = (entry.label, entry.offset_minutes) else {
            warnings.push(format!(
                "zone_{} tidak lengkap (label/offset), diabaikan",
                entry.index
            ));
            continue;
        };
        let zone = WorldZone::new(label, offset);
        if zones
            .iter()
            .any(|existing| existing.label.eq_ignore_ascii_case(&zone.label))
        {
            warnings.push(format!(
                "zone_{} label \"{}\" duplikat, diabaikan",
                entry.index, zone.label
            ));
            continue;
        }
        zones.push(zone);
    }
    if zones.len() > MAX_ZONES {
        warnings.push(format!("zone lebih dari {MAX_ZONES}, sisanya diabaikan"));
        zones.truncate(MAX_ZONES);
    }
    if zones.is_empty() && !saw_zone_key && zone_count != Some(0) {
        zones = preset_zones();
    }

    // --- countdown ----------------------------------------------------
    if countdown_end_wall_ms.is_some() && countdown_remaining_ms.is_some() {
        warnings.push(
            "countdown punya end_wall_ms dan remaining_ms sekaligus, end_wall_ms dipakai"
                .to_string(),
        );
    }
    let countdown_kind = match (countdown_end_wall_ms, countdown_remaining_ms) {
        (Some(end_wall_ms), _) => Some(PersistedCountdownKind::Running { end_wall_ms }),
        (None, Some(remaining_ms)) => Some(PersistedCountdownKind::Paused { remaining_ms }),
        (None, None) => None,
    };
    if let Some(state) = countdown_state.as_deref() {
        let consistent = matches!(
            (state, &countdown_kind),
            ("running", Some(PersistedCountdownKind::Running { .. }))
                | ("paused", Some(PersistedCountdownKind::Paused { .. }))
                | ("none" | "idle", None)
        );
        if !consistent {
            warnings.push(format!(
                "countdown_state = \"{state}\" tidak cocok dengan data timer, data timer dipakai"
            ));
        }
    }
    let duration_ms = match countdown_duration_ms {
        Some(duration) => duration,
        None => match &countdown_kind {
            Some(PersistedCountdownKind::Paused { remaining_ms }) => *remaining_ms,
            Some(PersistedCountdownKind::Running { .. }) => {
                warnings
                    .push("countdown_duration_ms tidak ada, durasi timer dianggap 0".to_string());
                0
            }
            None => 0,
        },
    };
    let countdown = countdown_kind.map(|kind| PersistedCountdown { duration_ms, kind });

    ParsedClock {
        data: ClockPersist {
            alarms,
            countdown,
            countdown_duration_ms: duration_ms,
            zones,
        },
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- stopwatch -------------------------------------------------

    #[test]
    fn stopwatch_pause_accumulates_only_running_time() {
        let mut sw = Stopwatch::new();
        assert_eq!(sw.state(), StopwatchState::Idle);
        assert_eq!(sw.elapsed_ms(10_000), 0);

        assert!(sw.start(1_000));
        assert!(!sw.start(2_000)); // already running: no reset
        assert_eq!(sw.elapsed_ms(4_500), 3_500);

        assert!(sw.pause(4_500));
        assert!(!sw.pause(5_000));
        assert_eq!(sw.elapsed_ms(99_000), 3_500); // frozen while paused

        assert!(sw.resume(10_000));
        assert_eq!(sw.elapsed_ms(11_250), 4_750); // paused gap excluded

        sw.reset();
        assert_eq!(sw.state(), StopwatchState::Idle);
        assert_eq!(sw.elapsed_ms(20_000), 0);
        assert!(sw.laps().is_empty());
    }

    #[test]
    fn stopwatch_laps_split_and_delta() {
        let mut sw = Stopwatch::new();
        assert!(sw.lap(0).is_none()); // idle
        assert!(sw.start(0));
        let lap1 = sw.lap(30_000).expect("running lap");
        assert_eq!(
            lap1,
            Lap {
                index: 1,
                split_ms: 30_000,
                delta_ms: 30_000
            }
        );
        assert!(sw.pause(40_000));
        assert!(sw.lap(40_000).is_none()); // paused
        assert!(sw.resume(100_000));
        let lap2 = sw.lap(125_000).expect("running lap");
        // Elapsed at lap2: 40s banked + 25s = 65s; delta 35s.
        assert_eq!(lap2.split_ms, 65_000);
        assert_eq!(lap2.delta_ms, 35_000);
        assert_eq!(sw.laps().len(), 2);
        assert_eq!(sw.fastest_lap().map(|lap| lap.index), Some(1));
        assert_eq!(sw.slowest_lap().map(|lap| lap.index), Some(2));
    }

    #[test]
    fn stopwatch_backwards_now_saturates() {
        let mut sw = Stopwatch::new();
        assert!(sw.start(5_000));
        assert_eq!(sw.elapsed_ms(4_000), 0);
    }

    #[test]
    fn duration_formatting() {
        assert_eq!(format_stopwatch_ms(0), "00:00.00");
        assert_eq!(format_stopwatch_ms(83_456), "01:23.45");
        assert_eq!(format_stopwatch_ms(3_723_000), "1:02:03.00");
        assert_eq!(format_countdown_ms(0), "00:00");
        assert_eq!(format_countdown_ms(1), "00:01"); // rounds up
        assert_eq!(format_countdown_ms(60_000), "01:00");
        assert_eq!(format_countdown_ms(3_661_000), "1:01:01");
        assert_eq!(format_hm(Locale::Id, 7, 5), "07.05");
        assert_eq!(format_hm(Locale::En, 0, 5), "12:05 AM");
        assert_eq!(format_hm(Locale::En, 13, 5), "1:05 PM");
        assert_eq!(format_offset_minutes(420), "UTC+07:00");
        assert_eq!(format_offset_minutes(-300), "UTC-05:00");
        assert_eq!(format_offset_minutes(330), "UTC+05:30");
        assert_eq!(format_offset_minutes(0), "UTC");
    }

    // --- countdown ---------------------------------------------------

    #[test]
    fn countdown_runs_pauses_and_resumes() {
        let mut cd = Countdown::new(60_000);
        assert_eq!(cd.state_at(0), CountdownState::Idle);
        assert_eq!(cd.remaining_ms(0), 60_000);
        assert_eq!(cd.end_wall_ms(), None);

        assert!(cd.start(1_000, 100_000));
        assert!(!cd.start(2_000, 101_000)); // already running
        assert_eq!(cd.remaining_ms(31_000), 30_000);
        assert_eq!(cd.end_wall_ms(), Some(160_000));
        assert!(!cd.is_finished(31_000));

        assert!(cd.pause(31_000));
        assert_eq!(cd.remaining_ms(999_000), 30_000); // frozen
        assert_eq!(cd.end_wall_ms(), None); // no deadline while paused

        assert!(cd.resume(50_000, 200_000));
        assert_eq!(cd.end_wall_ms(), Some(230_000)); // recomputed
        assert_eq!(cd.remaining_ms(79_999), 1);
        assert!(cd.is_finished(80_000));
        assert!(cd.update(80_000)); // rings exactly once
        assert!(!cd.update(81_000));
        assert_eq!(cd.state_at(81_000), CountdownState::Finished);
        assert_eq!(cd.remaining_ms(81_000), 0);
        assert_eq!(cd.progress(81_000), 1.0);
    }

    #[test]
    fn countdown_set_duration_and_zero_duration() {
        let mut cd = Countdown::new(60_000);
        assert!(cd.start(0, 0));
        cd.set_duration(10_000); // abandons the run
        assert_eq!(cd.state_at(5_000), CountdownState::Idle);
        assert_eq!(cd.remaining_ms(5_000), 10_000);

        cd.set_duration(0);
        assert!(cd.start(0, 0));
        assert!(cd.is_finished(0));
        assert_eq!(cd.end_wall_ms(), None);
    }

    #[test]
    fn countdown_from_persisted_future_and_expired() {
        // Deadline 30s ahead of the wall clock: still running.
        let cd = Countdown::from_persisted(130_000, 100_000, 5_000);
        assert_eq!(cd.state_at(5_000), CountdownState::Running);
        assert_eq!(cd.remaining_ms(5_000), 30_000);
        assert_eq!(cd.remaining_ms(20_000), 15_000);
        assert_eq!(cd.end_wall_ms(), Some(130_000));
        assert!(!cd.restored_expired());

        // Deadline passed while the app was closed.
        let cd = Countdown::from_persisted(90_000, 100_000, 5_000);
        assert_eq!(cd.state_at(5_000), CountdownState::Finished);
        assert_eq!(cd.remaining_ms(5_000), 0);
        assert!(cd.restored_expired());

        // Exactly at the deadline counts as expired.
        let cd = Countdown::from_persisted(100_000, 100_000, 5_000);
        assert!(cd.is_finished(5_000));
        assert!(cd.restored_expired());
    }

    #[test]
    fn countdown_persisted_roundtrip_via_snapshot() {
        let mut cd = Countdown::new(90_000);
        assert!(cd.start(0, 1_000_000));
        let snapshot = cd.to_persisted(30_000).expect("running snapshot");
        assert_eq!(
            snapshot,
            PersistedCountdown {
                duration_ms: 90_000,
                kind: PersistedCountdownKind::Running {
                    end_wall_ms: 1_090_000
                },
            }
        );
        // Restored 10 wall-seconds later, on a fresh monotonic clock.
        let restored = Countdown::restore(&snapshot, 1_040_000, 7_000);
        assert_eq!(restored.duration_ms(), 90_000); // original kept
        assert_eq!(restored.remaining_ms(7_000), 50_000);

        // Paused snapshots ignore wall time entirely.
        assert!(cd.pause(30_000));
        let snapshot = cd.to_persisted(30_000).expect("paused snapshot");
        assert_eq!(
            snapshot.kind,
            PersistedCountdownKind::Paused {
                remaining_ms: 60_000
            }
        );
        let restored = Countdown::restore(&snapshot, 9_999_999, 7_000);
        assert_eq!(restored.state_at(7_000), CountdownState::Paused);
        assert_eq!(restored.remaining_ms(123_456), 60_000);

        // Idle/finished have nothing to persist.
        assert!(Countdown::new(5_000).to_persisted(0).is_none());
    }

    // --- alarms --------------------------------------------------------

    fn alarm_0700(mask: u8) -> Alarm {
        Alarm::new(1, 7, 0, "Bangun").with_weekday_mask(mask)
    }

    #[test]
    fn alarm_next_fire_today_and_tomorrow() {
        let daily = alarm_0700(MASK_EVERY_DAY);
        // Monday (0) 06:30 -> today in 30 minutes.
        assert_eq!(next_fire_minutes(&daily, 0, 6 * 60 + 30), Some(30));
        // Monday 07:00 exactly: already due, next is tomorrow.
        let fire = daily.next_fire(0, 7 * 60).expect("daily alarm");
        assert_eq!(fire.minutes_until, MINUTES_PER_DAY);
        assert_eq!(fire.days_ahead, 1);
        assert_eq!(fire.weekday_mon0, 1);
        // Monday 07:01 -> tomorrow.
        assert_eq!(
            next_fire_minutes(&daily, 0, 7 * 60 + 1),
            Some(MINUTES_PER_DAY - 1)
        );
        // One-time behaves like daily for next-fire purposes.
        let once = alarm_0700(MASK_ONCE);
        assert_eq!(next_fire_minutes(&once, 0, 6 * 60), Some(60));
        assert_eq!(
            next_fire_minutes(&once, 0, 8 * 60),
            Some(MINUTES_PER_DAY - 60)
        );
    }

    #[test]
    fn alarm_next_fire_week_wrap() {
        // Mondays only; it is Friday (4) 08:00 -> Monday 07:00 is
        // 3 days ahead minus an hour.
        let mondays = alarm_0700(MASK_MON);
        let fire = mondays.next_fire(4, 8 * 60).expect("monday alarm");
        assert_eq!(fire.days_ahead, 3);
        assert_eq!(fire.weekday_mon0, 0);
        assert_eq!(fire.minutes_until, 3 * MINUTES_PER_DAY - 60);

        // Mondays only, Monday 08:00 (just missed) -> next week.
        let fire = mondays.next_fire(0, 8 * 60).expect("monday alarm");
        assert_eq!(fire.days_ahead, 7);
        assert_eq!(fire.minutes_until, 7 * MINUTES_PER_DAY - 60);

        // Weekdays only, Saturday (5) 06:00 -> Monday 07:00.
        let weekdays = alarm_0700(MASK_WEEKDAYS);
        let fire = weekdays.next_fire(5, 6 * 60).expect("weekday alarm");
        assert_eq!(fire.days_ahead, 2);
        assert_eq!(fire.weekday_mon0, 0);
    }

    #[test]
    fn alarm_next_fire_disabled_is_none() {
        let disabled = alarm_0700(MASK_EVERY_DAY).with_enabled(false);
        assert_eq!(next_fire_minutes(&disabled, 0, 0), None);
        assert_eq!(disabled.next_fire(0, 0), None);
    }

    #[test]
    fn alarm_due_check_and_last_fired_guard() {
        let daily = alarm_0700(MASK_EVERY_DAY);
        assert!(daily.is_due(0, 7 * 60, 20_261_216, None));
        assert!(!daily.is_due(0, 7 * 60 + 1, 20_261_216, None));
        // Already fired today: guard suppresses the repeat poll.
        assert!(!daily.is_due(0, 7 * 60, 20_261_216, Some(20_261_216)));
        // Fired yesterday does not suppress today.
        assert!(daily.is_due(0, 7 * 60, 20_261_216, Some(20_261_215)));
        // Weekday mask: weekdays-only alarm is not due on Saturday.
        let weekdays = alarm_0700(MASK_WEEKDAYS);
        assert!(!weekdays.is_due(5, 7 * 60, 20_261_219, None));
        assert!(weekdays.is_due(4, 7 * 60, 20_261_218, None));
        // Disabled never due.
        assert!(!daily
            .clone()
            .with_enabled(false)
            .is_due(0, 7 * 60, 20_261_216, None));
        // Grace window fires a few minutes late, but not early.
        assert!(daily.is_due_within(0, 7 * 60 + 3, 20_261_216, None, 5));
        assert!(!daily.is_due_within(0, 7 * 60 - 1, 20_261_216, None, 5));
    }

    #[test]
    fn alarm_scheduler_fires_once_and_disables_once_alarms() {
        let mut alarms = vec![Alarm::new(1, 7, 0, "sekali"), alarm_0700(MASK_EVERY_DAY)];
        alarms[1].id = 2;
        let mut scheduler = AlarmScheduler::new();

        // Monday 07:00: both fire.
        assert_eq!(
            scheduler.poll(&mut alarms, 0, 7 * 60, 20_261_214),
            vec![1, 2]
        );
        // Same minute polled again: guard blocks both.
        assert!(scheduler
            .poll(&mut alarms, 0, 7 * 60, 20_261_214)
            .is_empty());
        // One-time alarm disabled itself; daily stays enabled.
        assert!(!alarms[0].enabled);
        assert!(alarms[1].enabled);
        // Tuesday 07:00: only the daily alarm fires.
        assert_eq!(scheduler.poll(&mut alarms, 1, 7 * 60, 20_261_215), vec![2]);
    }

    #[test]
    fn alarm_last_fired_survives_restart_via_persisted_stamp() {
        // M8: fire, persist, reload, restart inside the grace
        // window — the alarm must not ring again.
        let mut alarms = vec![alarm_0700(MASK_EVERY_DAY)];
        alarms[0].id = 9;
        let mut scheduler = AlarmScheduler::new();
        assert_eq!(
            scheduler.poll_with_grace(&mut alarms, 2, 7 * 60 + 1, 20_261_216, 2),
            vec![9]
        );
        assert_eq!(alarms[0].last_fired_stamp, Some(20_261_216));

        let persist = ClockPersist {
            alarms,
            ..ClockPersist::default()
        };
        let text = clock_to_toml(&persist);
        assert!(text.contains("alarm_1_last_fired_stamp = 20261216"));
        let parsed = parse_clock_toml(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        let mut reloaded = parsed.data.alarms;
        assert_eq!(reloaded[0].last_fired_stamp, Some(20_261_216));

        // Fresh scheduler seeded from the file: silent in the grace
        // window, fires again tomorrow.
        let mut restarted = AlarmScheduler::from_alarms(&reloaded);
        assert!(restarted
            .poll_with_grace(&mut reloaded, 2, 7 * 60 + 1, 20_261_216, 2)
            .is_empty());
        assert_eq!(
            restarted.poll_with_grace(&mut reloaded, 3, 7 * 60, 20_261_217, 2),
            vec![9]
        );
        // Even an unseeded scheduler honours the stamp on the alarm.
        let mut unseeded = AlarmScheduler::new();
        assert!(unseeded
            .poll_with_grace(&mut reloaded, 3, 7 * 60, 20_261_217, 2)
            .is_empty());
        // sync_last_fired copies tracked stamps back for saving.
        let mut fresh = vec![Alarm::new(9, 7, 0, "")];
        restarted.sync_last_fired(&mut fresh);
        assert_eq!(fresh[0].last_fired_stamp, Some(20_261_217));
    }

    #[test]
    fn alarm_cap_is_the_parse_cap() {
        // M8: UI and parser share MAX_ALARMS; alarm 129 in a file is
        // dropped with a warning, so the UI must stop at the cap.
        assert_eq!(MAX_ALARMS, 128);
        let mut text = String::from("version = 1\n");
        for n in 1..=(MAX_ALARMS + 1) {
            text.push_str(&format!("alarm_{n}_id = {n}\nalarm_{n}_time = \"07:00\"\n"));
        }
        let parsed = parse_clock_toml(&text);
        assert_eq!(parsed.data.alarms.len(), MAX_ALARMS);
        assert!(!parsed.warnings.is_empty());
    }

    #[test]
    fn weekday_conversions_roundtrip() {
        // Win32: 0=Sun..6=Sat. Mon0: 0=Mon..6=Sun.
        assert_eq!(weekday_mon0_from_win32(0), 6); // Sunday
        assert_eq!(weekday_mon0_from_win32(1), 0); // Monday
        assert_eq!(weekday_mon0_from_win32(3), 2); // Wednesday
        for win32 in 0..7 {
            assert_eq!(
                weekday_win32_from_mon0(weekday_mon0_from_win32(win32)),
                win32
            );
        }
        // Wednesday 16 Dec 2026 07:00 local: a weekday alarm is due.
        let now = BrokenDownTime {
            year: 2026,
            month: 12,
            day: 16,
            weekday: 3,
            hour: 7,
            minute: 0,
            second: 30,
        };
        assert!(alarm_0700(MASK_WEEKDAYS).is_due_at(&now, None));
        assert_eq!(day_stamp(&now), 20_261_216);
        assert_eq!(minutes_of_day(&now), 7 * 60);
    }

    // --- world zones ---------------------------------------------------

    fn utc(
        year: i32,
        month: u32,
        day: u32,
        weekday: u32,
        hour: u32,
        minute: u32,
    ) -> BrokenDownTime {
        BrokenDownTime {
            year,
            month,
            day,
            weekday,
            hour,
            minute,
            second: 0,
        }
    }

    #[test]
    fn zone_presets_have_expected_offsets() {
        let presets = preset_zones();
        assert_eq!(presets.len(), 7);
        let offset = |label: &str| {
            presets
                .iter()
                .find(|zone| zone.label.contains(label))
                .map(|zone| zone.utc_offset_minutes)
        };
        assert_eq!(offset("Jakarta"), Some(420));
        assert_eq!(offset("WITA"), Some(480));
        assert_eq!(offset("Jayapura"), Some(540));
        assert_eq!(offset("London"), Some(0));
        assert_eq!(offset("New York"), Some(-300));
        assert_eq!(offset("Tokyo"), Some(540));
        assert_eq!(offset("Sydney"), Some(600));
    }

    #[test]
    fn zone_wrap_forward_and_backward() {
        // Wednesday 16 Dec 2026 20:30 UTC -> Jakarta Thu 03:30.
        let jakarta = WorldZone::new("Jakarta (WIB)", 420);
        let zoned = jakarta.local_time(&utc(2026, 12, 16, 3, 20, 30));
        assert_eq!(zoned.day_shift, 1);
        assert_eq!(zoned.time.day, 17);
        assert_eq!(zoned.time.weekday, 4); // Thursday (Win32)
        assert_eq!((zoned.time.hour, zoned.time.minute), (3, 30));

        // Wednesday 02:00 UTC -> New York Tuesday 21:00 previous day.
        let new_york = WorldZone::new("New York", -300);
        let zoned = new_york.local_time(&utc(2026, 12, 16, 3, 2, 0));
        assert_eq!(zoned.day_shift, -1);
        assert_eq!(zoned.time.day, 15);
        assert_eq!(zoned.time.weekday, 2); // Tuesday
        assert_eq!((zoned.time.hour, zoned.time.minute), (21, 0));

        // Same-day conversion has no shift; half-hour offsets work.
        let kolkata = WorldZone::new("Kolkata", 330);
        let zoned = kolkata.local_time(&utc(2026, 12, 16, 3, 10, 0));
        assert_eq!(zoned.day_shift, 0);
        assert_eq!((zoned.time.hour, zoned.time.minute), (15, 30));
        assert_eq!(zoned.time.day, 16);
    }

    #[test]
    fn zone_wrap_month_year_and_leap_boundaries() {
        let jakarta = WorldZone::new("Jakarta (WIB)", 420);
        // 31 Dec 2026 (Thu) 18:00 UTC -> 1 Jan 2027 (Fri) 01:00 WIB.
        let zoned = jakarta.local_time(&utc(2026, 12, 31, 4, 18, 0));
        assert_eq!(
            (zoned.time.year, zoned.time.month, zoned.time.day),
            (2027, 1, 1)
        );
        assert_eq!(zoned.time.weekday, 5);
        assert_eq!(zoned.time.hour, 1);

        let new_york = WorldZone::new("New York", -300);
        // 1 Mar 2028 (Wed) 02:00 UTC -> 29 Feb 2028 21:00 EST (leap).
        let zoned = new_york.local_time(&utc(2028, 3, 1, 3, 2, 0));
        assert_eq!(
            (zoned.time.year, zoned.time.month, zoned.time.day),
            (2028, 2, 29)
        );
        // Same date in a non-leap year -> 28 Feb.
        let zoned = new_york.local_time(&utc(2027, 3, 1, 1, 2, 0));
        assert_eq!(
            (zoned.time.year, zoned.time.month, zoned.time.day),
            (2027, 2, 28)
        );

        // Civil conversion round-trips across a wide range.
        for days in (-100_000..=100_000).step_by(977) {
            let (year, month, day) = civil_from_days(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
    }

    // --- persistence ---------------------------------------------------

    fn sample_persist() -> ClockPersist {
        ClockPersist {
            alarms: vec![
                Alarm::new(1, 7, 0, "Bangun pagi")
                    .with_weekday_mask(MASK_WEEKDAYS)
                    .with_last_fired_stamp(Some(20261216)),
                Alarm::new(2, 21, 30, "Obat \"malam\" | #penting\nbaris kedua").with_enabled(false),
            ],
            countdown: Some(PersistedCountdown {
                duration_ms: 600_000,
                kind: PersistedCountdownKind::Running {
                    end_wall_ms: 1_765_000_000_000,
                },
            }),
            countdown_duration_ms: 600_000,
            zones: vec![
                WorldZone::new("Jakarta (WIB)", 420),
                WorldZone::new("New York", -300),
            ],
        }
    }

    #[test]
    fn serialize_roundtrip_preserves_everything() {
        let original = sample_persist();
        let text = clock_to_toml(&original);
        assert!(text.contains("version = 1"));
        let parsed = parse_clock_toml(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.data, original);

        // Paused countdown and empty alarm/zone lists round-trip too.
        let paused = ClockPersist {
            alarms: Vec::new(),
            countdown: Some(PersistedCountdown {
                duration_ms: 300_000,
                kind: PersistedCountdownKind::Paused {
                    remaining_ms: 123_456,
                },
            }),
            countdown_duration_ms: 300_000,
            zones: Vec::new(),
        };
        let parsed = parse_clock_toml(&clock_to_toml(&paused));
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.data, paused);

        // Defaults round-trip (preset zones, no alarms/countdown).
        let parsed = parse_clock_toml(&clock_to_toml(&ClockPersist::default()));
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.data, ClockPersist::default());
    }

    #[test]
    fn parse_empty_input_gives_defaults() {
        for input in ["", "\n\n", "# cuma komentar\n"] {
            let parsed = parse_clock_toml(input);
            assert_eq!(parsed.data, ClockPersist::default());
            assert!(
                parsed.warnings.is_empty(),
                "{input:?} -> {:?}",
                parsed.warnings
            );
        }
    }

    #[test]
    fn parse_corrupt_input_warns_and_keeps_what_it_can() {
        let parsed = parse_clock_toml(
            "version = 99\n\
             ini bukan toml\n\
             alarm_count = 3\n\
             alarm_1_id = 1\n\
             alarm_1_time = \"25:99\"\n\
             alarm_1_label = \"rusak\"\n\
             alarm_2_id = 1\n\
             alarm_2_time = \"07:00\"\n\
             alarm_2_weekday_mask = 999\n\
             alarm_3_id = 1\n\
             alarm_3_time = \"08:00\"\n\
             zone_1_label = \"Jakarta (WIB)\"\n\
             zone_1_offset_minutes = 420\n\
             zone_2_label = \"Jakarta (WIB)\"\n\
             zone_2_offset_minutes = 420\n\
             zone_3_offset_minutes = 99999\n\
             countdown_end_wall_ms = bukan-angka\n\
             kunci_asing = 42\n",
        );
        // alarm_1 dropped (bad time), alarm_2 kept with mask repaired
        // to once (bad mask ignored), alarm_3 dropped (duplicate id).
        assert_eq!(parsed.data.alarms.len(), 1);
        assert_eq!(parsed.data.alarms[0].id, 1);
        assert_eq!(parsed.data.alarms[0].weekday_mask, MASK_ONCE);
        // Duplicate zone label dropped; zone_3 incomplete dropped.
        assert_eq!(parsed.data.zones.len(), 1);
        assert_eq!(parsed.data.zones[0].utc_offset_minutes, 420);
        assert!(parsed.data.countdown.is_none());
        assert!(parsed.warnings.len() >= 8, "{:?}", parsed.warnings);
    }

    #[test]
    fn parse_lenient_hand_edits() {
        let parsed = parse_clock_toml(
            "alarm_1_time = 7.05 # pakai titik, tanpa kutip\n\
             alarm_1_weekday_mask = \"sen,rab,jum\"\n\
             alarm_1_enabled = ya\n\
             zone_1_label = 'Tokyo'\n\
             zone_1_offset = 540\n\
             countdown_remaining_ms = 60_000\n",
        );
        assert_eq!(parsed.data.alarms.len(), 1);
        let alarm = &parsed.data.alarms[0];
        assert_eq!((alarm.hour, alarm.minute), (7, 5));
        assert_eq!(alarm.weekday_mask, MASK_MON | MASK_WED | MASK_FRI);
        assert!(alarm.enabled);
        assert_eq!(alarm.id, 1); // defaulted from entry index
        assert_eq!(parsed.data.zones.len(), 1);
        assert_eq!(parsed.data.zones[0].label, "Tokyo");
        // Paused countdown without a duration: duration = remaining.
        assert_eq!(
            parsed.data.countdown,
            Some(PersistedCountdown {
                duration_ms: 60_000,
                kind: PersistedCountdownKind::Paused {
                    remaining_ms: 60_000
                },
            })
        );
        // Only the missing-version warning.
        assert_eq!(parsed.warnings.len(), 1, "{:?}", parsed.warnings);
    }

    #[test]
    fn parse_hostile_input_does_not_panic() {
        for input in [
            "=",
            "== = =",
            "alarm_1_time = \"",
            "alarm_999999999_time = \"07:00\"",
            "version = 999999999999999999999999",
            "countdown_end_wall_ms = -9999999999999999999",
            "\u{0}\u{1} = \u{2}",
            "zone_1_label = \"x\" # komentar \"berkutip\"\nzone_1_offset_minutes = 60",
        ] {
            let parsed = parse_clock_toml(input);
            // Whatever survived must be in range.
            for alarm in &parsed.data.alarms {
                assert!(alarm.hour <= 23 && alarm.minute <= 59);
                assert_eq!(alarm.weekday_mask & !MASK_EVERY_DAY, 0);
            }
            for zone in &parsed.data.zones {
                assert!((-720..=840).contains(&zone.utc_offset_minutes));
            }
        }
        let long = "x".repeat(100_000);
        let _ = parse_clock_toml(&long);
    }

    #[test]
    fn snooze_due_window() {
        let until = snooze_until_ms(1_000_000);
        assert_eq!(until, 1_000_000 + SNOOZE_MS);
        assert!(!snooze_due(until, until - 1, 60_000));
        assert!(snooze_due(until, until, 60_000));
        assert!(snooze_due(until, until + 60_000, 60_000));
        assert!(!snooze_due(until, until + 60_001, 60_000));
    }
}
