//! Real-icon policy (Phase 10): which pixel size to extract for a
//! logical tile at a DPI scale, and bounded cache eviction. The
//! host extracts via the shell; core decides sizes/keys so the
//! policy is unit-testable.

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
    fn eviction_is_oldest_first() {
        assert!(eviction_plan(&["a", "b"], 4, "c").is_empty());
        assert_eq!(eviction_plan(&["a", "b", "c"], 3, "d"), ["a"]);
        assert!(eviction_plan(&["a", "b"], 2, "a").is_empty());
        assert_eq!(eviction_plan(&["a", "b", "c"], 2, "d"), ["a", "b"]);
    }
}
