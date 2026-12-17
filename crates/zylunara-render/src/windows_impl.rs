//! Windows implementation. COM objects are owned by
//! `GpuRenderer`/`Target`; fields are declared so targets (visuals
//! and surfaces) drop before the devices they were built on.
//! Every fallible call maps to a typed [`RenderError`]; the host
//! then recreates once or falls back to the CPU DIB renderer.
//! Inputs are validated/clamped here: NaN/huge/zero geometry is
//! an `Invalid` error, never an inf matrix or a giant surface.

use super::{DeviceKind, DrawCmd, Layer, PacingWait, RenderError};
use std::collections::HashMap;
use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, POINT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Device, ID2D1DeviceContext, ID2D1Factory1, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_OPTIONS_NONE, D2D1_BITMAP_PROPERTIES1,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_ROUNDED_RECT, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    DCompositionCreateDevice3, DCompositionWaitForCompositorClock, IDCompositionDesktopDevice,
    IDCompositionDevice, IDCompositionSurface, IDCompositionTarget, IDCompositionVisual,
    IDCompositionVisual2, IDCompositionVisual3,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS,
    DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_DEFAULT, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::UI::Controls::MARGINS;

struct LayerState {
    visual: IDCompositionVisual3,
    visual2: IDCompositionVisual2,
    surface: Option<IDCompositionSurface>,
    surface_size: (u32, u32),
    drawn_cmds: Vec<DrawCmd>,
    drawn_scale_bits: u32,
    drawn_glass_bits: u32,
    drawn_locale_en: bool,
}

struct Target {
    target: IDCompositionTarget,
    root: IDCompositionVisual3,
    layers: Vec<LayerState>,
}

/// Text-format cache key: (size bits, bold, center, locale-is-en).
type FormatKey = (u32, bool, bool, bool);

pub struct GpuRenderer {
    // Targets first: visuals/surfaces drop before their devices.
    targets: HashMap<isize, Target>,
    /// DWrite formats are device-independent: safe to cache across
    /// surfaces/frames (audit M3). Bounded by distinct sizes used.
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    /// Reused UTF-16 scratch for text drawing/measuring.
    wide_scratch: Vec<u16>,
    dcomp: IDCompositionDesktopDevice,
    dwrite: IDWriteFactory,
    // Kept alive for the D2D/DComp devices built on them.
    _d2d_device: ID2D1Device,
    _d3d: ID3D11Device,
}

/// Classify an HRESULT (audit C1): device-removed/reset/hung and
/// D2D recreate-target are device loss; E_INVALIDARG and friends
/// are programming errors recreation cannot fix.
fn classify(what: &str, e: windows::core::Error) -> RenderError {
    let code = e.code().0 as u32;
    let message = format!("{what}: {e} (0x{code:08X})");
    match code {
        // DXGI_ERROR_DEVICE_REMOVED / _RESET / _HUNG /
        // _INTERNAL_ERROR, D2DERR_RECREATE_TARGET.
        0x887A_0005 | 0x887A_0007 | 0x887A_0006 | 0x887A_0020 | 0x8899_000C => {
            RenderError::DeviceLost(message)
        }
        // E_INVALIDARG, E_POINTER, DXGI_ERROR_INVALID_CALL.
        0x8007_0057 | 0x8000_4003 | 0x887A_0001 => RenderError::Invalid(message),
        _ => RenderError::Transient(message),
    }
}

fn invalid(message: &str) -> RenderError {
    RenderError::Invalid(message.to_string())
}

impl GpuRenderer {
    /// Device ladder: hardware D3D11 (BGRA) -> WARP -> Err (host
    /// falls back to CPU; in auto mode the host treats WARP as a
    /// failed probe). DComp device is created from the D2D device
    /// so surface BeginDraw yields an ID2D1DeviceContext.
    pub fn new() -> Result<(Self, DeviceKind), RenderError> {
        // SAFETY: documented creation calls; every result checked.
        unsafe {
            let levels = [D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_10_1];
            let mut kind = DeviceKind::Hardware;
            let mut d3d: Option<ID3D11Device> = None;
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                let mut device: Option<ID3D11Device> = None;
                let ok = D3D11CreateDevice(
                    None,
                    driver,
                    Default::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    Some(&levels),
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    None,
                )
                .is_ok();
                if ok && device.is_some() {
                    d3d = device;
                    kind = if driver == D3D_DRIVER_TYPE_WARP {
                        DeviceKind::Warp
                    } else {
                        DeviceKind::Hardware
                    };
                    break;
                }
            }
            let d3d = d3d.ok_or_else(|| {
                RenderError::Transient("D3D11CreateDevice gagal (hardware+WARP)".to_string())
            })?;
            let dxgi: IDXGIDevice = d3d.cast().map_err(|e| classify("IDXGIDevice", e))?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| classify("D2D1CreateFactory", e))?;
            let d2d_device = factory
                .CreateDevice(&dxgi)
                .map_err(|e| classify("ID2D1Factory1::CreateDevice", e))?;
            let dcomp: IDCompositionDesktopDevice = DCompositionCreateDevice3(&d2d_device)
                .map_err(|e| classify("DCompositionCreateDevice3", e))?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| classify("DWriteCreateFactory", e))?;
            Ok((
                GpuRenderer {
                    targets: HashMap::new(),
                    formats: HashMap::new(),
                    wide_scratch: Vec::new(),
                    dcomp,
                    dwrite,
                    _d2d_device: d2d_device,
                    _d3d: d3d,
                },
                kind,
            ))
        }
    }

    /// # Safety
    /// `hwnd` must be a live window owned by the calling process,
    /// on the UI thread that owns this renderer.
    pub unsafe fn attach(&mut self, hwnd: isize) -> Result<(), RenderError> {
        if hwnd == 0 {
            return Err(invalid("attach: hwnd nol"));
        }
        if self.targets.contains_key(&hwnd) {
            return Ok(());
        }
        let target = self
            .dcomp
            .CreateTargetForHwnd(HWND(hwnd as *mut core::ffi::c_void), true)
            .map_err(|e| classify("CreateTargetForHwnd", e))?;
        let root: IDCompositionVisual3 = self
            .dcomp
            .CreateVisual()
            .map_err(|e| classify("CreateVisual", e))?
            .cast()
            .map_err(|e| classify("IDCompositionVisual3", e))?;
        target.SetRoot(&root).map_err(|e| classify("SetRoot", e))?;
        self.targets.insert(
            hwnd,
            Target {
                target,
                root,
                layers: Vec::new(),
            },
        );
        Ok(())
    }

    /// # Safety
    /// `hwnd` must be a window previously attached (or 0).
    pub unsafe fn detach(&mut self, hwnd: isize) {
        if let Some(target) = self.targets.remove(&hwnd) {
            let _ = target.target.SetRoot(None::<&IDCompositionVisual>);
            let _ = self.dcomp.Commit();
        }
    }

    /// Device still usable? Host calls this on resume/display/DWM
    /// events so idle device loss is detected (audit H5), not only
    /// on the next present.
    pub fn check_device(&self) -> bool {
        // SAFETY: documented state query.
        unsafe {
            self.dcomp
                .cast::<IDCompositionDevice>()
                .and_then(|d| d.CheckDeviceState())
                .map(|b| b.as_bool())
                .unwrap_or(false)
        }
    }

    fn text_format(
        &mut self,
        size: f32,
        bold: bool,
        center: bool,
        locale_en: bool,
    ) -> Result<IDWriteTextFormat, RenderError> {
        let key = (size.to_bits(), bold, center, locale_en);
        if let Some(format) = self.formats.get(&key) {
            return Ok(format.clone());
        }
        // SAFETY: static NUL-terminated wide strings.
        let format = unsafe {
            const FAMILY: &[u16] = &[
                'S' as u16, 'e' as u16, 'g' as u16, 'o' as u16, 'e' as u16, ' ' as u16, 'U' as u16,
                'I' as u16, 0,
            ];
            const LOCALE_ID: &[u16] = &[
                'i' as u16, 'd' as u16, '-' as u16, 'I' as u16, 'D' as u16, 0,
            ];
            const LOCALE_EN: &[u16] = &[
                'e' as u16, 'n' as u16, '-' as u16, 'U' as u16, 'S' as u16, 0,
            ];
            let locale = if locale_en { LOCALE_EN } else { LOCALE_ID };
            let format = self
                .dwrite
                .CreateTextFormat(
                    PCWSTR(FAMILY.as_ptr()),
                    None,
                    if bold {
                        DWRITE_FONT_WEIGHT_BOLD
                    } else {
                        DWRITE_FONT_WEIGHT_NORMAL
                    },
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
                .map_err(|e| classify("CreateTextFormat", e))?;
            let _ = format.SetTextAlignment(if center {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            });
            let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            format
        };
        // Bound the cache; distinct (size,bold,center,locale) in
        // practice is a few dozen.
        if self.formats.len() < 256 {
            self.formats.insert(key, format.clone());
        }
        Ok(format)
    }

    /// DirectWrite-measured text width in logical pixels, so host
    /// layout uses the same metrics as GPU rendering (audit M6).
    /// `locale` is a BCP-47 tag from settings ("id-ID"/"en-US").
    pub fn measure_text(&mut self, text: &str, size: f32, bold: bool, locale: &str) -> Option<f32> {
        if !size.is_finite() || size <= 0.0 || size > 512.0 {
            return None;
        }
        let locale_en = locale.to_ascii_lowercase().starts_with("en");
        let format = self.text_format(size, bold, false, locale_en).ok()?;
        self.wide_scratch.clear();
        self.wide_scratch.extend(text.encode_utf16());
        // SAFETY: format/scratch live across the calls.
        unsafe {
            let layout = self
                .dwrite
                .CreateTextLayout(&self.wide_scratch, &format, 100_000.0, size * 4.0)
                .ok()?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics).ok()?;
            if metrics.width.is_finite() && metrics.width >= 0.0 {
                Some(metrics.width)
            } else {
                None
            }
        }
    }

    /// Present layers for one window. Logical size/scale; surfaces
    /// are physical pixels sized per layer. Unchanged layer content
    /// is not re-rasterized — only transforms/opacity update, then
    /// one Commit.
    ///
    /// # Safety
    /// `hwnd` must be a live window owned by the calling process,
    /// on the UI thread that owns this renderer.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn present_layers(
        &mut self,
        hwnd: isize,
        width: f32,
        height: f32,
        scale: f32,
        layers: &[Layer],
        opacity: f32,
        offset_y: f32,
        glass_alpha_scale: f32,
        locale: &str,
    ) -> Result<(), RenderError> {
        // Validate before touching COM (audit M7).
        if hwnd == 0
            || !width.is_finite()
            || !height.is_finite()
            || !scale.is_finite()
            || width <= 0.0
            || height <= 0.0
            || width > 16_384.0
            || height > 16_384.0
            || scale <= 0.0
            || scale > 8.0
            || layers.len() > 64
        {
            return Err(invalid("present_layers: geometri tidak valid"));
        }
        for layer in layers {
            if !layer.offset_x.is_finite()
                || !layer.offset_y.is_finite()
                || !layer.scale.is_finite()
                || layer.scale <= 0.0
                || layer.scale > 16.0
                || layer.width < 0.0
                || layer.height < 0.0
                || layer.width > 16_384.0
                || layer.height > 16_384.0
                || layer.cmds.len() > 4096
            {
                return Err(invalid("present_layers: layer tidak valid"));
            }
        }
        let opacity = if opacity.is_finite() {
            opacity.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let offset_y = if offset_y.is_finite() { offset_y } else { 0.0 };
        let glass_alpha_scale = if glass_alpha_scale.is_finite() {
            glass_alpha_scale.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let locale_en = locale.to_ascii_lowercase().starts_with("en");
        self.attach(hwnd)?;
        let result = self.present_inner(
            hwnd,
            width,
            height,
            scale,
            layers,
            opacity,
            offset_y,
            glass_alpha_scale,
            locale_en,
        );
        if result.is_err() {
            // Audit M8: staged mutations may not have committed.
            // Flush removals with a best-effort commit and mark
            // every layer dirty so the next present redraws and
            // commits wholesale instead of trusting drawn_cmds.
            let _ = self.dcomp.Commit();
            if let Some(target) = self.targets.get_mut(&hwnd) {
                for state in &mut target.layers {
                    state.drawn_cmds.clear();
                    state.drawn_scale_bits = 0;
                }
            }
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn present_inner(
        &mut self,
        hwnd: isize,
        width: f32,
        height: f32,
        scale: f32,
        layers: &[Layer],
        opacity: f32,
        offset_y: f32,
        glass_alpha_scale: f32,
        locale_en: bool,
    ) -> Result<(), RenderError> {
        // Pre-create text formats for dirty layers before borrowing
        // the target mutably (split borrow without COM clones).
        // Formats are cached; this is a hash lookup per text size.
        let mut formats: HashMap<FormatKey, IDWriteTextFormat> = HashMap::new();
        for layer in layers {
            for cmd in &layer.cmds {
                if let DrawCmd::Text {
                    size, bold, center, ..
                } = cmd
                {
                    let key = (size.to_bits(), *bold, *center, locale_en);
                    if let std::collections::hash_map::Entry::Vacant(entry) = formats.entry(key) {
                        let format = self.text_format(*size, *bold, *center, locale_en)?;
                        entry.insert(format);
                    }
                }
            }
        }
        let dcomp = &self.dcomp;
        let wide_scratch = &mut self.wide_scratch;
        let target = self
            .targets
            .get_mut(&hwnd)
            .ok_or_else(|| RenderError::Transient("target hilang".to_string()))?;
        while target.layers.len() < layers.len() {
            let visual2 = dcomp
                .CreateVisual()
                .map_err(|e| classify("CreateVisual", e))?;
            let visual: IDCompositionVisual3 = visual2
                .cast()
                .map_err(|e| classify("IDCompositionVisual3", e))?;
            target
                .root
                .AddVisual(&visual, false, None::<&IDCompositionVisual>)
                .map_err(|e| classify("AddVisual", e))?;
            target.layers.push(LayerState {
                visual,
                visual2,
                surface: None,
                surface_size: (0, 0),
                drawn_cmds: Vec::new(),
                drawn_scale_bits: 0,
                drawn_glass_bits: 0,
                drawn_locale_en: locale_en,
            });
        }
        while target.layers.len() > layers.len() {
            if let Some(layer) = target.layers.pop() {
                let _ = target.root.RemoveVisual(&layer.visual);
            }
        }
        for (state, layer) in target.layers.iter_mut().zip(layers.iter()) {
            // Per-layer surface sizing (audit M2): a Dock tile
            // layer is tile-sized, not full-Dock-sized.
            let logical_w = if layer.width > 0.0 {
                layer.width
            } else {
                width
            };
            let logical_h = if layer.height > 0.0 {
                layer.height
            } else {
                height
            };
            let phys_w = (logical_w * scale).ceil().max(1.0) as u32;
            let phys_h = (logical_h * scale).ceil().max(1.0) as u32;
            let needs_surface = state.surface.is_none() || state.surface_size != (phys_w, phys_h);
            if needs_surface {
                let surface = dcomp
                    .CreateSurface(
                        phys_w,
                        phys_h,
                        DXGI_FORMAT_B8G8R8A8_UNORM,
                        DXGI_ALPHA_MODE_PREMULTIPLIED,
                    )
                    .map_err(|e| classify("CreateSurface", e))?;
                state
                    .visual
                    .SetContent(&surface)
                    .map_err(|e| classify("SetContent", e))?;
                state.surface = Some(surface);
                state.surface_size = (phys_w, phys_h);
                state.drawn_cmds.clear();
                state.drawn_scale_bits = 0;
            }
            let dirty = state.drawn_cmds != layer.cmds
                || state.drawn_scale_bits != scale.to_bits()
                || state.drawn_glass_bits != glass_alpha_scale.to_bits()
                || state.drawn_locale_en != locale_en;
            if dirty {
                if let Some(surface) = &state.surface {
                    draw_layer(
                        surface,
                        &formats,
                        wide_scratch,
                        layer,
                        scale,
                        glass_alpha_scale,
                        locale_en,
                    )?;
                }
                // clone_from reuses Vec/String capacities (M3).
                state.drawn_cmds.clone_from(&layer.cmds);
                state.drawn_scale_bits = scale.to_bits();
                state.drawn_glass_bits = glass_alpha_scale.to_bits();
                state.drawn_locale_en = locale_en;
            }
            let matrix = windows_numerics::Matrix3x2 {
                M11: layer.scale,
                M12: 0.0,
                M21: 0.0,
                M22: layer.scale,
                M31: layer.offset_x * scale,
                M32: layer.offset_y * scale,
            };
            state
                .visual2
                .SetTransform2(&matrix)
                .map_err(|e| classify("SetTransform2", e))?;
            let layer_opacity = if layer.opacity.is_finite() {
                layer.opacity.clamp(0.0, 1.0)
            } else {
                1.0
            };
            state
                .visual
                .SetOpacity2(layer_opacity)
                .map_err(|e| classify("SetOpacity2", e))?;
        }
        target
            .root
            .SetOffsetY2(offset_y * scale)
            .map_err(|e| classify("root SetOffsetY2", e))?;
        target
            .root
            .SetOpacity2(opacity)
            .map_err(|e| classify("root SetOpacity2", e))?;
        dcomp.Commit().map_err(|e| classify("Commit", e))?;
        Ok(())
    }
}

fn color_f(rgba: [u8; 4]) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: rgba[0] as f32 / 255.0,
        g: rgba[1] as f32 / 255.0,
        b: rgba[2] as f32 / 255.0,
        a: rgba[3] as f32 / 255.0,
    }
}

/// Rasterize one layer into its surface via Direct2D/DirectWrite.
/// Grayscale AA: correct on transparent glass. One brush reused
/// via SetColor for every command (audit M3).
unsafe fn draw_layer(
    surface: &IDCompositionSurface,
    formats: &HashMap<FormatKey, IDWriteTextFormat>,
    wide_scratch: &mut Vec<u16>,
    layer: &Layer,
    scale: f32,
    glass_alpha_scale: f32,
    locale_en: bool,
) -> Result<(), RenderError> {
    let mut offset = POINT::default();
    let ctx: ID2D1DeviceContext = surface
        .BeginDraw(None, &mut offset)
        .map_err(|e| classify("BeginDraw", e))?;
    let result = (|| -> Result<(), RenderError> {
        ctx.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        ctx.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        ctx.SetDpi(96.0 * scale, 96.0 * scale);
        let transform = windows_numerics::Matrix3x2 {
            M11: 1.0,
            M12: 0.0,
            M21: 0.0,
            M22: 1.0,
            M31: offset.x as f32 / scale,
            M32: offset.y as f32 / scale,
        };
        ctx.SetTransform(&transform);
        ctx.Clear(Some(&D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        }));
        let brush: ID2D1SolidColorBrush = ctx
            .CreateSolidColorBrush(&color_f([0, 0, 0, 255]), None)
            .map_err(|e| classify("CreateSolidColorBrush", e))?;
        for cmd in &layer.cmds {
            match cmd {
                DrawCmd::RoundedRect {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                    glass,
                } => {
                    // Explicit glass tag (M1): only glass-body
                    // fills on glass layers thin for acrylic.
                    let mut rgba = *color;
                    if *glass && layer.glass {
                        rgba[3] = (rgba[3] as f32 * glass_alpha_scale) as u8;
                    }
                    brush.SetColor(&color_f(rgba));
                    let rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: *x,
                            top: *y,
                            right: x + width,
                            bottom: y + height,
                        },
                        radiusX: *radius,
                        radiusY: *radius,
                    };
                    ctx.FillRoundedRectangle(&rect, &brush);
                }
                DrawCmd::RoundedRectStroke {
                    x,
                    y,
                    width,
                    height,
                    radius,
                    color,
                    stroke_width,
                } => {
                    // No glass thinning for strokes (0.20.0):
                    // the hairline stays at its token alpha so
                    // the edge reads over any backdrop.
                    brush.SetColor(&color_f(*color));
                    let rect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: *x,
                            top: *y,
                            right: x + width,
                            bottom: y + height,
                        },
                        radiusX: *radius,
                        radiusY: *radius,
                    };
                    ctx.DrawRoundedRectangle(&rect, &brush, *stroke_width, None);
                }
                DrawCmd::Text {
                    text,
                    x,
                    y,
                    width,
                    height,
                    size,
                    bold,
                    color,
                    center,
                } => {
                    let key = (size.to_bits(), *bold, *center, locale_en);
                    let Some(format) = formats.get(&key) else {
                        continue;
                    };
                    brush.SetColor(&color_f(*color));
                    wide_scratch.clear();
                    wide_scratch.extend(text.encode_utf16());
                    let rect = D2D_RECT_F {
                        left: *x,
                        top: *y,
                        right: x + width,
                        bottom: y + height,
                    };
                    ctx.DrawText(
                        wide_scratch,
                        format,
                        &rect,
                        &brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                DrawCmd::Image {
                    x,
                    y,
                    width,
                    height,
                    image,
                } => {
                    // Bitmap created only when the layer
                    // re-rasterizes (static tile content: once).
                    let properties = D2D1_BITMAP_PROPERTIES1 {
                        pixelFormat: D2D1_PIXEL_FORMAT {
                            format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                        },
                        dpiX: 96.0 * scale,
                        dpiY: 96.0 * scale,
                        bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                        colorContext: std::mem::ManuallyDrop::new(None),
                    };
                    let bitmap = ctx
                        .CreateBitmap(
                            D2D_SIZE_U {
                                width: image.width,
                                height: image.height,
                            },
                            Some(image.bgra_premultiplied.as_ptr() as *const core::ffi::c_void),
                            image.width * 4,
                            &properties,
                        )
                        .map_err(|e| classify("CreateBitmap(icon)", e))?;
                    let dest = D2D_RECT_F {
                        left: *x,
                        top: *y,
                        right: x + width,
                        bottom: y + height,
                    };
                    ctx.DrawBitmap(
                        &bitmap,
                        Some(&dest),
                        1.0,
                        D2D1_INTERPOLATION_MODE_LINEAR,
                        None,
                        None,
                    );
                }
            }
        }
        Ok(())
    })();
    // EndDraw must run even on draw error, or the surface wedges.
    let end = surface.EndDraw().map_err(|e| classify("EndDraw", e));
    result.and(end)
}

/// Block until the next compositor-clock tick (vsync), the stop
/// handle signals, or the timeout elapses. Timeout is distinct
/// from stop (audit H2).
///
/// # Safety
/// `stop_handle` must be a live event handle owned by the caller
/// for the whole wait; it is never closed here.
pub unsafe fn wait_compositor_clock(stop_handle: isize, timeout_ms: u32) -> PacingWait {
    if stop_handle == 0 {
        return PacingWait::Error;
    }
    let handles = [HANDLE(stop_handle as *mut core::ffi::c_void)];
    // DCompositionWaitForCompositorClock returns WAIT_OBJECT_0
    // (0) + the index of the signaled handle in the array, or
    // WAIT_OBJECT_0 + count when the compositor clock itself
    // ticks. With exactly one stop handle that means: 0 = stop
    // handle, 1 = compositor tick. (0.20.0: this mapping was
    // inverted, so the first tick killed the pacing thread and
    // panels froze as empty glass boxes.) WAIT_TIMEOUT (258) =
    // no tick; WAIT_FAILED = error.
    match DCompositionWaitForCompositorClock(Some(&handles), timeout_ms) {
        1 => PacingWait::Tick,
        0 => PacingWait::Stop,
        258 => PacingWait::Timeout,
        _ => PacingWait::Error,
    }
}

/// DWM acrylic system backdrop (Windows 11). Rectangular surfaces
/// only (bar/panels); the Dock pill deliberately never gets this.
/// Disabling reverts backdrop, sheet-of-glass margins, and corner
/// preference (audit H1/L6) so no ghost glass remains.
///
/// # Safety
/// `hwnd` must be a live window owned by the calling process.
pub unsafe fn set_acrylic(hwnd: isize, enable: bool, dark: bool) -> bool {
    if hwnd == 0 {
        return false;
    }
    let window = HWND(hwnd as *mut core::ffi::c_void);
    let backdrop = if enable {
        DWMSBT_TRANSIENTWINDOW
    } else {
        DWMSBT_NONE
    };
    let backdrop_ok = DwmSetWindowAttribute(
        window,
        DWMWA_SYSTEMBACKDROP_TYPE,
        &backdrop as *const _ as *const core::ffi::c_void,
        std::mem::size_of_val(&backdrop) as u32,
    )
    .is_ok();
    if enable {
        if !backdrop_ok {
            return false;
        }
        let dark_flag: i32 = if dark { 1 } else { 0 };
        let dark_ok = DwmSetWindowAttribute(
            window,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_flag as *const _ as *const core::ffi::c_void,
            4,
        )
        .is_ok();
        let corner = DWMWCP_ROUND;
        let corner_ok = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner) as u32,
        )
        .is_ok();
        let margins = MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        };
        let margins_ok = DwmExtendFrameIntoClientArea(window, &margins).is_ok();
        // Sub-attribute failure = no visible backdrop; report it
        // so the host does not thin glass over nothing (L6).
        dark_ok && corner_ok && margins_ok
    } else {
        let margins = MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 0,
        };
        let margins_ok = DwmExtendFrameIntoClientArea(window, &margins).is_ok();
        let corner = DWMWCP_DEFAULT;
        let corner_ok = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const core::ffi::c_void,
            std::mem::size_of_val(&corner) as u32,
        )
        .is_ok();
        backdrop_ok && margins_ok && corner_ok
    }
}
