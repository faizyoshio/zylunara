//! Phase 9 render policy: which renderer runs, whether a surface
//! gets an acrylic backdrop, and how frames are paced.
//!
//! Everything here is a pure decision over facts the platform layer
//! reports (did the GPU probe succeed, is this a remote session, is
//! Windows transparency on). No Win32, no Direct2D, no DWM: the host
//! probes, this module decides, the render crate draws. That split
//! keeps the fallback rules — the part that must never strand the
//! user with a blank shell — unit-testable on any OS.
//!
//! Policy summary:
//!
//! * `RendererPreference::Cpu` always runs on CPU.
//! * `RendererPreference::Gpu` runs on GPU whenever the probe
//!   succeeded; an explicit choice overrides the remote-session and
//!   reduce-transparency heuristics, but never a failed probe.
//! * `RendererPreference::Auto` prefers GPU, and falls back to CPU
//!   for a failed probe, a remote session, or reduce-transparency
//!   (opaque surfaces gain little from the GPU path).
//! * Acrylic backdrop blur is Bar/Panel only — the Dock never gets
//!   it (it resizes every frame while magnifying) — and requires
//!   the GPU renderer, Windows transparency effects on, and
//!   reduce-transparency off. Those gates veto even an explicit
//!   `BlurPreference::Acrylic`.
//! * GPU frames pace off the compositor clock when it is available;
//!   everything else paces off a timer. Animation steps clamp `dt`
//!   so a hitch or wake-from-sleep cannot teleport a spring.

/// Which renderer the user asked for (`renderer` in settings.toml).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum RendererPreference {
    /// GPU when the probe passes and no heuristic vetoes it.
    #[default]
    Auto,
    /// GPU whenever the probe passes.
    Gpu,
    /// Always the CPU (layered-window) renderer.
    Cpu,
}

impl RendererPreference {
    /// Canonical settings-file value.
    pub fn as_str(self) -> &'static str {
        match self {
            RendererPreference::Auto => "auto",
            RendererPreference::Gpu => "gpu",
            RendererPreference::Cpu => "cpu",
        }
    }

    /// Parse a settings-file value, accepting Indonesian and English
    /// aliases. Case, surrounding whitespace, and `-`/`_`/space
    /// separators are ignored (`"Perangkat Keras"` == `"perangkat-keras"`).
    pub fn parse(value: &str) -> Option<RendererPreference> {
        match normalize(value).as_str() {
            "auto" | "otomatis" => Some(RendererPreference::Auto),
            "gpu" | "hardware" | "perangkatkeras" | "direct2d" | "d2d" => {
                Some(RendererPreference::Gpu)
            }
            "cpu" | "software" | "perangkatlunak" | "lunak" => Some(RendererPreference::Cpu),
            _ => None,
        }
    }
}

/// Whether glass surfaces get a blurred (acrylic) backdrop
/// (`backdrop` in settings.toml; the `Settings` field is `blur`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub enum BlurPreference {
    /// Acrylic wherever the gates in [`decide_blur`] allow it.
    #[default]
    Auto,
    /// Acrylic wherever the gates allow it, as an explicit choice.
    /// Outcomes match `Auto` today; the distinction records intent
    /// (and the reason reported) if `Auto` grows heuristics later.
    Acrylic,
    /// Never acrylic; surfaces use their translucent tint only.
    None,
}

impl BlurPreference {
    /// Canonical settings-file value.
    pub fn as_str(self) -> &'static str {
        match self {
            BlurPreference::Auto => "auto",
            BlurPreference::Acrylic => "acrylic",
            BlurPreference::None => "none",
        }
    }

    /// Parse a settings-file value, accepting Indonesian and English
    /// aliases, with the same normalization as
    /// [`RendererPreference::parse`].
    pub fn parse(value: &str) -> Option<BlurPreference> {
        match normalize(value).as_str() {
            "auto" | "otomatis" => Some(BlurPreference::Auto),
            "acrylic" | "akrilik" | "blur" | "glass" | "kaca" => Some(BlurPreference::Acrylic),
            "none" | "off" | "mati" | "tanpa" | "tidak" | "tanpablur" => Some(BlurPreference::None),
            _ => None,
        }
    }
}

/// Lowercase and drop separators so hand-edited aliases compare equal.
fn normalize(value: &str) -> String {
    // Length guard: aliases are short; unbounded input (env var,
    // hostile settings value) must not allocate unboundedly.
    if value.len() > 64 {
        return String::new();
    }
    value
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| !matches!(c, '-' | '_' | ' '))
        .collect()
}

/// The renderer that will actually run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActiveRenderer {
    Gpu,
    Cpu,
}

impl ActiveRenderer {
    pub fn as_str(self) -> &'static str {
        match self {
            ActiveRenderer::Gpu => "gpu",
            ActiveRenderer::Cpu => "cpu",
        }
    }

    pub fn is_gpu(self) -> bool {
        matches!(self, ActiveRenderer::Gpu)
    }
}

/// Why [`decide_renderer`] picked what it picked. Stable slugs via
/// [`RendererReason::as_str`] for logs/diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RendererReason {
    /// User forced GPU and the probe passed.
    UserForcedGpu,
    /// User forced CPU.
    UserForcedCpu,
    /// Auto: probe passed, no heuristic veto.
    AutoGpu,
    /// GPU wanted (auto or forced) but the probe failed.
    GpuProbeFailed,
    /// Auto fell back: remote session (RDP and friends).
    RemoteSession,
    /// Auto fell back: reduce-transparency makes surfaces opaque.
    ReduceTransparency,
}

impl RendererReason {
    pub fn as_str(self) -> &'static str {
        match self {
            RendererReason::UserForcedGpu => "user-forced-gpu",
            RendererReason::UserForcedCpu => "user-forced-cpu",
            RendererReason::AutoGpu => "auto-gpu",
            RendererReason::GpuProbeFailed => "gpu-probe-failed",
            RendererReason::RemoteSession => "remote-session",
            RendererReason::ReduceTransparency => "reduce-transparency",
        }
    }
}

/// Outcome of [`decide_renderer`]: what runs, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RendererDecision {
    pub active: ActiveRenderer,
    pub reason: RendererReason,
}

impl RendererDecision {
    pub fn is_gpu(self) -> bool {
        self.active.is_gpu()
    }
}

/// Decide the active renderer from the user preference and facts
/// the host probed. Pure: same inputs, same decision, so the host
/// can re-run it on session/display changes and compare.
///
/// Precedence: explicit CPU > failed probe (vetoes GPU) > explicit
/// GPU (overrides heuristics) > auto heuristics (remote session,
/// then reduce-transparency) > auto GPU.
pub fn decide_renderer(
    preference: RendererPreference,
    gpu_probe_ok: bool,
    reduce_transparency: bool,
    remote_session: bool,
) -> RendererDecision {
    let decision = |active, reason| RendererDecision { active, reason };
    match preference {
        RendererPreference::Cpu => decision(ActiveRenderer::Cpu, RendererReason::UserForcedCpu),
        RendererPreference::Gpu if gpu_probe_ok => {
            decision(ActiveRenderer::Gpu, RendererReason::UserForcedGpu)
        }
        RendererPreference::Gpu => decision(ActiveRenderer::Cpu, RendererReason::GpuProbeFailed),
        RendererPreference::Auto if !gpu_probe_ok => {
            decision(ActiveRenderer::Cpu, RendererReason::GpuProbeFailed)
        }
        RendererPreference::Auto if remote_session => {
            decision(ActiveRenderer::Cpu, RendererReason::RemoteSession)
        }
        RendererPreference::Auto if reduce_transparency => {
            decision(ActiveRenderer::Cpu, RendererReason::ReduceTransparency)
        }
        RendererPreference::Auto => decision(ActiveRenderer::Gpu, RendererReason::AutoGpu),
    }
}

/// A shell surface that might carry an acrylic backdrop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SurfaceKind {
    /// The top menu bar.
    Bar,
    /// Transient panels: menus, search, control center, notifications.
    Panel,
    /// The Dock. Never acrylic: it resizes while magnifying, and a
    /// live backdrop behind a resizing window is the classic
    /// acrylic jank source. It keeps its translucent tint instead.
    Dock,
}

impl SurfaceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            SurfaceKind::Bar => "bar",
            SurfaceKind::Panel => "panel",
            SurfaceKind::Dock => "dock",
        }
    }
}

/// Why [`decide_blur_detailed`] allowed or refused acrylic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlurReason {
    /// Auto preference, all gates passed.
    AutoAcrylic,
    /// Explicit acrylic preference, all gates passed.
    UserForcedAcrylic,
    /// User turned backdrop blur off.
    UserDisabled,
    /// The Dock never gets acrylic.
    DockExcluded,
    /// CPU renderer: no composition path for a live backdrop.
    CpuRenderer,
    /// Reduce-transparency (accessibility) vetoes blur.
    ReduceTransparency,
    /// Windows transparency effects are off; acrylic would not show.
    WindowsTransparencyOff,
}

impl BlurReason {
    pub fn as_str(self) -> &'static str {
        match self {
            BlurReason::AutoAcrylic => "auto-acrylic",
            BlurReason::UserForcedAcrylic => "user-forced-acrylic",
            BlurReason::UserDisabled => "user-disabled",
            BlurReason::DockExcluded => "dock-excluded",
            BlurReason::CpuRenderer => "cpu-renderer",
            BlurReason::ReduceTransparency => "reduce-transparency",
            BlurReason::WindowsTransparencyOff => "windows-transparency-off",
        }
    }
}

/// Outcome of [`decide_blur_detailed`]: acrylic or not, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlurDecision {
    pub acrylic: bool,
    pub reason: BlurReason,
}

/// Full blur decision with reason, for logging. Gate precedence:
/// Dock > user off > reduce-transparency > Windows transparency
/// off > CPU renderer > preference. The accessibility and OS gates
/// veto even an explicit `Acrylic` preference.
pub fn decide_blur_detailed(
    preference: BlurPreference,
    surface: SurfaceKind,
    gpu_active: bool,
    reduce_transparency: bool,
    windows_transparency_on: bool,
) -> BlurDecision {
    let decision = |acrylic, reason| BlurDecision { acrylic, reason };
    if surface == SurfaceKind::Dock {
        return decision(false, BlurReason::DockExcluded);
    }
    if preference == BlurPreference::None {
        return decision(false, BlurReason::UserDisabled);
    }
    if reduce_transparency {
        return decision(false, BlurReason::ReduceTransparency);
    }
    if !windows_transparency_on {
        return decision(false, BlurReason::WindowsTransparencyOff);
    }
    if !gpu_active {
        return decision(false, BlurReason::CpuRenderer);
    }
    match preference {
        BlurPreference::Auto => decision(true, BlurReason::AutoAcrylic),
        BlurPreference::Acrylic => decision(true, BlurReason::UserForcedAcrylic),
        // Handled above; kept exhaustive without unreachable!().
        BlurPreference::None => decision(false, BlurReason::UserDisabled),
    }
}

/// Should `surface` get an acrylic backdrop? See
/// [`decide_blur_detailed`] for the gate rules and reasons.
pub fn decide_blur(
    preference: BlurPreference,
    surface: SurfaceKind,
    gpu_active: bool,
    reduce_transparency: bool,
    windows_transparency_on: bool,
) -> bool {
    decide_blur_detailed(
        preference,
        surface,
        gpu_active,
        reduce_transparency,
        windows_transparency_on,
    )
    .acrylic
}

/// How the host should pace frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacingMode {
    /// Present in step with the compositor (vsync / DWM clock).
    /// Only meaningful on the GPU path.
    CompositorClock,
    /// A plain timer at the target interval; the CPU renderer's
    /// cadence, and the GPU fallback when no clock is available.
    Timer,
}

impl PacingMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PacingMode::CompositorClock => "compositor-clock",
            PacingMode::Timer => "timer",
        }
    }
}

/// Pick a pacing mode: compositor clock only for GPU rendering with
/// a clock the host could actually acquire.
pub fn decide_pacing(active: ActiveRenderer, compositor_clock_available: bool) -> PacingMode {
    if active.is_gpu() && compositor_clock_available {
        PacingMode::CompositorClock
    } else {
        PacingMode::Timer
    }
}

/// What to do with a request to draw a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameRequest {
    /// Nothing pending: schedule/present a frame.
    Schedule,
    /// A frame is already pending: fold this change into it
    /// instead of queueing another (input bursts, spring ticks).
    Coalesce,
    /// Nothing changed: do not draw at all (idle CPU stays ~0).
    Skip,
}

impl FrameRequest {
    pub fn as_str(self) -> &'static str {
        match self {
            FrameRequest::Schedule => "schedule",
            FrameRequest::Coalesce => "coalesce",
            FrameRequest::Skip => "skip",
        }
    }
}

/// Coalescing decision for one invalidation: dirty + already
/// pending coalesces, dirty + idle schedules, clean always skips.
pub fn decide_frame_request(dirty: bool, frame_pending: bool) -> FrameRequest {
    match (dirty, frame_pending) {
        (false, _) => FrameRequest::Skip,
        (true, true) => FrameRequest::Coalesce,
        (true, false) => FrameRequest::Schedule,
    }
}

/// Refresh rate assumed when the host cannot report one.
pub const DEFAULT_REFRESH_HZ: u32 = 60;
/// Sane refresh-rate band; reports outside it are clamped, and a
/// reported 0 means "unknown" (see [`DEFAULT_REFRESH_HZ`]).
pub const MIN_REFRESH_HZ: u32 = 30;
pub const MAX_REFRESH_HZ: u32 = 240;

/// Normalize a reported refresh rate into the supported band.
pub fn clamp_refresh_hz(refresh_hz: u32) -> u32 {
    if refresh_hz == 0 {
        DEFAULT_REFRESH_HZ
    } else {
        refresh_hz.clamp(MIN_REFRESH_HZ, MAX_REFRESH_HZ)
    }
}

/// Target milliseconds between frames at `refresh_hz`.
pub fn target_frame_interval_ms(refresh_hz: u32) -> f32 {
    1000.0 / clamp_refresh_hz(refresh_hz) as f32
}

/// True when at least one target interval elapsed since the last
/// frame. Non-finite/negative elapsed is never due (clock hiccup),
/// so the caller waits for the next tick instead of bursting.
pub fn is_frame_due(elapsed_ms: f32, refresh_hz: u32) -> bool {
    elapsed_ms.is_finite()
        && elapsed_ms >= 0.0
        && elapsed_ms >= target_frame_interval_ms(refresh_hz)
}

/// Largest animation step one frame may take, in seconds (50 ms).
/// Longer gaps (hitch, sleep, debugger) are spread over the next
/// frames instead of teleporting springs to their targets.
pub const MAX_FRAME_DT_SECONDS: f32 = 0.05;

/// Clamp a raw frame delta for animation stepping: NaN, infinite,
/// and negative deltas become 0 (no movement), huge deltas cap at
/// [`MAX_FRAME_DT_SECONDS`]. Ordinary 60/120 Hz deltas pass through.
pub fn clamp_dt(dt_seconds: f32) -> f32 {
    if !dt_seconds.is_finite() || dt_seconds <= 0.0 {
        0.0
    } else {
        dt_seconds.min(MAX_FRAME_DT_SECONDS)
    }
}

/// Classification of a GPU present/device failure, reported by the
/// render crate so the host can decide whether recreation could
/// possibly help (audit C1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PresentErrorKind {
    /// DXGI/D2D device removed/reset/hung: one recreation may help.
    DeviceLost,
    /// Unknown/transient failure: one recreation may help.
    Transient,
    /// Programming/argument error: recreation can never fix it.
    Invalid,
}

impl PresentErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            PresentErrorKind::DeviceLost => "device-lost",
            PresentErrorKind::Transient => "transient",
            PresentErrorKind::Invalid => "invalid",
        }
    }
    pub fn recreation_may_help(self) -> bool {
        !matches!(self, PresentErrorKind::Invalid)
    }
}

/// What the host should do about a GPU failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FallbackAction {
    /// A fallback is already in flight; fold this error into it.
    Coalesce,
    /// Spend the single recreation attempt.
    Recreate,
    /// Permanent CPU fallback for the rest of the session.
    PermanentCpu,
}

/// GPU fallback latch (audit C1): at most ONE device recreation per
/// session, duplicate failure reports coalesce while a fallback is
/// in flight, and after the budget is spent (or on an error
/// recreation cannot fix) the CPU path is permanent. Recovery only
/// counts when a present succeeds after recreation, which the host
/// reports via [`GpuFallbackGate::on_recovery_present`]; the
/// attempt is spent either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GpuFallbackGate {
    recreate_attempts: u32,
    in_flight: bool,
    permanent_cpu: bool,
    generation: u64,
    pending_failure: bool,
}

pub const MAX_GPU_RECREATE_ATTEMPTS: u32 = 1;

impl GpuFallbackGate {
    pub const fn new() -> Self {
        Self {
            recreate_attempts: 0,
            in_flight: false,
            permanent_cpu: false,
            generation: 0,
            pending_failure: false,
        }
    }

    /// A present/device failure was observed. The first report of
    /// a burst starts a fallback (generation bumps so stale queued
    /// host messages can be dropped); reports while in flight
    /// coalesce and are remembered as `pending_failure` so a
    /// recovery redraw that itself fails is not mistaken for
    /// success.
    pub fn on_failure(&mut self) -> Option<u64> {
        if self.permanent_cpu {
            return None;
        }
        if self.in_flight {
            self.pending_failure = true;
            return None;
        }
        self.in_flight = true;
        self.pending_failure = false;
        self.generation += 1;
        Some(self.generation)
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn is_in_flight(&self) -> bool {
        self.in_flight
    }

    pub fn is_permanent_cpu(&self) -> bool {
        self.permanent_cpu
    }

    pub fn recreate_attempts(&self) -> u32 {
        self.recreate_attempts
    }

    /// Decide the action for the in-flight fallback of generation
    /// `generation`. Stale generations coalesce (drop the message).
    pub fn decide(&mut self, generation: u64, kind: PresentErrorKind) -> FallbackAction {
        if generation != self.generation || !self.in_flight {
            return FallbackAction::Coalesce;
        }
        if self.permanent_cpu
            || !kind.recreation_may_help()
            || self.recreate_attempts >= MAX_GPU_RECREATE_ATTEMPTS
        {
            self.permanent_cpu = true;
            self.in_flight = false;
            return FallbackAction::PermanentCpu;
        }
        self.recreate_attempts += 1;
        FallbackAction::Recreate
    }

    /// After a recreation attempt the host redraws; report whether
    /// that present succeeded. Success clears the in-flight flag
    /// (GPU continues, budget spent). Failure latches permanent
    /// CPU. Returns true when GPU may continue.
    pub fn on_recovery_present(&mut self, present_ok: bool) -> bool {
        let ok = present_ok && !self.pending_failure;
        self.in_flight = false;
        self.pending_failure = false;
        if !ok {
            self.permanent_cpu = true;
        }
        ok
    }

    /// Recreation itself failed to construct a device.
    pub fn on_recreate_failed(&mut self) {
        self.in_flight = false;
        self.pending_failure = false;
        self.permanent_cpu = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::{smooth_toward, Spring};

    #[test]
    fn renderer_preference_parse_aliases_and_round_trip() {
        for pref in [
            RendererPreference::Auto,
            RendererPreference::Gpu,
            RendererPreference::Cpu,
        ] {
            assert_eq!(RendererPreference::parse(pref.as_str()), Some(pref));
        }
        assert_eq!(RendererPreference::default(), RendererPreference::Auto);
        for (text, want) in [
            ("otomatis", RendererPreference::Auto),
            ("AUTO", RendererPreference::Auto),
            (" GPU ", RendererPreference::Gpu),
            ("hardware", RendererPreference::Gpu),
            ("perangkat keras", RendererPreference::Gpu),
            ("perangkat-keras", RendererPreference::Gpu),
            ("direct2d", RendererPreference::Gpu),
            ("cpu", RendererPreference::Cpu),
            ("software", RendererPreference::Cpu),
            ("perangkat_lunak", RendererPreference::Cpu),
        ] {
            assert_eq!(RendererPreference::parse(text), Some(want), "{text}");
        }
        for bad in ["", "vulkan", "metal", "auto-gpu"] {
            assert_eq!(RendererPreference::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn blur_preference_parse_aliases_and_round_trip() {
        for pref in [
            BlurPreference::Auto,
            BlurPreference::Acrylic,
            BlurPreference::None,
        ] {
            assert_eq!(BlurPreference::parse(pref.as_str()), Some(pref));
        }
        assert_eq!(BlurPreference::default(), BlurPreference::Auto);
        for (text, want) in [
            ("otomatis", BlurPreference::Auto),
            ("akrilik", BlurPreference::Acrylic),
            ("ACRYLIC", BlurPreference::Acrylic),
            ("kaca", BlurPreference::Acrylic),
            ("blur", BlurPreference::Acrylic),
            ("none", BlurPreference::None),
            ("off", BlurPreference::None),
            ("mati", BlurPreference::None),
            ("tanpa blur", BlurPreference::None),
            ("tidak", BlurPreference::None),
        ] {
            assert_eq!(BlurPreference::parse(text), Some(want), "{text}");
        }
        for bad in ["", "mica", "tabbed", "semua"] {
            assert_eq!(BlurPreference::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn decide_renderer_full_policy_table() {
        use ActiveRenderer::{Cpu, Gpu};
        use RendererPreference as Pref;
        use RendererReason as Reason;
        // (pref, probe_ok, reduce_transparency, remote) -> (active, reason)
        let cases = [
            // Forced CPU wins over everything.
            (Pref::Cpu, true, false, false, Cpu, Reason::UserForcedCpu),
            (Pref::Cpu, false, true, true, Cpu, Reason::UserForcedCpu),
            // Forced GPU: probe is the only veto; heuristics are not.
            (Pref::Gpu, true, false, false, Gpu, Reason::UserForcedGpu),
            (Pref::Gpu, true, true, true, Gpu, Reason::UserForcedGpu),
            (Pref::Gpu, false, false, false, Cpu, Reason::GpuProbeFailed),
            (Pref::Gpu, false, true, true, Cpu, Reason::GpuProbeFailed),
            // Auto: GPU when clean, else the first matching fallback.
            (Pref::Auto, true, false, false, Gpu, Reason::AutoGpu),
            (Pref::Auto, false, false, false, Cpu, Reason::GpuProbeFailed),
            (Pref::Auto, true, false, true, Cpu, Reason::RemoteSession),
            (
                Pref::Auto,
                true,
                true,
                false,
                Cpu,
                Reason::ReduceTransparency,
            ),
            // Probe failure outranks the heuristics as the reason.
            (Pref::Auto, false, true, true, Cpu, Reason::GpuProbeFailed),
            // Remote outranks reduce-transparency as the reason.
            (Pref::Auto, true, true, true, Cpu, Reason::RemoteSession),
        ];
        for (pref, probe, reduce, remote, active, reason) in cases {
            let decision = decide_renderer(pref, probe, reduce, remote);
            assert_eq!(
                decision,
                RendererDecision { active, reason },
                "{pref:?} probe={probe} reduce={reduce} remote={remote}"
            );
            assert_eq!(decision.is_gpu(), active == Gpu);
            assert!(!reason.as_str().is_empty());
        }
    }

    #[test]
    fn decide_blur_gates_and_dock_exclusion() {
        use BlurPreference as Blur;
        // Happy path: Bar and Panel, auto and explicit.
        for surface in [SurfaceKind::Bar, SurfaceKind::Panel] {
            assert!(decide_blur(Blur::Auto, surface, true, false, true));
            assert!(decide_blur(Blur::Acrylic, surface, true, false, true));
            // Each gate alone vetoes, even explicit acrylic.
            assert!(!decide_blur(Blur::None, surface, true, false, true));
            assert!(!decide_blur(Blur::Acrylic, surface, false, false, true));
            assert!(!decide_blur(Blur::Acrylic, surface, true, true, true));
            assert!(!decide_blur(Blur::Acrylic, surface, true, false, false));
        }
        // Dock: never acrylic, whatever the other inputs say.
        for pref in [Blur::Auto, Blur::Acrylic, Blur::None] {
            for gpu in [true, false] {
                assert!(!decide_blur(pref, SurfaceKind::Dock, gpu, false, true));
            }
        }
    }

    #[test]
    fn decide_blur_detailed_reasons() {
        use BlurPreference as Blur;
        let cases = [
            (
                Blur::Auto,
                SurfaceKind::Bar,
                true,
                false,
                true,
                BlurReason::AutoAcrylic,
            ),
            (
                Blur::Acrylic,
                SurfaceKind::Panel,
                true,
                false,
                true,
                BlurReason::UserForcedAcrylic,
            ),
            (
                Blur::None,
                SurfaceKind::Bar,
                true,
                false,
                true,
                BlurReason::UserDisabled,
            ),
            (
                Blur::Acrylic,
                SurfaceKind::Dock,
                true,
                false,
                true,
                BlurReason::DockExcluded,
            ),
            (
                Blur::Auto,
                SurfaceKind::Panel,
                false,
                false,
                true,
                BlurReason::CpuRenderer,
            ),
            (
                Blur::Acrylic,
                SurfaceKind::Bar,
                true,
                true,
                true,
                BlurReason::ReduceTransparency,
            ),
            (
                Blur::Acrylic,
                SurfaceKind::Bar,
                true,
                false,
                false,
                BlurReason::WindowsTransparencyOff,
            ),
        ];
        for (pref, surface, gpu, reduce, win, reason) in cases {
            let detailed = decide_blur_detailed(pref, surface, gpu, reduce, win);
            assert_eq!(detailed.reason, reason, "{pref:?} {surface:?}");
            assert_eq!(
                detailed.acrylic,
                decide_blur(pref, surface, gpu, reduce, win)
            );
            assert!(!reason.as_str().is_empty());
        }
    }

    #[test]
    fn pacing_mode_needs_gpu_and_a_clock() {
        assert_eq!(
            decide_pacing(ActiveRenderer::Gpu, true),
            PacingMode::CompositorClock
        );
        assert_eq!(decide_pacing(ActiveRenderer::Gpu, false), PacingMode::Timer);
        assert_eq!(decide_pacing(ActiveRenderer::Cpu, true), PacingMode::Timer);
        assert_eq!(decide_pacing(ActiveRenderer::Cpu, false), PacingMode::Timer);
    }

    #[test]
    fn frame_requests_coalesce_and_skip() {
        assert_eq!(decide_frame_request(true, false), FrameRequest::Schedule);
        assert_eq!(decide_frame_request(true, true), FrameRequest::Coalesce);
        assert_eq!(decide_frame_request(false, false), FrameRequest::Skip);
        assert_eq!(decide_frame_request(false, true), FrameRequest::Skip);
    }

    #[test]
    fn refresh_rate_and_frame_due() {
        assert_eq!(clamp_refresh_hz(0), DEFAULT_REFRESH_HZ);
        assert_eq!(clamp_refresh_hz(10), MIN_REFRESH_HZ);
        assert_eq!(clamp_refresh_hz(999), MAX_REFRESH_HZ);
        assert_eq!(clamp_refresh_hz(120), 120);
        assert!((target_frame_interval_ms(60) - 16.667).abs() < 0.01);
        assert!((target_frame_interval_ms(120) - 8.333).abs() < 0.01);
        assert!(is_frame_due(16.7, 60));
        assert!(!is_frame_due(8.0, 60));
        assert!(is_frame_due(8.4, 120));
        assert!(!is_frame_due(-1.0, 60));
        assert!(!is_frame_due(f32::NAN, 60));
        assert!(!is_frame_due(f32::INFINITY, 60));
    }

    #[test]
    fn clamp_dt_bounds_and_repairs() {
        assert_eq!(clamp_dt(1.0 / 60.0), 1.0 / 60.0);
        assert_eq!(clamp_dt(1.0 / 120.0), 1.0 / 120.0);
        assert_eq!(clamp_dt(0.0), 0.0);
        assert_eq!(clamp_dt(-0.016), 0.0);
        assert_eq!(clamp_dt(f32::NAN), 0.0);
        assert_eq!(clamp_dt(f32::INFINITY), 0.0);
        assert_eq!(clamp_dt(5.0), MAX_FRAME_DT_SECONDS);
    }

    /// Run a spring toward `target` for `seconds` at `hz`, returning
    /// (value, velocity) sampled every 1/60 s so 60 Hz and 120 Hz
    /// runs can be compared at common instants.
    fn spring_samples(hz: u32, seconds: f32, smooth_time: f32) -> Vec<(f32, f32)> {
        let dt = clamp_dt(1.0 / hz as f32);
        let steps_per_sample = (hz / 60).max(1);
        let total_steps = (seconds * hz as f32).round() as u32;
        let mut spring = Spring::new(0.0, smooth_time);
        let mut samples = Vec::new();
        for step in 1..=total_steps {
            spring.step(100.0, dt);
            if step % steps_per_sample == 0 {
                samples.push((spring.value, spring.velocity));
            }
        }
        samples
    }

    #[test]
    fn spring_60hz_and_120hz_agree_at_common_instants() {
        // The Phase 9 compositor clock may tick at 120 Hz where the
        // old timer ticked at 60: motion must look the same, just
        // sampled finer. Analytic spring step => near-exact match.
        for smooth_time in [0.08, 0.12, 0.2] {
            let at_60 = spring_samples(60, 1.0, smooth_time);
            let at_120 = spring_samples(120, 1.0, smooth_time);
            assert_eq!(at_60.len(), at_120.len());
            for (i, ((v60, vel60), (v120, vel120))) in at_60.iter().zip(at_120.iter()).enumerate() {
                assert!(
                    (v60 - v120).abs() < 0.05,
                    "smooth_time={smooth_time} sample {i}: {v60} vs {v120}"
                );
                assert!(
                    (vel60 - vel120).abs() < 1.0,
                    "smooth_time={smooth_time} sample {i}: vel {vel60} vs {vel120}"
                );
            }
            // Both (practically) settle on the target within the
            // second; the slowest spring may not have snapped yet.
            assert!((at_60.last().unwrap().0 - 100.0).abs() < 0.1);
            assert!((at_120.last().unwrap().0 - 100.0).abs() < 0.1);
        }
    }

    #[test]
    fn spring_retargeting_agrees_60hz_vs_120hz() {
        // Pointer sweeps across the Dock: target flips mid-flight.
        // Retarget at the same wall-clock instant on both cadences.
        let run = |hz: u32| {
            let dt = clamp_dt(1.0 / hz as f32);
            let mut spring = Spring::new(0.0, 0.1);
            for step in 0..hz {
                let target = if step < hz / 4 { 200.0 } else { 40.0 };
                spring.step(target, dt);
            }
            spring.value
        };
        let (at_60, at_120) = (run(60), run(120));
        assert!((at_60 - at_120).abs() < 0.1, "{at_60} vs {at_120}");
        assert!((at_60 - 40.0).abs() < 0.1, "settled near 40: {at_60}");
    }

    #[test]
    fn smoothing_60hz_and_120hz_agree() {
        let run = |hz: u32| {
            let dt = clamp_dt(1.0 / hz as f32);
            let mut value = 0.0;
            for _ in 0..hz / 2 {
                value = smooth_toward(value, 100.0, dt, 0.08);
            }
            value
        };
        assert!((run(60) - run(120)).abs() < 0.01);
    }

    #[test]
    fn clamped_dt_keeps_hitch_from_teleporting_spring() {
        // A 5 s hitch through clamp_dt moves the spring like one
        // 50 ms frame, not all the way to the target.
        let mut spring = Spring::new(0.0, 0.12);
        let value = spring.step(100.0, clamp_dt(5.0));
        assert!(value > 0.0 && value < 60.0, "{value}");
        assert!(!spring.is_settled(100.0));
    }

    #[test]
    fn fallback_gate_one_recreate_then_permanent() {
        let mut gate = GpuFallbackGate::new();
        let gen = gate.on_failure().expect("first failure starts fallback");
        // Duplicate reports coalesce.
        assert_eq!(gate.on_failure(), None);
        assert_eq!(
            gate.decide(gen + 99, PresentErrorKind::DeviceLost),
            FallbackAction::Coalesce
        );
        assert_eq!(
            gate.decide(gen, PresentErrorKind::DeviceLost),
            FallbackAction::Recreate
        );
        // Recovery redraw itself failed (pending_failure was set by
        // the coalesced report above only if it arrived during
        // redraw; here simulate a clean success first).
        let mut gate = GpuFallbackGate::new();
        let gen = gate.on_failure().unwrap();
        assert_eq!(
            gate.decide(gen, PresentErrorKind::Transient),
            FallbackAction::Recreate
        );
        assert!(gate.on_recovery_present(true));
        assert!(!gate.is_permanent_cpu());
        // Second failure later: budget spent -> permanent CPU.
        let gen2 = gate.on_failure().unwrap();
        assert_ne!(gen, gen2);
        assert_eq!(
            gate.decide(gen2, PresentErrorKind::DeviceLost),
            FallbackAction::PermanentCpu
        );
        assert!(gate.is_permanent_cpu());
        assert_eq!(gate.on_failure(), None);
    }

    #[test]
    fn fallback_gate_invalid_and_failed_recovery_latch() {
        let mut gate = GpuFallbackGate::new();
        let gen = gate.on_failure().unwrap();
        assert_eq!(
            gate.decide(gen, PresentErrorKind::Invalid),
            FallbackAction::PermanentCpu
        );
        // Recovery present failure latches even if construction ok.
        let mut gate = GpuFallbackGate::new();
        let gen = gate.on_failure().unwrap();
        assert_eq!(
            gate.decide(gen, PresentErrorKind::DeviceLost),
            FallbackAction::Recreate
        );
        assert_eq!(gate.on_failure(), None); // redraw present failed
        assert!(!gate.on_recovery_present(true));
        assert!(gate.is_permanent_cpu());
        // Construction failure latches.
        let mut gate = GpuFallbackGate::new();
        let gen = gate.on_failure().unwrap();
        assert_eq!(
            gate.decide(gen, PresentErrorKind::DeviceLost),
            FallbackAction::Recreate
        );
        gate.on_recreate_failed();
        assert!(gate.is_permanent_cpu());
    }

    #[test]
    fn parse_rejects_overlong_values() {
        assert_eq!(RendererPreference::parse(&"gpu".repeat(40)), None);
        assert_eq!(BlurPreference::parse(&"x".repeat(100)), None);
    }
}
