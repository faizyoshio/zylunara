//! Phase 9 GPU renderer: DirectComposition visual tree per surface,
//! content rasterized by Direct2D + DirectWrite (proper text alpha,
//! no GDI fixup), acrylic backdrop via DWM system backdrop where the
//! window shape allows, compositor-clock frame pacing for vsync.
//!
//! The host keeps its CPU DIB renderer forever as fallback; this
//! crate only ever *adds* a path. Any init/device-loss failure is a
//! typed [`RenderError`], never a panic, and the host swaps back to
//! DIB (one recreation attempt, then permanent CPU — see core
//! `GpuFallbackGate`). No COM types cross the boundary: HWNDs are
//! `isize`, scenes are plain data in logical pixels.
//!
//! Handle-taking functions are `unsafe`: the caller must guarantee
//! the HWND/HANDLE is live, owned by the calling process/thread as
//! documented per function, and not recycled for a foreign window.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

/// Decoded icon/image pixels: premultiplied BGRA, row-major,
/// `width * height * 4` bytes. Shared via Arc; identity (not
/// pixel comparison) drives dirty checks.
#[derive(Debug)]
pub struct ImageData {
    pub width: u32,
    pub height: u32,
    pub bgra_premultiplied: Vec<u8>,
}

impl ImageData {
    pub fn new(width: u32, height: u32, bgra_premultiplied: Vec<u8>) -> Option<Arc<Self>> {
        if width == 0 || height == 0 || width > 1024 || height > 1024 {
            return None;
        }
        if bgra_premultiplied.len() != (width * height * 4) as usize {
            return None;
        }
        Some(Arc::new(ImageData {
            width,
            height,
            bgra_premultiplied,
        }))
    }
}

/// One recorded draw command, logical pixels, straight-alpha RGBA.
#[derive(Debug, Clone)]
pub enum DrawCmd {
    RoundedRect {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: [u8; 4],
        /// Glass body fill: thinned when an acrylic backdrop is
        /// behind the layer so blur shows through (audit M1 —
        /// explicit tag, no positional heuristic).
        glass: bool,
    },
    /// Hairline border stroke (0.20.0): drawn over a glass fill
    /// so the border never sits *under* translucent fill (which
    /// read as a gray band). Glass thinning is never applied to
    /// strokes. The caller insets the rect by half the stroke
    /// width so the stroke stays inside the fill bounds.
    RoundedRectStroke {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: [u8; 4],
        stroke_width: f32,
    },
    Text {
        /// Borrowed for static glyphs/labels, owned for dynamic
        /// text (search query, badge counts).
        text: Cow<'static, str>,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        size: f32,
        bold: bool,
        color: [u8; 4],
        center: bool,
    },
    Image {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        image: Arc<ImageData>,
    },
}

impl PartialEq for DrawCmd {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                DrawCmd::RoundedRect {
                    x: x1,
                    y: y1,
                    width: w1,
                    height: h1,
                    radius: r1,
                    color: c1,
                    glass: g1,
                },
                DrawCmd::RoundedRect {
                    x: x2,
                    y: y2,
                    width: w2,
                    height: h2,
                    radius: r2,
                    color: c2,
                    glass: g2,
                },
            ) => x1 == x2 && y1 == y2 && w1 == w2 && h1 == h2 && r1 == r2 && c1 == c2 && g1 == g2,
            (
                DrawCmd::RoundedRectStroke {
                    x: x1,
                    y: y1,
                    width: w1,
                    height: h1,
                    radius: r1,
                    color: c1,
                    stroke_width: s1,
                },
                DrawCmd::RoundedRectStroke {
                    x: x2,
                    y: y2,
                    width: w2,
                    height: h2,
                    radius: r2,
                    color: c2,
                    stroke_width: s2,
                },
            ) => x1 == x2 && y1 == y2 && w1 == w2 && h1 == h2 && r1 == r2 && c1 == c2 && s1 == s2,
            (
                DrawCmd::Text {
                    text: t1,
                    x: x1,
                    y: y1,
                    width: w1,
                    height: h1,
                    size: s1,
                    bold: b1,
                    color: c1,
                    center: ce1,
                },
                DrawCmd::Text {
                    text: t2,
                    x: x2,
                    y: y2,
                    width: w2,
                    height: h2,
                    size: s2,
                    bold: b2,
                    color: c2,
                    center: ce2,
                },
            ) => {
                t1 == t2
                    && x1 == x2
                    && y1 == y2
                    && w1 == w2
                    && h1 == h2
                    && s1 == s2
                    && b1 == b2
                    && c1 == c2
                    && ce1 == ce2
            }
            (
                DrawCmd::Image {
                    x: x1,
                    y: y1,
                    width: w1,
                    height: h1,
                    image: i1,
                },
                DrawCmd::Image {
                    x: x2,
                    y: y2,
                    width: w2,
                    height: h2,
                    image: i2,
                },
            ) => x1 == x2 && y1 == y2 && w1 == w2 && h1 == h2 && Arc::ptr_eq(i1, i2),
            _ => false,
        }
    }
}

/// One compositor layer: content drawn once into its own surface,
/// then moved/scaled/faded by visual transform. Unchanged layers
/// are not re-rasterized.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub cmds: Vec<DrawCmd>,
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
    pub opacity: f32,
    /// Logical content size; the surface is allocated at this size
    /// (not full-window). 0 = full window (compat default).
    pub width: f32,
    pub height: f32,
    /// Layer carries glass-body fills that acrylic thinning applies
    /// to (only `glass: true` commands are thinned).
    pub glass: bool,
}

impl Layer {
    pub fn new(cmds: Vec<DrawCmd>) -> Self {
        Layer {
            cmds,
            offset_x: 0.0,
            offset_y: 0.0,
            scale: 1.0,
            opacity: 1.0,
            width: 0.0,
            height: 0.0,
            glass: false,
        }
    }

    /// Reset to identity transform/full-window while keeping the
    /// command buffer capacity (scene pooling).
    pub fn reset(&mut self) {
        self.cmds.clear();
        self.offset_x = 0.0;
        self.offset_y = 0.0;
        self.scale = 1.0;
        self.opacity = 1.0;
        self.width = 0.0;
        self.height = 0.0;
        self.glass = false;
    }
}

/// Which rung of the device ladder succeeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Hardware,
    Warp,
}

/// Typed render failure (audit C1): the host distinguishes device
/// loss (one recreation may help) from argument errors (it cannot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    DeviceLost(String),
    Transient(String),
    Invalid(String),
}

impl RenderError {
    pub fn message(&self) -> &str {
        match self {
            RenderError::DeviceLost(m) | RenderError::Transient(m) | RenderError::Invalid(m) => m,
        }
    }
    pub fn is_device_lost(&self) -> bool {
        matches!(self, RenderError::DeviceLost(_))
    }
    pub fn recreation_may_help(&self) -> bool {
        !matches!(self, RenderError::Invalid(_))
    }
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let kind = match self {
            RenderError::DeviceLost(_) => "device-lost",
            RenderError::Transient(_) => "transient",
            RenderError::Invalid(_) => "invalid",
        };
        write!(f, "{kind}: {}", self.message())
    }
}

impl std::error::Error for RenderError {}

/// Result of waiting on the compositor clock (audit H2: timeout is
/// NOT stop — a stalled compositor must not freeze animation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacingWait {
    /// Compositor tick: present a frame.
    Tick,
    /// Stop handle signaled: pacing thread should exit silently.
    Stop,
    /// No tick within the timeout (DWM busy/locked/fullscreen):
    /// caller keeps waiting or falls back to a timer.
    Timeout,
    /// Wait itself failed.
    Error,
}

#[cfg(target_os = "windows")]
mod windows_impl;
#[cfg(target_os = "windows")]
pub use windows_impl::{set_acrylic, wait_compositor_clock, GpuRenderer};

#[cfg(not(target_os = "windows"))]
mod stub {
    use super::{DeviceKind, Layer, PacingWait, RenderError};

    pub struct GpuRenderer;

    impl GpuRenderer {
        pub fn new() -> Result<(Self, DeviceKind), RenderError> {
            Err(RenderError::Transient(
                "renderer GPU hanya Windows".to_string(),
            ))
        }
        /// # Safety
        /// `hwnd` must be a live window owned by the caller.
        pub unsafe fn attach(&mut self, _hwnd: isize) -> Result<(), RenderError> {
            Err(RenderError::Transient(
                "renderer GPU hanya Windows".to_string(),
            ))
        }
        /// # Safety
        /// `hwnd` must be a window previously attached (or 0).
        pub unsafe fn detach(&mut self, _hwnd: isize) {}
        /// # Safety
        /// `hwnd` must be a live window owned by the caller.
        #[allow(clippy::too_many_arguments)]
        pub unsafe fn present_layers(
            &mut self,
            _hwnd: isize,
            _width: f32,
            _height: f32,
            _scale: f32,
            _layers: &[Layer],
            _opacity: f32,
            _offset_y: f32,
            _glass_alpha_scale: f32,
            _locale: &str,
        ) -> Result<(), RenderError> {
            Err(RenderError::Transient(
                "renderer GPU hanya Windows".to_string(),
            ))
        }
        pub fn check_device(&self) -> bool {
            false
        }
        pub fn measure_text(
            &mut self,
            _text: &str,
            _size: f32,
            _bold: bool,
            _locale: &str,
        ) -> Option<f32> {
            None
        }
    }

    /// # Safety
    /// `stop_handle` must be a live event handle owned by the caller.
    pub unsafe fn wait_compositor_clock(_stop_handle: isize, _timeout_ms: u32) -> PacingWait {
        PacingWait::Error
    }

    /// # Safety
    /// `hwnd` must be a live window owned by the caller.
    pub unsafe fn set_acrylic(_hwnd: isize, _enable: bool, _dark: bool) -> bool {
        false
    }
}

#[cfg(not(target_os = "windows"))]
pub use stub::{set_acrylic, wait_compositor_clock, GpuRenderer};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_defaults_and_reset_keep_capacity() {
        let mut layer = Layer::new(vec![DrawCmd::Text {
            text: Cow::Borrowed("Be"),
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
            size: 12.0,
            bold: true,
            color: [0, 0, 0, 255],
            center: true,
        }]);
        assert_eq!((layer.width, layer.height, layer.glass), (0.0, 0.0, false));
        let cap = layer.cmds.capacity();
        layer.scale = 0.5;
        layer.glass = true;
        layer.reset();
        assert!(layer.cmds.is_empty());
        assert_eq!(layer.cmds.capacity(), cap);
        assert_eq!(layer.scale, 1.0);
        assert!(!layer.glass);
    }

    #[test]
    fn render_error_kinds() {
        assert!(RenderError::DeviceLost("x".into()).recreation_may_help());
        assert!(!RenderError::Invalid("x".into()).recreation_may_help());
        assert!(RenderError::DeviceLost("x".into()).is_device_lost());
    }
}
