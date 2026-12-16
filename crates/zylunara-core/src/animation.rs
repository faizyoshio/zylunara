//! Animation primitives: easing curves and frame-rate-independent
//! smoothing/spring steps.
//!
//! The goal is macOS-feeling motion — values glide toward their
//! target and settle without overshoot or popping — on top of a
//! timer-driven layered-window renderer. Everything here is a pure
//! function of (current, target, delta-time), so the platform layer
//! can drive it from any frame cadence and the math is unit-testable
//! without a display. Delta-time is in seconds; steps are stable for
//! any `dt` (a hitched 200 ms frame lands on the same trajectory as
//! twelve 16 ms frames, just sampled coarser).

/// Clamp an animation progress value to `0.0..=1.0`, repairing NaN.
fn clamp01(t: f32) -> f32 {
    if t.is_nan() {
        0.0
    } else {
        t.clamp(0.0, 1.0)
    }
}

/// Fast start, gentle landing. The default for panels appearing.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    1.0 - (1.0 - t).powi(3)
}

/// Gentle at both ends; for values that move between two rests.
pub fn ease_in_out_cubic(t: f32) -> f32 {
    let t = clamp01(t);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
    }
}

/// Exponential smoothing step: move `current` toward `target` with
/// time constant `tau` seconds (roughly: 63% of the gap closes every
/// `tau`). Frame-rate independent by construction — the fraction
/// closed depends only on total elapsed time, not on how many frames
/// it was split into. Never overshoots.
pub fn smooth_toward(current: f32, target: f32, dt: f32, tau: f32) -> f32 {
    if dt <= 0.0 || tau <= 0.0 || !current.is_finite() || !target.is_finite() {
        return current;
    }
    let fraction = 1.0 - (-dt / tau).exp();
    current + (target - current) * fraction
}

/// A critically-damped spring: the fastest approach to the target
/// that does not overshoot (for a spring starting at rest). Carries
/// velocity, so retargeting mid-flight (pointer sweeping across the
/// Dock) stays smooth instead of restarting the curve.
///
/// This is the standard analytic critically-damped step (the same
/// math as Unity's SmoothDamp without the max-speed clamp).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    /// Smoothing time in seconds; smaller = snappier. ~0.08–0.15
    /// feels like macOS Dock magnification.
    pub smooth_time: f32,
}

impl Spring {
    pub fn new(value: f32, smooth_time: f32) -> Spring {
        Spring {
            value,
            velocity: 0.0,
            smooth_time: smooth_time.max(0.001),
        }
    }

    /// Advance toward `target` by `dt` seconds. Returns the new value.
    pub fn step(&mut self, target: f32, dt: f32) -> f32 {
        if dt <= 0.0 || !target.is_finite() {
            return self.value;
        }
        let omega = 2.0 / self.smooth_time;
        let x = omega * dt;
        // Exact exp(-x): stable for any dt, including multi-second
        // hitches where polynomial approximations drift.
        let exp = (-x).exp();
        let change = self.value - target;
        let temp = (self.velocity + omega * change) * dt;
        self.velocity = (self.velocity - omega * temp) * exp;
        self.value = target + (change + temp) * exp;
        // Snap the last hair so "settled" is reachable and the
        // animation timer can stop (idle CPU ~0).
        if (self.value - target).abs() < 0.0001 && self.velocity.abs() < 0.001 {
            self.value = target;
            self.velocity = 0.0;
        }
        self.value
    }

    /// True when the spring has (practically) arrived and stopped.
    pub fn is_settled(&self, target: f32) -> bool {
        (self.value - target).abs() < 0.001 && self.velocity.abs() < 0.01
    }

    pub fn snap_to(&mut self, value: f32) {
        self.value = value;
        self.velocity = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_endpoints_and_midpoints() {
        for ease in [ease_out_cubic, ease_in_out_cubic] {
            assert_eq!(ease(0.0), 0.0);
            assert_eq!(ease(1.0), 1.0);
            assert_eq!(ease(-1.0), 0.0);
            assert_eq!(ease(2.0), 1.0);
            assert_eq!(ease(f32::NAN), 0.0);
        }
        assert!(ease_out_cubic(0.5) > 0.8, "ease-out starts fast");
        assert!((ease_in_out_cubic(0.5) - 0.5).abs() < 0.001);
    }

    #[test]
    fn easing_is_monotonic() {
        for ease in [ease_out_cubic, ease_in_out_cubic] {
            let mut previous = 0.0;
            for i in 1..=100 {
                let value = ease(i as f32 / 100.0);
                assert!(value >= previous, "not monotonic at {i}");
                previous = value;
            }
        }
    }

    #[test]
    fn smoothing_is_frame_rate_independent() {
        // Same total time, different frame splits -> same result.
        let run = |frames: u32, dt: f32| {
            let mut value = 0.0;
            for _ in 0..frames {
                value = smooth_toward(value, 100.0, dt, 0.08);
            }
            value
        };
        let at_60fps = run(30, 1.0 / 60.0); // 0.5 s
        let at_30fps = run(15, 1.0 / 30.0);
        let one_frame = run(1, 0.5);
        assert!((at_60fps - at_30fps).abs() < 0.01);
        assert!((at_60fps - one_frame).abs() < 0.01);
        assert!(at_60fps > 99.0, "0.5s at tau=0.08 should nearly arrive");
    }

    #[test]
    fn smoothing_never_overshoots_and_handles_bad_dt() {
        let mut value = 0.0;
        for _ in 0..1000 {
            value = smooth_toward(value, 50.0, 1.0 / 60.0, 0.05);
            assert!(value <= 50.0);
        }
        assert_eq!(smooth_toward(10.0, 50.0, 0.0, 0.05), 10.0);
        assert_eq!(smooth_toward(10.0, 50.0, -1.0, 0.05), 10.0);
        assert_eq!(smooth_toward(10.0, 50.0, 0.1, 0.0), 10.0);
    }

    #[test]
    fn spring_settles_without_overshoot() {
        let mut spring = Spring::new(0.0, 0.12);
        let dt = 1.0 / 60.0;
        let mut previous = 0.0;
        for _ in 0..240 {
            let value = spring.step(100.0, dt);
            assert!(value <= 100.0, "overshoot: {value}");
            assert!(value >= previous - 0.001, "went backwards: {value}");
            previous = value;
        }
        assert!(spring.is_settled(100.0));
        assert_eq!(spring.value, 100.0);
    }

    #[test]
    fn spring_is_frame_rate_independent_enough() {
        let run = |frames: u32, dt: f32| {
            let mut spring = Spring::new(0.0, 0.12);
            for _ in 0..frames {
                spring.step(100.0, dt);
            }
            spring.value
        };
        let at_120 = run(60, 1.0 / 120.0); // 0.5 s
        let at_60 = run(30, 1.0 / 60.0);
        let at_30 = run(15, 1.0 / 30.0);
        assert!((at_120 - at_60).abs() < 0.5, "{at_120} vs {at_60}");
        assert!((at_60 - at_30).abs() < 0.5, "{at_60} vs {at_30}");
    }

    #[test]
    fn spring_survives_huge_dt_and_retargeting() {
        let mut spring = Spring::new(0.0, 0.1);
        // A 5-second hitch lands on the target, not in orbit.
        let value = spring.step(100.0, 5.0);
        assert!((value - 100.0).abs() < 0.01);
        // Retarget mid-flight: sweep right, then back left.
        let mut spring = Spring::new(0.0, 0.1);
        for _ in 0..10 {
            spring.step(200.0, 1.0 / 60.0);
        }
        let mid = spring.value;
        assert!(mid > 0.0 && mid < 200.0);
        for _ in 0..240 {
            spring.step(0.0, 1.0 / 60.0);
        }
        assert!(spring.is_settled(0.0));
        assert_eq!(spring.step(f32::NAN, 0.016), spring.value);
    }
}
