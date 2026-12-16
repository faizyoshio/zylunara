//! Traffic-light overlay geometry + visibility state machine.
//!
//! The overlay is Zylunara's own layered window parked over the
//! left end of the foreground window's caption. This module decides
//! *where* the three buttons are (physical pixels, scaled by the
//! target window's DPI) and *whether* the overlay may be visible
//! at all. The Windows layer only draws circles and posts messages.
//!
//! Honest limits (see docs/ROADMAP.md Fase 6): native Windows
//! buttons remain on the right, the overlay follows only the
//! foreground window, and it hides during drags instead of trailing
//! behind the window.

use crate::geometry::Rect;

/// Button diameter at 96 DPI (logical px). Matches the visual
/// weight of the shell's other chrome without copying any asset.
pub const BUTTON_DIAMETER: f32 = 12.0;
/// Gap between buttons at 96 DPI.
pub const BUTTON_GAP: f32 = 8.0;
/// Inset from the frame's left edge at 96 DPI.
pub const LEFT_INSET: f32 = 12.0;
/// Extra hit slop around each circle (physical px at 96 DPI) so
/// the buttons are easy to click; outside every slop circle the
/// overlay is click-through.
pub const HIT_SLOP: f32 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrafficButton {
    Close,
    Minimize,
    Maximize,
}

pub const TRAFFIC_BUTTONS: [TrafficButton; 3] = [
    TrafficButton::Close,
    TrafficButton::Minimize,
    TrafficButton::Maximize,
];

/// What a button press asks the target window to do. The platform
/// layer translates these to posted messages only (`WM_CLOSE`,
/// `WM_SYSCOMMAND` with `SC_MINIMIZE`/`SC_MAXIMIZE`/`SC_RESTORE`) —
/// never `SendMessage`, never terminate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitlebarAction {
    Close,
    Minimize,
    Maximize,
    Restore,
}

pub fn action_for(button: TrafficButton, is_zoomed: bool) -> TitlebarAction {
    match button {
        TrafficButton::Close => TitlebarAction::Close,
        TrafficButton::Minimize => TitlebarAction::Minimize,
        TrafficButton::Maximize if is_zoomed => TitlebarAction::Restore,
        TrafficButton::Maximize => TitlebarAction::Maximize,
    }
}

/// Overlay placement in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrafficLayout {
    /// Overlay window rectangle (physical screen px).
    pub rect: Rect,
    /// Button centres, physical screen px, close/minimize/maximize.
    pub centers: [(f32, f32); 3],
    /// Button radius, physical px.
    pub radius: f32,
    /// DPI scale the layout was computed for (1.0 = 96 DPI).
    pub scale: f32,
}

impl TrafficLayout {
    /// Lay out the overlay over the left caption of `frame`
    /// (extended frame bounds, physical px) whose caption is
    /// `caption_height` physical px tall, at DPI `scale`.
    ///
    /// Returns `None` when the window is too narrow to host the
    /// buttons without covering most of its caption, or inputs are
    /// degenerate — the overlay simply stays hidden then.
    pub fn layout(frame: Rect, caption_height: f32, scale: f32) -> Option<TrafficLayout> {
        if !frame.width.is_finite()
            || !frame.height.is_finite()
            || !caption_height.is_finite()
            || !scale.is_finite()
            || scale <= 0.0
        {
            return None;
        }
        let scale = scale.clamp(0.5, 4.0);
        let diameter = BUTTON_DIAMETER * scale;
        let gap = BUTTON_GAP * scale;
        let inset = LEFT_INSET * scale;
        let width = inset * 2.0 + diameter * 3.0 + gap * 2.0;
        // Caption must fit the buttons with breathing room, and the
        // window must be wide enough that we cover only its left
        // end (native buttons + title keep their space).
        if caption_height < diameter + 6.0 * scale || frame.width < width * 2.5 {
            return None;
        }
        let height = caption_height;
        let cy = frame.y + height / 2.0;
        let first_cx = frame.x + inset + diameter / 2.0;
        let step = diameter + gap;
        Some(TrafficLayout {
            rect: Rect::new(frame.x, frame.y, width, height),
            centers: [
                (first_cx, cy),
                (first_cx + step, cy),
                (first_cx + step * 2.0, cy),
            ],
            radius: diameter / 2.0,
            scale,
        })
    }

    /// Button under a physical screen point, if any. Points inside
    /// the overlay rect but outside every circle return `None` —
    /// the platform layer answers `HTTRANSPARENT` there so clicks
    /// fall through to the caption underneath.
    pub fn hit_test(&self, px: f32, py: f32) -> Option<TrafficButton> {
        let reach = self.radius + HIT_SLOP * self.scale;
        TRAFFIC_BUTTONS
            .iter()
            .zip(self.centers.iter())
            .find(|(_, (cx, cy))| {
                let (dx, dy) = (px - cx, py - cy);
                dx * dx + dy * dy <= reach * reach
            })
            .map(|(button, _)| *button)
    }

    /// Same hit-test in overlay-window-relative physical px (what
    /// mouse messages deliver).
    pub fn hit_test_local(&self, px: f32, py: f32) -> Option<TrafficButton> {
        self.hit_test(px + self.rect.x, py + self.rect.y)
    }
}

/// Inputs to the visibility decision, gathered by the platform
/// layer from WinEvents + window queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverlayInputs {
    /// Policy allows the overlay for this window (allowlist.rs).
    pub policy_allows: bool,
    /// The target is the foreground window.
    pub is_foreground: bool,
    pub is_minimized: bool,
    pub is_fullscreen: bool,
    /// A move/size drag is in progress (hide, don't trail).
    pub is_dragging: bool,
    pub is_cloaked: bool,
    /// Zylunara's own fullscreen hiding is active (game/video).
    pub shell_hidden_for_fullscreen: bool,
}

impl OverlayInputs {
    pub fn visible(&self) -> bool {
        self.policy_allows
            && self.is_foreground
            && !self.is_minimized
            && !self.is_fullscreen
            && !self.is_dragging
            && !self.is_cloaked
            && !self.shell_hidden_for_fullscreen
    }
}

/// Small state machine so transitions are explicit and testable:
/// the overlay has exactly one target (the foreground window) or
/// none, and every event re-derives visibility from inputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OverlayState {
    /// Opaque target identity (HWND as integer in the host).
    pub target: Option<i64>,
    pub inputs: OverlayInputs,
    pub hover: Option<TrafficButton>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverlayEvent {
    /// A new foreground window (identity + its policy verdict).
    Foreground {
        target: i64,
        policy_allows: bool,
    },
    /// Foreground left our target / no eligible window.
    ForegroundLost,
    DragStarted,
    DragEnded,
    Minimized,
    Restored,
    FullscreenStarted,
    FullscreenEnded,
    Cloaked,
    Uncloaked,
    ShellFullscreenHidden(bool),
    TargetDestroyed,
    Hover(Option<TrafficButton>),
}

impl OverlayState {
    pub fn apply(&mut self, event: OverlayEvent) {
        match event {
            OverlayEvent::Foreground {
                target,
                policy_allows,
            } => {
                self.target = Some(target);
                self.inputs = OverlayInputs {
                    policy_allows,
                    is_foreground: true,
                    shell_hidden_for_fullscreen: self.inputs.shell_hidden_for_fullscreen,
                    ..OverlayInputs::default()
                };
                self.hover = None;
            }
            OverlayEvent::ForegroundLost | OverlayEvent::TargetDestroyed => {
                self.target = None;
                self.inputs.policy_allows = false;
                self.inputs.is_foreground = false;
                self.hover = None;
            }
            OverlayEvent::DragStarted => self.inputs.is_dragging = true,
            OverlayEvent::DragEnded => self.inputs.is_dragging = false,
            OverlayEvent::Minimized => self.inputs.is_minimized = true,
            OverlayEvent::Restored => self.inputs.is_minimized = false,
            OverlayEvent::FullscreenStarted => self.inputs.is_fullscreen = true,
            OverlayEvent::FullscreenEnded => self.inputs.is_fullscreen = false,
            OverlayEvent::Cloaked => self.inputs.is_cloaked = true,
            OverlayEvent::Uncloaked => self.inputs.is_cloaked = false,
            OverlayEvent::ShellFullscreenHidden(hidden) => {
                self.inputs.shell_hidden_for_fullscreen = hidden;
            }
            OverlayEvent::Hover(button) => self.hover = button,
        }
        if !self.visible() {
            self.hover = None;
        }
    }

    pub fn visible(&self) -> bool {
        self.target.is_some() && self.inputs.visible()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Rect {
        Rect::new(100.0, 50.0, 1200.0, 800.0)
    }

    #[test]
    fn layout_at_100_percent() {
        let layout = TrafficLayout::layout(frame(), 32.0, 1.0).unwrap();
        assert_eq!(layout.radius, 6.0);
        assert_eq!(layout.centers[0], (100.0 + 12.0 + 6.0, 50.0 + 16.0));
        assert_eq!(layout.centers[1].0 - layout.centers[0].0, 20.0);
        assert_eq!(layout.rect.height, 32.0);
        assert!(layout.rect.width < 100.0);
    }

    #[test]
    fn layout_scales_with_dpi() {
        for (scale, caption) in [(1.25, 40.0), (1.5, 48.0), (2.0, 64.0)] {
            let layout = TrafficLayout::layout(frame(), caption, scale).unwrap();
            assert_eq!(layout.radius, 6.0 * scale);
            // Centres stay inside the caption band.
            for (_, cy) in layout.centers {
                assert_eq!(cy, 50.0 + caption / 2.0);
            }
            // Left inset scales too.
            assert_eq!(layout.centers[0].0, 100.0 + 18.0 * scale);
        }
    }

    #[test]
    fn layout_refuses_narrow_or_degenerate_windows() {
        assert!(TrafficLayout::layout(Rect::new(0.0, 0.0, 150.0, 400.0), 32.0, 1.0).is_none());
        assert!(TrafficLayout::layout(frame(), 10.0, 1.0).is_none());
        assert!(TrafficLayout::layout(frame(), 32.0, 0.0).is_none());
        assert!(TrafficLayout::layout(frame(), f32::NAN, 1.0).is_none());
        assert!(
            TrafficLayout::layout(Rect::new(0.0, 0.0, f32::INFINITY, 9.0), 32.0, 1.0).is_none()
        );
    }

    #[test]
    fn hit_test_circles_and_click_through_gaps() {
        let layout = TrafficLayout::layout(frame(), 32.0, 1.0).unwrap();
        for (button, (cx, cy)) in TRAFFIC_BUTTONS.iter().zip(layout.centers.iter()) {
            assert_eq!(layout.hit_test(*cx, *cy), Some(*button));
            // Local coordinates agree.
            assert_eq!(
                layout.hit_test_local(cx - layout.rect.x, cy - layout.rect.y),
                Some(*button)
            );
        }
        // Between buttons, inside the rect: click-through.
        let between = (layout.centers[0].0 + layout.centers[1].0) / 2.0;
        assert_eq!(layout.hit_test(between, layout.centers[0].1), None);
        // Far away: nothing.
        assert_eq!(layout.hit_test(900.0, 400.0), None);
    }

    #[test]
    fn maximize_button_restores_when_zoomed() {
        assert_eq!(
            action_for(TrafficButton::Maximize, false),
            TitlebarAction::Maximize
        );
        assert_eq!(
            action_for(TrafficButton::Maximize, true),
            TitlebarAction::Restore
        );
        assert_eq!(
            action_for(TrafficButton::Close, true),
            TitlebarAction::Close
        );
        assert_eq!(
            action_for(TrafficButton::Minimize, false),
            TitlebarAction::Minimize
        );
    }

    #[test]
    fn state_machine_visibility_transitions() {
        let mut state = OverlayState::default();
        assert!(!state.visible());
        state.apply(OverlayEvent::Foreground {
            target: 42,
            policy_allows: true,
        });
        assert!(state.visible());
        // Drag hides, end of drag shows again snapped.
        state.apply(OverlayEvent::DragStarted);
        assert!(!state.visible());
        state.apply(OverlayEvent::DragEnded);
        assert!(state.visible());
        // Minimize/fullscreen/cloak each hide independently.
        state.apply(OverlayEvent::Minimized);
        assert!(!state.visible());
        state.apply(OverlayEvent::Restored);
        state.apply(OverlayEvent::FullscreenStarted);
        assert!(!state.visible());
        state.apply(OverlayEvent::FullscreenEnded);
        state.apply(OverlayEvent::Cloaked);
        assert!(!state.visible());
        state.apply(OverlayEvent::Uncloaked);
        assert!(state.visible());
        // Shell fullscreen hiding wins even over an eligible target.
        state.apply(OverlayEvent::ShellFullscreenHidden(true));
        assert!(!state.visible());
        state.apply(OverlayEvent::ShellFullscreenHidden(false));
        assert!(state.visible());
        // Destroy clears the target entirely.
        state.apply(OverlayEvent::TargetDestroyed);
        assert!(!state.visible());
        assert_eq!(state.target, None);
    }

    #[test]
    fn non_allowlisted_foreground_never_shows() {
        let mut state = OverlayState::default();
        state.apply(OverlayEvent::Foreground {
            target: 7,
            policy_allows: false,
        });
        assert!(!state.visible());
        // Hover cannot stick while hidden.
        state.apply(OverlayEvent::Hover(Some(TrafficButton::Close)));
        assert_eq!(state.hover, None);
    }

    #[test]
    fn retargeting_resets_per_window_flags() {
        let mut state = OverlayState::default();
        state.apply(OverlayEvent::Foreground {
            target: 1,
            policy_allows: true,
        });
        state.apply(OverlayEvent::Minimized);
        assert!(!state.visible());
        // A different window comes forward: minimized flag from the
        // old target must not hide the new one.
        state.apply(OverlayEvent::Foreground {
            target: 2,
            policy_allows: true,
        });
        assert!(state.visible());
    }
}
