//! Small shared geometry types in logical pixels.
//!
//! Core layout code speaks logical pixels only; the Windows layer scales
//! by the monitor DPI when it creates real windows.

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn center_x(&self) -> f32 {
        self.x + self.width / 2.0
    }

    /// Inclusive on the top/left edge, exclusive on bottom/right, matching
    /// how Win32 hit-testing treats rectangles.
    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
    }

    /// Point-in-rounded-rect test for GPU surfaces, which have no
    /// per-pixel alpha hit shape: transparent corners must fall
    /// through to the window beneath (audit M5). Radius is clamped
    /// to half the smaller side; non-finite input never hits.
    pub fn contains_rounded(&self, radius: f32, px: f32, py: f32) -> bool {
        if !px.is_finite() || !py.is_finite() || !self.contains(px, py) {
            return false;
        }
        let r = if radius.is_finite() {
            radius.clamp(0.0, (self.width.min(self.height) / 2.0).max(0.0))
        } else {
            0.0
        };
        if r <= 0.0 {
            return true;
        }
        let cx = px.clamp(self.x + r, self.right() - r);
        let cy = py.clamp(self.y + r, self.bottom() - r);
        (px - cx) * (px - cx) + (py - cy) * (py - cy) <= r * r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contains_edges() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(109.9, 69.9));
        assert!(!r.contains(110.0, 20.0));
        assert!(!r.contains(10.0, 70.0));
        assert!(!r.contains(9.9, 20.0));
        assert!(r.contains_rounded(10.0, 60.0, 45.0));
        assert!(!r.contains_rounded(10.0, 10.5, 20.5));
        assert!(r.contains_rounded(10.0, 19.0, 29.0));
        assert!(r.contains_rounded(0.0, 10.5, 20.5));
        assert!(r.contains_rounded(f32::NAN, 10.5, 20.5)); // NaN radius = square
        assert!(!r.contains_rounded(10.0, f32::NAN, 45.0));
        assert_eq!(r.center_x(), 60.0);
        assert_eq!(r.bottom(), 70.0);
    }
}
