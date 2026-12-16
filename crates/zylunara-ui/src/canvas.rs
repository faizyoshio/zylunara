//! Opaque 32bpp DIB back buffer with shape fills and GDI text.
//!
//! Unlike the shell's layered surfaces this canvas is opaque and is
//! presented with `BitBlt` into a normal overlapped window, so there
//! is no per-pixel-alpha text problem and no layered composition cost
//! for large windows.

use std::ffi::c_void;
use std::ptr;

use windows_sys::Win32::Foundation::{COLORREF, HWND, RECT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW,
    GetDC, GetTextExtentPoint32W, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_CENTER,
    DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK,
    FW_BOLD, FW_NORMAL, HBITMAP, HDC, HFONT, RGBQUAD, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{DestroyIcon, DrawIconEx, DI_NORMAL, HICON};

use zylunara_core::geometry::Rect;
use zylunara_core::theme::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn make_font(size: f32, bold: bool, scale: f32, monospace: bool) -> HFONT {
    let face = wide(if monospace { "Consolas" } else { "Segoe UI" });
    // SAFETY: face buffer outlives the call; null is checked by callers.
    unsafe {
        CreateFontW(
            -((size * scale).round() as i32),
            0,
            0,
            0,
            if bold {
                FW_BOLD as i32
            } else {
                FW_NORMAL as i32
            },
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

/// Measured logical width of `text` at the given font size.
pub fn measure_text(text: &str, size: f32, bold: bool, scale: f32) -> f32 {
    // SAFETY: DC/font handles checked and released; buffers outlive calls.
    unsafe {
        let dc = GetDC(ptr::null_mut());
        if dc.is_null() {
            return text.chars().count() as f32 * size * 0.55;
        }
        let font = make_font(size, bold, scale, false);
        if font.is_null() {
            ReleaseDC(ptr::null_mut(), dc);
            return text.chars().count() as f32 * size * 0.55;
        }
        let old_font = SelectObject(dc, font);
        let wide_text = wide(text);
        let mut extent: SIZE = std::mem::zeroed();
        let ok = GetTextExtentPoint32W(
            dc,
            wide_text.as_ptr(),
            text.encode_utf16().count() as i32,
            &mut extent,
        );
        SelectObject(dc, old_font);
        DeleteObject(font);
        ReleaseDC(ptr::null_mut(), dc);
        if ok != 0 && scale > 0.0 {
            extent.cx as f32 / scale
        } else {
            text.chars().count() as f32 * size * 0.55
        }
    }
}

pub struct Canvas {
    hdc: HDC,
    bitmap: HBITMAP,
    old_bitmap: *mut c_void,
    pixels: *mut u32,
    width: i32,
    height: i32,
    scale: f32,
}

// SAFETY: a Canvas is only ever used from the UI thread that created
// it; the raw handles are not shared. Send is not implemented.
impl Canvas {
    pub fn new(logical_width: f32, logical_height: f32, scale: f32) -> Option<Canvas> {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let width = (logical_width * scale).round().max(1.0) as i32;
        let height = (logical_height * scale).round().max(1.0) as i32;
        // SAFETY: standard DIB-section creation; every handle checked,
        // Drop releases whatever was acquired.
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                return None;
            }
            let hdc = CreateCompatibleDC(screen_dc);
            ReleaseDC(ptr::null_mut(), screen_dc);
            if hdc.is_null() {
                return None;
            }
            let mut info: BITMAPINFO = std::mem::zeroed();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: 0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            info.bmiColors = [RGBQUAD {
                rgbBlue: 0,
                rgbGreen: 0,
                rgbRed: 0,
                rgbReserved: 0,
            }];
            let mut bits: *mut c_void = ptr::null_mut();
            let bitmap =
                CreateDIBSection(hdc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                DeleteDC(hdc);
                return None;
            }
            let old_bitmap = SelectObject(hdc, bitmap);
            SetBkMode(hdc, TRANSPARENT as i32);
            Some(Canvas {
                hdc,
                bitmap,
                old_bitmap,
                pixels: bits as *mut u32,
                width,
                height,
                scale,
            })
        }
    }

    pub fn logical_width(&self) -> f32 {
        self.width as f32 / self.scale
    }

    pub fn logical_height(&self) -> f32 {
        self.height as f32 / self.scale
    }

    pub fn clear(&mut self, color: Color) {
        let px = 0xFF00_0000 | ((color.r as u32) << 16) | ((color.g as u32) << 8) | color.b as u32;
        // SAFETY: pixels covers width*height u32s from CreateDIBSection.
        unsafe {
            std::slice::from_raw_parts_mut(self.pixels, (self.width * self.height) as usize)
                .fill(px);
        }
    }

    fn blend_pixel(&mut self, x: i32, y: i32, src: u32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        // SAFETY: bounds checked above.
        unsafe {
            let slot = self.pixels.add((y * self.width + x) as usize);
            let src_a = src >> 24;
            if src_a == 255 {
                *slot = src;
                return;
            }
            if src_a == 0 {
                return;
            }
            let dst = *slot;
            let inv = 255 - src_a;
            let blend = |s: u32, d: u32| s + (d * inv) / 255;
            let out_a = blend(src_a, dst >> 24);
            let out_r = blend((src >> 16) & 0xFF, (dst >> 16) & 0xFF);
            let out_g = blend((src >> 8) & 0xFF, (dst >> 8) & 0xFF);
            let out_b = blend(src & 0xFF, dst & 0xFF);
            *slot = (out_a << 24) | (out_r << 16) | (out_g << 8) | out_b;
        }
    }

    /// Alpha-blended rounded rectangle in logical pixels.
    pub fn fill_rounded(&mut self, rect: Rect, radius: f32, color: Color) {
        if rect.width <= 0.0 || rect.height <= 0.0 || color.a == 0 {
            return;
        }
        let a = color.a as u32;
        let premul = (a << 24)
            | (((color.r as u32 * a) / 255) << 16)
            | (((color.g as u32 * a) / 255) << 8)
            | ((color.b as u32 * a) / 255);
        let x0 = ((rect.x * self.scale).floor() as i32).max(0);
        let y0 = ((rect.y * self.scale).floor() as i32).max(0);
        let x1 = ((rect.right() * self.scale).ceil() as i32).min(self.width);
        let y1 = ((rect.bottom() * self.scale).ceil() as i32).min(self.height);
        let r = (radius * self.scale)
            .min((x1 - x0) as f32 / 2.0)
            .min((y1 - y0) as f32 / 2.0);
        for y in y0..y1 {
            // Scanline span: interior rows fill in one memset-speed run.
            let (mut sx, mut ex) = (x0, x1);
            if r > 0.5 {
                let cy = if (y as f32) < y0 as f32 + r {
                    y0 as f32 + r
                } else if (y as f32) > y1 as f32 - r {
                    y1 as f32 - r
                } else {
                    y as f32
                };
                let dy = y as f32 - cy;
                if dy != 0.0 {
                    let dx = (r * r - dy * dy).max(0.0).sqrt();
                    sx = ((x0 as f32 + r - dx).ceil() as i32).max(x0);
                    ex = ((x1 as f32 - r + dx).floor() as i32).min(x1);
                }
            }
            if a == 255 {
                // SAFETY: span clamped to the DIB above.
                unsafe {
                    let start = self.pixels.add((y * self.width + sx) as usize);
                    std::slice::from_raw_parts_mut(start, (ex - sx).max(0) as usize).fill(premul);
                }
            } else {
                for x in sx..ex {
                    self.blend_pixel(x, y, premul);
                }
            }
        }
    }

    pub fn fill_rect(&mut self, rect: Rect, color: Color) {
        self.fill_rounded(rect, 0.0, color);
    }

    /// Hairline border: outer rounded rect in border color, inner
    /// rounded rect in fill color inset by one logical pixel.
    pub fn panel(&mut self, rect: Rect, radius: f32, fill: Color, border: Color) {
        self.fill_rounded(rect, radius, border);
        self.fill_rounded(
            Rect::new(
                rect.x + 1.0,
                rect.y + 1.0,
                (rect.width - 2.0).max(0.0),
                (rect.height - 2.0).max(0.0),
            ),
            (radius - 1.0).max(0.0),
            fill,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text_impl(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: Color,
        format: u32,
        monospace: bool,
    ) {
        if text.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        // SAFETY: font checked and deleted after use; buffers outlive call.
        unsafe {
            let font = make_font(size, bold, self.scale, monospace);
            if font.is_null() {
                return;
            }
            let old_font = SelectObject(self.hdc, font);
            SetTextColor(
                self.hdc,
                (color.r as COLORREF)
                    | ((color.g as COLORREF) << 8)
                    | ((color.b as COLORREF) << 16),
            );
            let wide_text = wide(text);
            let mut rc = RECT {
                left: (rect.x * self.scale) as i32,
                top: (rect.y * self.scale) as i32,
                right: (rect.right() * self.scale) as i32,
                bottom: (rect.bottom() * self.scale) as i32,
            };
            DrawTextW(
                self.hdc,
                wide_text.as_ptr(),
                -1,
                &mut rc,
                format | DT_NOPREFIX,
            );
            SelectObject(self.hdc, old_font);
            DeleteObject(font);
        }
    }

    /// One line, vertically centered, ellipsized to fit.
    pub fn draw_text(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        bold: bool,
        color: Color,
        align: Align,
    ) {
        let align_flag = match align {
            Align::Left => DT_LEFT,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        self.draw_text_impl(
            text,
            rect,
            size,
            bold,
            color,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | align_flag,
            false,
        );
    }

    /// One monospace line, left-aligned, no ellipsis (terminal grid).
    pub fn draw_text_mono(&mut self, text: &str, rect: Rect, size: f32, bold: bool, color: Color) {
        self.draw_text_impl(
            text,
            rect,
            size,
            bold,
            color,
            DT_SINGLELINE | DT_VCENTER | DT_LEFT,
            true,
        );
    }

    /// Wrapped multi-line text, top-aligned (preview pane).
    pub fn draw_text_wrapped(
        &mut self,
        text: &str,
        rect: Rect,
        size: f32,
        color: Color,
        monospace: bool,
    ) {
        self.draw_text_impl(
            text,
            rect,
            size,
            false,
            color,
            DT_WORDBREAK | DT_LEFT,
            monospace,
        );
    }

    /// Draw a system icon (HICON as isize) into a logical rect.
    /// The caller owns the icon and must destroy it (see destroy_icon).
    pub fn draw_icon(&mut self, icon: isize, rect: Rect) {
        if icon == 0 {
            return;
        }
        // SAFETY: icon handle comes from SHGetFileInfoW in the caller.
        unsafe {
            DrawIconEx(
                self.hdc,
                (rect.x * self.scale) as i32,
                (rect.y * self.scale) as i32,
                icon as HICON,
                (rect.width * self.scale) as i32,
                (rect.height * self.scale) as i32,
                0,
                ptr::null_mut(),
                DI_NORMAL,
            );
        }
    }

    /// Draw premultiplied BGRA pixels into a logical rect with
    /// bilinear sampling. Dimensions and buffer length are validated;
    /// hostile or truncated input is ignored rather than panicking.
    pub fn draw_bgra_premultiplied(
        &mut self,
        pixels: &[u8],
        width: u32,
        height: u32,
        rect: Rect,
    ) -> bool {
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return false;
        }
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(4))
        else {
            return false;
        };
        if pixels.len() < expected
            || !rect.x.is_finite()
            || !rect.y.is_finite()
            || !rect.width.is_finite()
            || !rect.height.is_finite()
            || rect.width <= 0.0
            || rect.height <= 0.0
        {
            return false;
        }
        let dst_x0 = (rect.x * self.scale).floor() as i32;
        let dst_y0 = (rect.y * self.scale).floor() as i32;
        let dst_x1 = (rect.right() * self.scale).ceil() as i32;
        let dst_y1 = (rect.bottom() * self.scale).ceil() as i32;
        let clip_x0 = dst_x0.max(0);
        let clip_y0 = dst_y0.max(0);
        let clip_x1 = dst_x1.min(self.width);
        let clip_y1 = dst_y1.min(self.height);
        if clip_x0 >= clip_x1 || clip_y0 >= clip_y1 {
            return false;
        }
        let sample = |x: i32, y: i32| -> [f32; 4] {
            let x = x.clamp(0, width as i32 - 1) as usize;
            let y = y.clamp(0, height as i32 - 1) as usize;
            let i = (y * width as usize + x) * 4;
            [
                pixels[i] as f32,
                pixels[i + 1] as f32,
                pixels[i + 2] as f32,
                pixels[i + 3] as f32,
            ]
        };
        for y in clip_y0..clip_y1 {
            let v = ((y as f32 + 0.5) - rect.y * self.scale) / (rect.height * self.scale);
            let src_y = (v * height as f32 - 0.5).clamp(0.0, (height - 1) as f32);
            let y0 = src_y.floor() as i32;
            let y1 = (y0 + 1).min(height as i32 - 1);
            let fy = src_y - y0 as f32;
            for x in clip_x0..clip_x1 {
                let u = ((x as f32 + 0.5) - rect.x * self.scale) / (rect.width * self.scale);
                let src_x = (u * width as f32 - 0.5).clamp(0.0, (width - 1) as f32);
                let x0 = src_x.floor() as i32;
                let x1 = (x0 + 1).min(width as i32 - 1);
                let fx = src_x - x0 as f32;
                let p00 = sample(x0, y0);
                let p10 = sample(x1, y0);
                let p01 = sample(x0, y1);
                let p11 = sample(x1, y1);
                let mut out = [0f32; 4];
                for c in 0..4 {
                    let top = p00[c] + (p10[c] - p00[c]) * fx;
                    let bottom = p01[c] + (p11[c] - p01[c]) * fx;
                    out[c] = top + (bottom - top) * fy;
                }
                let b = out[0].round().clamp(0.0, 255.0) as u32;
                let g = out[1].round().clamp(0.0, 255.0) as u32;
                let r = out[2].round().clamp(0.0, 255.0) as u32;
                let a = out[3].round().clamp(0.0, 255.0) as u32;
                self.blend_pixel(x, y, (a << 24) | (r << 16) | (g << 8) | b);
            }
        }
        true
    }

    /// Present into a window DC (from BeginPaint) with BitBlt.
    pub fn blit_to(&self, target_dc: isize) {
        // SAFETY: both DCs live for the call.
        unsafe {
            BitBlt(
                target_dc as HDC,
                0,
                0,
                self.width,
                self.height,
                self.hdc,
                0,
                0,
                SRCCOPY,
            );
        }
    }

    pub fn window_dc(window: isize) -> isize {
        // SAFETY: plain query; caller releases with release_dc.
        unsafe { GetDC(window as HWND) as isize }
    }

    pub fn release_dc(window: isize, dc: isize) {
        // SAFETY: paired with window_dc.
        unsafe {
            ReleaseDC(window as HWND, dc as HDC);
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: handles acquired in Canvas::new, released once here.
        unsafe {
            SelectObject(self.hdc, self.old_bitmap);
            DeleteObject(self.bitmap);
            DeleteDC(self.hdc);
        }
    }
}

/// Destroy an HICON obtained from SHGetFileInfoW.
pub fn destroy_icon(icon: isize) {
    if icon != 0 {
        // SAFETY: caller guarantees the handle came from the shell and
        // is destroyed exactly once.
        unsafe {
            DestroyIcon(icon as HICON);
        }
    }
}
