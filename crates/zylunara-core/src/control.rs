//! Control-center state model (Phase 5): one snapshot per control,
//! optimistic changes with rollback, and honest unavailable states.
//!
//! The Windows layer reports facts (volume read from Core Audio, radio
//! state from Native Wi-Fi, …) and executes commands; every decision
//! about what the panel shows lives here as pure values so the
//! two-way sync rules are unit-testable without Windows:
//!
//! * The UI draws a [`ControlState`] snapshot, never a guess.
//! * A user action moves the snapshot to `Changing` (optimistic target
//!   shown, previous value remembered). Confirmation from the OS —
//!   event callback or re-read — settles it to `Ready`.
//! * Failure or timeout rolls back to the previous value and records
//!   a human-readable reason; nothing flips silently.
//! * An external change (keyboard volume keys, Windows Settings)
//!   always wins over an in-flight optimistic change.
//! * Controls Windows gives no public API for (Bluetooth power,
//!   Focus / Do Not Disturb) stay `Unavailable` with a reason the UI
//!   turns into a deep-link, never a fake toggle.

/// Which control a snapshot/command belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControlId {
    Wifi,
    Bluetooth,
    DarkMode,
    /// Zylunara's own quiet mode (holds Zylunara's badge/internal
    /// notices). This is NOT Windows Focus/DND — the UI labels it so.
    Quiet,
    Volume,
    Brightness,
}

/// Why a control cannot be read or changed right now. The UI maps
/// each variant to a localized human sentence; raw OS error codes
/// never reach the panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    /// No such device on this machine (no Wi-Fi adapter, no audio
    /// endpoint, no controllable display).
    NoDevice,
    /// A hardware switch or airplane mode wins over software state.
    HardwareSwitch,
    /// Windows denied access (privacy setting / policy).
    PermissionDenied,
    /// No documented public API exists; use Windows Settings.
    OsManaged,
    /// Windows notification capture needs a signed package identity
    /// (helper not installed yet). Used by the notification center.
    HelperNotInstalled,
    /// The OS call failed; retrying may work.
    Failed,
}

impl UnavailableReason {
    /// i18n key for the human sentence shown under the control.
    pub fn i18n_key(self) -> &'static str {
        match self {
            UnavailableReason::NoDevice => "control.unavailable.no_device",
            UnavailableReason::HardwareSwitch => "control.unavailable.hardware_switch",
            UnavailableReason::PermissionDenied => "control.unavailable.permission",
            UnavailableReason::OsManaged => "control.unavailable.os_managed",
            UnavailableReason::HelperNotInstalled => "control.unavailable.helper",
            UnavailableReason::Failed => "control.unavailable.failed",
        }
    }
}

/// Snapshot of one control's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlState<T> {
    /// Not read yet (panel just opened, worker still answering).
    Unknown,
    /// Cannot be used; the UI shows the reason, not a dead toggle.
    Unavailable(UnavailableReason),
    /// Known value, in sync with the OS as far as we can tell.
    Ready(T),
    /// Optimistic change in flight: show `target`, roll back to
    /// `previous` if the OS does not confirm by `deadline_ms`.
    Changing {
        target: T,
        previous: T,
        deadline_ms: u64,
    },
}

impl<T: Copy + PartialEq> ControlState<T> {
    /// The value the UI should display, if any.
    pub fn display_value(&self) -> Option<T> {
        match self {
            ControlState::Ready(v) => Some(*v),
            ControlState::Changing { target, .. } => Some(*target),
            ControlState::Unknown | ControlState::Unavailable(_) => None,
        }
    }

    pub fn is_changing(&self) -> bool {
        matches!(self, ControlState::Changing { .. })
    }

    /// Record a value read from the OS. External truth always wins,
    /// including over an optimistic change still in flight.
    pub fn on_os_value(&mut self, value: T) {
        *self = ControlState::Ready(value);
    }

    /// Record that the OS side is unavailable (device removed,
    /// permission revoked, …).
    pub fn on_unavailable(&mut self, reason: UnavailableReason) {
        *self = ControlState::Unavailable(reason);
    }

    /// Start an optimistic change. Only legal from `Ready` with a
    /// different target; returns whether the change was accepted
    /// (the caller then sends the command to the worker).
    pub fn begin_change(&mut self, target: T, now_ms: u64, timeout_ms: u64) -> bool {
        match *self {
            ControlState::Ready(previous) if previous != target => {
                *self = ControlState::Changing {
                    target,
                    previous,
                    deadline_ms: now_ms.saturating_add(timeout_ms),
                };
                true
            }
            _ => false,
        }
    }

    /// The worker reported the change failed: roll back to the
    /// previous value. Returns the reason to surface, if any.
    pub fn on_change_failed(&mut self) -> bool {
        match *self {
            ControlState::Changing { previous, .. } => {
                *self = ControlState::Ready(previous);
                true
            }
            _ => false,
        }
    }

    /// Advance time; an unconfirmed change past its deadline rolls
    /// back. Returns true when a rollback happened (UI must redraw
    /// and tell the user).
    pub fn tick(&mut self, now_ms: u64) -> bool {
        match *self {
            ControlState::Changing {
                previous,
                deadline_ms,
                ..
            } if now_ms >= deadline_ms => {
                *self = ControlState::Ready(previous);
                true
            }
            _ => false,
        }
    }
}

/// Master volume as the panel shows it: percent + mute. The Windows
/// scalar is already perceptually tapered, so percent maps linearly
/// (no double taper) and matches the Windows volume flyout number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeState {
    pub percent: u8,
    pub muted: bool,
}

pub fn volume_percent_to_scalar(percent: u8) -> f32 {
    percent.min(100) as f32 / 100.0
}

pub fn volume_scalar_to_percent(scalar: f32) -> u8 {
    if !scalar.is_finite() {
        return 0;
    }
    (scalar.clamp(0.0, 1.0) * 100.0).round() as u8
}

/// Normalize a raw brightness range (DDC/CI min/current/max, where
/// min is often > 0) to a percent. Degenerate ranges report 0
/// rather than dividing by zero.
pub fn brightness_raw_to_percent(min: u32, current: u32, max: u32) -> u8 {
    if max <= min {
        return 0;
    }
    let clamped = current.clamp(min, max);
    (((clamped - min) as u64 * 100) / (max - min) as u64) as u8
}

/// Inverse of [`brightness_raw_to_percent`], clamped into the range.
pub fn brightness_percent_to_raw(min: u32, percent: u8, max: u32) -> u32 {
    if max <= min {
        return min;
    }
    let span = (max - min) as u64;
    min + ((span * percent.min(100) as u64 + 50) / 100) as u32
}

/// Percent for a pointer x inside a slider track rectangle
/// (click-to-jump and drag share this). NaN-safe, clamped 0..=100.
pub fn slider_percent(track_x: f32, track_width: f32, pointer_x: f32) -> u8 {
    if !track_width.is_finite() || track_width <= 0.0 || !pointer_x.is_finite() {
        return 0;
    }
    let fraction = ((pointer_x - track_x) / track_width).clamp(0.0, 1.0);
    (fraction * 100.0).round() as u8
}

/// How long an optimistic change may stay unconfirmed before the
/// panel rolls back and says so. Radios are slow; volume is not.
pub fn change_timeout_ms(id: ControlId) -> u64 {
    match id {
        ControlId::Wifi | ControlId::Bluetooth => 6_000,
        ControlId::Brightness => 4_000,
        ControlId::Volume | ControlId::DarkMode | ControlId::Quiet => 2_000,
    }
}

/// Everything the control panel draws, in one snapshot. The host
/// owns one of these and feeds it worker events; the panel is a
/// pure function of it.
#[derive(Debug, Clone, PartialEq)]
pub struct ControlSnapshot {
    pub wifi: ControlState<bool>,
    /// Connected SSID when Wi-Fi is on and readable.
    pub wifi_ssid: Option<String>,
    pub bluetooth: ControlState<bool>,
    pub dark_mode: ControlState<bool>,
    /// Zylunara-internal quiet mode (not Windows Focus).
    pub quiet: ControlState<bool>,
    pub volume: ControlState<VolumeState>,
    pub brightness: ControlState<u8>,
    /// Display the brightness slider drives, when known.
    pub brightness_label: Option<String>,
    /// Last failure worth telling the user about (control + reason),
    /// cleared when the panel closes or a new action starts.
    pub last_error: Option<(ControlId, UnavailableReason)>,
}

impl Default for ControlSnapshot {
    fn default() -> Self {
        ControlSnapshot {
            wifi: ControlState::Unknown,
            wifi_ssid: None,
            // No documented Win32 Bluetooth power API: honest
            // deep-link state from the start, never a fake toggle.
            bluetooth: ControlState::Unavailable(UnavailableReason::OsManaged),
            dark_mode: ControlState::Unknown,
            quiet: ControlState::Ready(false),
            volume: ControlState::Unknown,
            brightness: ControlState::Unknown,
            brightness_label: None,
            last_error: None,
        }
    }
}

impl ControlSnapshot {
    /// Advance all in-flight changes; returns the controls that
    /// rolled back on timeout so the UI can redraw + report.
    pub fn tick(&mut self, now_ms: u64) -> Vec<ControlId> {
        let mut rolled_back = Vec::new();
        if self.wifi.tick(now_ms) {
            rolled_back.push(ControlId::Wifi);
        }
        if self.bluetooth.tick(now_ms) {
            rolled_back.push(ControlId::Bluetooth);
        }
        if self.dark_mode.tick(now_ms) {
            rolled_back.push(ControlId::DarkMode);
        }
        if self.quiet.tick(now_ms) {
            rolled_back.push(ControlId::Quiet);
        }
        if self.volume.tick(now_ms) {
            rolled_back.push(ControlId::Volume);
        }
        if self.brightness.tick(now_ms) {
            rolled_back.push(ControlId::Brightness);
        }
        if let Some(first) = rolled_back.first() {
            self.last_error = Some((*first, UnavailableReason::Failed));
        }
        rolled_back
    }

    pub fn any_changing(&self) -> bool {
        self.wifi.is_changing()
            || self.bluetooth.is_changing()
            || self.dark_mode.is_changing()
            || self.quiet.is_changing()
            || self.volume.is_changing()
            || self.brightness.is_changing()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn optimistic_change_confirms_and_rolls_back() {
        let mut state = ControlState::Ready(false);
        assert!(state.begin_change(true, 1_000, 6_000));
        assert_eq!(state.display_value(), Some(true));
        assert!(state.is_changing());
        // OS confirms.
        state.on_os_value(true);
        assert_eq!(state, ControlState::Ready(true));

        // Failure rolls back to the previous value.
        assert!(state.begin_change(false, 2_000, 6_000));
        assert!(state.on_change_failed());
        assert_eq!(state, ControlState::Ready(true));
    }

    #[test]
    fn timeout_rolls_back_exactly_at_deadline() {
        let mut state = ControlState::Ready(40u8);
        assert!(state.begin_change(80, 1_000, 2_000));
        assert!(!state.tick(2_999));
        assert_eq!(state.display_value(), Some(80));
        assert!(state.tick(3_000));
        assert_eq!(state, ControlState::Ready(40));
        // Settled states never roll back.
        assert!(!state.tick(99_000));
    }

    #[test]
    fn external_value_wins_over_optimistic() {
        let mut state = ControlState::Ready(false);
        assert!(state.begin_change(true, 0, 6_000));
        // Someone flipped it in Windows Settings meanwhile.
        state.on_os_value(false);
        assert_eq!(state, ControlState::Ready(false));
    }

    #[test]
    fn illegal_changes_are_rejected() {
        let mut unknown: ControlState<bool> = ControlState::Unknown;
        assert!(!unknown.begin_change(true, 0, 100));
        let mut unavailable = ControlState::Unavailable(UnavailableReason::OsManaged);
        assert!(!unavailable.begin_change(true, 0, 100));
        let mut ready = ControlState::Ready(true);
        // No-op change to the same value is not a change.
        assert!(!ready.begin_change(true, 0, 100));
        assert_eq!(ready, ControlState::Ready(true));
    }

    #[test]
    fn volume_mapping_clamps_and_round_trips() {
        assert_eq!(volume_percent_to_scalar(0), 0.0);
        assert_eq!(volume_percent_to_scalar(100), 1.0);
        assert_eq!(volume_percent_to_scalar(255), 1.0);
        assert_eq!(volume_scalar_to_percent(0.5), 50);
        assert_eq!(volume_scalar_to_percent(1.7), 100);
        assert_eq!(volume_scalar_to_percent(-0.2), 0);
        assert_eq!(volume_scalar_to_percent(f32::NAN), 0);
        for percent in [0u8, 1, 33, 50, 99, 100] {
            assert_eq!(
                volume_scalar_to_percent(volume_percent_to_scalar(percent)),
                percent
            );
        }
    }

    #[test]
    fn brightness_normalization_handles_offset_ranges() {
        // DDC/CI monitor with min > 0.
        assert_eq!(brightness_raw_to_percent(20, 20, 120), 0);
        assert_eq!(brightness_raw_to_percent(20, 70, 120), 50);
        assert_eq!(brightness_raw_to_percent(20, 120, 120), 100);
        assert_eq!(brightness_raw_to_percent(20, 5, 120), 0);
        assert_eq!(brightness_raw_to_percent(20, 999, 120), 100);
        assert_eq!(brightness_percent_to_raw(20, 50, 120), 70);
        assert_eq!(brightness_percent_to_raw(20, 0, 120), 20);
        assert_eq!(brightness_percent_to_raw(20, 100, 120), 120);
        // Degenerate range never divides by zero.
        assert_eq!(brightness_raw_to_percent(50, 50, 50), 0);
        assert_eq!(brightness_percent_to_raw(50, 80, 50), 50);
    }

    #[test]
    fn slider_percent_clamps() {
        assert_eq!(slider_percent(100.0, 200.0, 100.0), 0);
        assert_eq!(slider_percent(100.0, 200.0, 200.0), 50);
        assert_eq!(slider_percent(100.0, 200.0, 300.0), 100);
        assert_eq!(slider_percent(100.0, 200.0, 0.0), 0);
        assert_eq!(slider_percent(100.0, 200.0, 999.0), 100);
        assert_eq!(slider_percent(100.0, 0.0, 150.0), 0);
        assert_eq!(slider_percent(100.0, 200.0, f32::NAN), 0);
    }

    #[test]
    fn snapshot_defaults_are_honest() {
        let snapshot = ControlSnapshot::default();
        // Bluetooth has no public power API: unavailable, not fake.
        assert_eq!(
            snapshot.bluetooth,
            ControlState::Unavailable(UnavailableReason::OsManaged)
        );
        assert_eq!(snapshot.quiet, ControlState::Ready(false));
        assert!(!snapshot.any_changing());
    }

    #[test]
    fn snapshot_tick_reports_rollbacks() {
        let mut snapshot = ControlSnapshot {
            wifi: ControlState::Ready(true),
            volume: ControlState::Ready(VolumeState {
                percent: 30,
                muted: false,
            }),
            ..ControlSnapshot::default()
        };
        assert!(snapshot.wifi.begin_change(false, 0, 6_000));
        assert!(snapshot.volume.begin_change(
            VolumeState {
                percent: 60,
                muted: false
            },
            0,
            2_000
        ));
        assert!(snapshot.any_changing());
        let rolled = snapshot.tick(2_500);
        assert_eq!(rolled, vec![ControlId::Volume]);
        assert_eq!(snapshot.volume.display_value().map(|v| v.percent), Some(30));
        assert!(snapshot.last_error.is_some());
        let rolled = snapshot.tick(7_000);
        assert_eq!(rolled, vec![ControlId::Wifi]);
        assert!(!snapshot.any_changing());
    }
}
