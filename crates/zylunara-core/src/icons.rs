//! Real-icon policy (Phase 10): which pixel size to extract for a
//! logical tile at a DPI scale, and bounded cache eviction. The
//! host extracts via the shell; core decides sizes/keys so the
//! policy is unit-testable.
//!
//! 0.20.0 adds alpha-trim + aspect-fit geometry: many shell icons
//! carry transparent padding, so the host can trim to the opaque
//! bounds and fit those bounds into a tile without distorting
//! non-square artwork.

use crate::geometry::Rect;

/// Icon extraction size buckets (pixels). Shell icons are
/// typically available at these sizes; extracting larger than
/// needed wastes memory, smaller looks soft when magnified.
pub const ICON_SIZE_BUCKETS: [u32; 6] = [16, 32, 48, 64, 96, 128];

/// Smallest bucket covering `logical_size * scale`, capped at the
/// largest bucket. Non-finite/zero input falls back to 32.
pub fn icon_bucket(logical_size: f32, scale: f32) -> u32 {
    if !logical_size.is_finite() || !scale.is_finite() || logical_size <= 0.0 || scale <= 0.0 {
        return 32;
    }
    let needed = (logical_size * scale).ceil() as u32;
    for bucket in ICON_SIZE_BUCKETS {
        if needed <= bucket {
            return bucket;
        }
    }
    128
}

/// Cache key: normalized path (lowercase, forward slashes) + size
/// bucket. Paths are cache identity only, never executed from here.
pub fn icon_cache_key(path: &str, bucket: u32) -> String {
    let normalized: String = path
        .chars()
        .map(|c| if c == '/' { '\\' } else { c })
        .collect::<String>()
        .to_ascii_lowercase();
    format!("{normalized}@{bucket}")
}

/// Bounded insertion-order eviction: given current keys in
/// insertion order and a capacity, which keys to evict before
/// inserting a new one. Existing key = no eviction.
pub fn eviction_plan<'a>(
    keys_in_order: &[&'a str],
    capacity: usize,
    new_key: &str,
) -> Vec<&'a str> {
    if capacity == 0 || keys_in_order.contains(&new_key) {
        return Vec::new();
    }
    let overflow = (keys_in_order.len() + 1).saturating_sub(capacity);
    keys_in_order.iter().take(overflow).copied().collect()
}

/// Opaque-pixel bounding box inside an icon bitmap, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlphaBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Bounding box of pixels whose alpha exceeds `threshold`
/// (row-major, one alpha byte per pixel, `width * height`
/// bytes). `None` when the buffer is too short, a dimension is
/// zero, or every pixel is at/below the threshold (fully
/// transparent icon: nothing to trim to).
pub fn alpha_bounds(alpha: &[u8], width: u32, height: u32, threshold: u8) -> Option<AlphaBounds> {
    if width == 0 || height == 0 {
        return None;
    }
    let expected = (width as usize).checked_mul(height as usize)?;
    if alpha.len() < expected {
        return None;
    }
    let (mut min_x, mut min_y) = (width, height);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut found = false;
    for y in 0..height {
        let row = (y as usize) * (width as usize);
        for x in 0..width {
            if alpha[row + x as usize] > threshold {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    found.then(|| AlphaBounds {
        x: min_x,
        y: min_y,
        width: max_x - min_x + 1,
        height: max_y - min_y + 1,
    })
}

/// Largest rect with the source's aspect ratio that fits inside
/// `dest`, centered in `dest`. Used to draw an alpha-trimmed
/// icon into a square tile without stretching it. Invalid
/// source/dest geometry falls back to `dest` unchanged.
pub fn aspect_fit_rect(src_width: f32, src_height: f32, dest: Rect) -> Rect {
    if !src_width.is_finite()
        || !src_height.is_finite()
        || src_width <= 0.0
        || src_height <= 0.0
        || !dest.width.is_finite()
        || !dest.height.is_finite()
        || dest.width <= 0.0
        || dest.height <= 0.0
    {
        return dest;
    }
    let scale = (dest.width / src_width).min(dest.height / src_height);
    let width = src_width * scale;
    let height = src_height * scale;
    Rect::new(
        dest.x + (dest.width - width) / 2.0,
        dest.y + (dest.height - height) / 2.0,
        width,
        height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_cover_dpi_sizes() {
        assert_eq!(icon_bucket(30.0, 1.0), 32);
        assert_eq!(icon_bucket(48.0, 1.0), 48);
        assert_eq!(icon_bucket(72.0, 1.0), 96);
        assert_eq!(icon_bucket(72.0, 2.0), 128);
        assert_eq!(icon_bucket(16.0, 1.0), 16);
        assert_eq!(icon_bucket(0.0, 1.0), 32);
        assert_eq!(icon_bucket(f32::NAN, 1.0), 32);
        assert_eq!(icon_bucket(48.0, 1.5), 96);
    }

    #[test]
    fn cache_key_normalizes() {
        assert_eq!(
            icon_cache_key(r"C:/Windows/Explorer.EXE", 64),
            r"c:\windows\explorer.exe@64"
        );
    }

    #[test]
    fn alpha_bounds_trims_transparent_padding() {
        // 4x3 icon, opaque 2x1 block at (1, 1)..=(2, 1).
        let mut alpha = vec![0u8; 12];
        alpha[4 + 1] = 255;
        alpha[4 + 2] = 128;
        assert_eq!(
            alpha_bounds(&alpha, 4, 3, 0),
            Some(AlphaBounds {
                x: 1,
                y: 1,
                width: 2,
                height: 1
            })
        );
        // Threshold above the faint pixel trims it away too.
        assert_eq!(
            alpha_bounds(&alpha, 4, 3, 200),
            Some(AlphaBounds {
                x: 1,
                y: 1,
                width: 1,
                height: 1
            })
        );
        // Fully transparent / short buffer / zero size: None.
        assert_eq!(alpha_bounds(&[0; 12], 4, 3, 0), None);
        assert_eq!(alpha_bounds(&alpha[..5], 4, 3, 0), None);
        assert_eq!(alpha_bounds(&alpha, 0, 3, 0), None);
        assert_eq!(alpha_bounds(&[], 0, 0, 0), None);
        // Full-bleed icon trims to itself.
        assert_eq!(
            alpha_bounds(&[255; 6], 3, 2, 0),
            Some(AlphaBounds {
                x: 0,
                y: 0,
                width: 3,
                height: 2
            })
        );
    }

    #[test]
    fn aspect_fit_centers_without_stretching() {
        let tile = Rect::new(10.0, 20.0, 48.0, 48.0);
        // Wide source: full width, centered vertically.
        assert_eq!(
            aspect_fit_rect(96.0, 48.0, tile),
            Rect::new(10.0, 32.0, 48.0, 24.0)
        );
        // Tall source: full height, centered horizontally.
        assert_eq!(
            aspect_fit_rect(24.0, 96.0, tile),
            Rect::new(28.0, 20.0, 12.0, 48.0)
        );
        // Square source fills the tile.
        assert_eq!(aspect_fit_rect(32.0, 32.0, tile), tile);
        // Invalid geometry falls back to dest.
        assert_eq!(aspect_fit_rect(0.0, 32.0, tile), tile);
        assert_eq!(aspect_fit_rect(f32::NAN, 32.0, tile), tile);
    }

    #[test]
    fn eviction_is_oldest_first() {
        assert!(eviction_plan(&["a", "b"], 4, "c").is_empty());
        assert_eq!(eviction_plan(&["a", "b", "c"], 3, "d"), ["a"]);
        assert!(eviction_plan(&["a", "b"], 2, "a").is_empty());
        assert_eq!(eviction_plan(&["a", "b", "c"], 2, "d"), ["a", "b"]);
    }
}
