//! Preview support: classify a file by name, sniff/decode text, and
//! read image dimensions from headers.
//!
//! All header parsing is bounds-checked and total: any truncated or
//! corrupt input returns `None`, never a panic, because these bytes
//! come from arbitrary files on disk.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviewKind {
    Text,
    Image,
    Audio,
    Video,
    Archive,
    Pdf,
    Other,
}

fn extension_lower(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    match base.rfind('.') {
        Some(pos) if pos > 0 && pos + 1 < base.len() => base[pos + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// Classify by file name/extension for choosing a preview renderer.
/// A few extensionless well-known text files (`README`, `Makefile`,
/// `.gitignore`, ...) count as text.
pub fn classify(name: &str) -> PreviewKind {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    let lower = base.to_lowercase();
    if matches!(
        lower.as_str(),
        "readme" | "license" | "licence" | "makefile" | "dockerfile" | ".gitignore" | ".env"
    ) {
        return PreviewKind::Text;
    }
    match extension_lower(base).as_str() {
        "txt" | "md" | "markdown" | "log" | "json" | "jsonl" | "toml" | "yaml" | "yml" | "xml"
        | "csv" | "tsv" | "ini" | "cfg" | "conf" | "rs" | "py" | "js" | "ts" | "jsx" | "tsx"
        | "html" | "htm" | "css" | "scss" | "sh" | "bat" | "ps1" | "c" | "h" | "cpp" | "hpp"
        | "java" | "go" | "rb" | "php" | "sql" | "env" => PreviewKind::Text,
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "avif" | "tif"
        | "tiff" | "heic" | "heif" => PreviewKind::Image,
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "opus" | "wma" | "aif"
        | "aiff" | "mid" | "midi" => PreviewKind::Audio,
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv" | "m4v" | "mpg" | "mpeg" | "3gp" => {
            PreviewKind::Video
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "bz2" | "xz" | "zst" | "iso" | "cab" | "dmg"
        | "jar" => PreviewKind::Archive,
        "pdf" => PreviewKind::Pdf,
        _ => PreviewKind::Other,
    }
}

/// Heuristic binary sniff: a NUL byte within the first 8192 bytes.
/// (UTF-16 text trips this too — check for a BOM via
/// [`decode_text_preview`] before rejecting a file as binary.)
pub fn looks_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8192).any(|byte| *byte == 0)
}

/// Decode bytes for a text preview. UTF-16LE/BE with BOM and UTF-8
/// with or without BOM are supported; invalid sequences become U+FFFD
/// rather than failing, and a trailing half of a UTF-16 code unit is
/// dropped. The caller decides how many bytes to pass in.
pub fn decode_text_preview(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, true);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, false);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], little_endian: bool) -> String {
    let units = bytes.chunks_exact(2).map(|pair| {
        if little_endian {
            u16::from_le_bytes([pair[0], pair[1]])
        } else {
            u16::from_be_bytes([pair[0], pair[1]])
        }
    });
    char::decode_utf16(units)
        .map(|result| result.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

fn u16_be(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_be_bytes([slice[0], slice[1]]))
}

fn u16_le(bytes: &[u8], at: usize) -> Option<u16> {
    let slice = bytes.get(at..at + 2)?;
    Some(u16::from_le_bytes([slice[0], slice[1]]))
}

fn u32_be(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn u32_le(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn nonzero(width: u32, height: u32, format: &'static str) -> Option<(u32, u32, &'static str)> {
    if width == 0 || height == 0 {
        None
    } else {
        Some((width, height, format))
    }
}

/// Image dimensions and format name from the file header alone:
/// PNG, JPEG, GIF, BMP, and WebP (lossy/lossless/extended). Returns
/// `None` for other formats and for truncated or corrupt headers.
pub fn image_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    png_dimensions(bytes)
        .or_else(|| jpeg_dimensions(bytes))
        .or_else(|| gif_dimensions(bytes))
        .or_else(|| bmp_dimensions(bytes))
        .or_else(|| webp_dimensions(bytes))
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if !bytes.starts_with(&SIGNATURE) {
        return None;
    }
    // First chunk must be IHDR; width/height are its first two fields.
    if bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    nonzero(u32_be(bytes, 16)?, u32_be(bytes, 20)?, "PNG")
}

fn gif_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if !bytes.starts_with(b"GIF87a") && !bytes.starts_with(b"GIF89a") {
        return None;
    }
    nonzero(u16_le(bytes, 6)? as u32, u16_le(bytes, 8)? as u32, "GIF")
}

fn bmp_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if !bytes.starts_with(b"BM") {
        return None;
    }
    let dib_size = u32_le(bytes, 14)?;
    if dib_size == 12 {
        // BITMAPCOREHEADER: 16-bit dimensions.
        return nonzero(u16_le(bytes, 18)? as u32, u16_le(bytes, 20)? as u32, "BMP");
    }
    if dib_size < 40 {
        return None;
    }
    // BITMAPINFOHEADER and later: signed dimensions; negative height
    // means top-down row order, not a negative size.
    let width = u32_le(bytes, 18)? as i32;
    let height = u32_le(bytes, 22)? as i32;
    if width <= 0 {
        return None;
    }
    let height = (height as i64).unsigned_abs() as u32;
    nonzero(width as u32, height, "BMP")
}

fn jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if !bytes.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut pos = 2usize;
    loop {
        // Each segment starts with 0xFF (possibly repeated as padding)
        // followed by a non-zero marker byte.
        if *bytes.get(pos)? != 0xFF {
            return None;
        }
        while *bytes.get(pos)? == 0xFF {
            pos += 1;
        }
        let marker = *bytes.get(pos)?;
        pos += 1;
        match marker {
            // Standalone markers carry no length: SOI, EOI, TEM, RSTn.
            0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7 => {
                if marker == 0xD9 {
                    return None; // EOI before any frame header
                }
            }
            // Start of scan: compressed data follows; no SOF seen.
            0xDA => return None,
            _ => {
                let length = u16_be(bytes, pos)? as usize;
                if length < 2 {
                    return None;
                }
                // SOF0..SOF15 except DHT (C4), JPG (C8), DAC (CC).
                if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
                    // Segment data: precision(1), height(2), width(2).
                    let height = u16_be(bytes, pos + 3)? as u32;
                    let width = u16_be(bytes, pos + 5)? as u32;
                    return nonzero(width, height, "JPEG");
                }
                pos = pos.checked_add(length)?;
            }
        }
    }
}

fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32, &'static str)> {
    if bytes.get(0..4)? != b"RIFF" || bytes.get(8..12)? != b"WEBP" {
        return None;
    }
    match bytes.get(12..16)? {
        b"VP8 " => {
            // Lossy: 3-byte frame tag, 3-byte start code, then 14-bit
            // dimensions with 2 scale bits above each.
            if bytes.get(23..26)? != [0x9D, 0x01, 0x2A] {
                return None;
            }
            let width = (u16_le(bytes, 26)? & 0x3FFF) as u32;
            let height = (u16_le(bytes, 28)? & 0x3FFF) as u32;
            nonzero(width, height, "WebP")
        }
        b"VP8L" => {
            // Lossless: 0x2F signature, then (width-1) and (height-1)
            // as consecutive 14-bit little-endian fields.
            if *bytes.get(20)? != 0x2F {
                return None;
            }
            let packed = u32_le(bytes, 21)?;
            let width = (packed & 0x3FFF) + 1;
            let height = ((packed >> 14) & 0x3FFF) + 1;
            nonzero(width, height, "WebP")
        }
        b"VP8X" => {
            // Extended: canvas (width-1) and (height-1) as 24-bit LE
            // after flags/reserved bytes.
            let width = u24_le(bytes, 24)? + 1;
            let height = u24_le(bytes, 27)? + 1;
            nonzero(width, height, "WebP")
        }
        _ => None,
    }
}

fn u24_le(bytes: &[u8], at: usize) -> Option<u32> {
    let slice = bytes.get(at..at + 3)?;
    Some(slice[0] as u32 | (slice[1] as u32) << 8 | (slice[2] as u32) << 16)
}

/// Whether the shell may be asked for a real thumbnail. Directories,
/// reparse points, and cloud placeholders are excluded so painting a
/// folder can never follow a link or recall an offline file.
pub fn thumbnail_eligible(name: &str, is_dir: bool, reparse: bool, placeholder: bool) -> bool {
    !is_dir && !reparse && !placeholder && classify(name) == PreviewKind::Image
}

/// Cache identity for a thumbnail: normalized path plus the metadata
/// that changes when the image is replaced.
pub fn thumbnail_cache_key(path: &str, modified_unix: i64, size: u64) -> String {
    format!(
        "{}|{}|{}",
        path.replace('/', "\\").to_lowercase(),
        modified_unix,
        size
    )
}

/// Largest size with the source aspect ratio that fits in the box.
/// Invalid dimensions collapse to zero instead of producing NaN layout.
pub fn aspect_fit(src_width: u32, src_height: u32, box_width: f32, box_height: f32) -> (f32, f32) {
    if src_width == 0
        || src_height == 0
        || !box_width.is_finite()
        || !box_height.is_finite()
        || box_width <= 0.0
        || box_height <= 0.0
    {
        return (0.0, 0.0);
    }
    let scale = (box_width / src_width as f32).min(box_height / src_height as f32);
    (
        (src_width as f32 * scale).max(1.0),
        (src_height as f32 * scale).max(1.0),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropDecision {
    Copy,
    Move,
    Reject,
}

/// Safe drop semantics: copy by default, Shift requests move, Ctrl
/// forces copy, Alt (link) is rejected because Zylunara does not
/// create links implicitly. A move into the source folder, a folder
/// into its own subtree, or any reparse-point source is rejected.
pub fn drop_decision(
    ctrl: bool,
    shift: bool,
    alt: bool,
    same_folder: bool,
    into_own_subtree: bool,
    reparse: bool,
) -> DropDecision {
    if alt || into_own_subtree || reparse {
        return DropDecision::Reject;
    }
    if shift && !ctrl {
        if same_folder {
            DropDecision::Reject
        } else {
            DropDecision::Move
        }
    } else {
        DropDecision::Copy
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_by_extension_case_insensitive() {
        assert_eq!(classify("catatan.txt"), PreviewKind::Text);
        assert_eq!(classify("README.md"), PreviewKind::Text);
        assert_eq!(classify("Foto.JPG"), PreviewKind::Image);
        assert_eq!(classify("lagu.flac"), PreviewKind::Audio);
        assert_eq!(classify("video.mkv"), PreviewKind::Video);
        assert_eq!(classify("arsip.zip"), PreviewKind::Archive);
        assert_eq!(classify("dokumen.PDF"), PreviewKind::Pdf);
        assert_eq!(classify("program.exe"), PreviewKind::Other);
        assert_eq!(classify("tanpa-ekstensi"), PreviewKind::Other);
        assert_eq!(classify("C:\\Users\\a\\foto.png"), PreviewKind::Image);
    }

    #[test]
    fn classify_extensionless_text_files() {
        assert_eq!(classify("README"), PreviewKind::Text);
        assert_eq!(classify("Makefile"), PreviewKind::Text);
        assert_eq!(classify(".gitignore"), PreviewKind::Text);
        assert_eq!(classify(".env"), PreviewKind::Text);
    }

    #[test]
    fn binary_sniff_window() {
        assert!(!looks_binary(b"teks biasa\nbaris kedua"));
        assert!(!looks_binary(b""));
        assert!(looks_binary(b"abc\0def"));
        // NUL beyond the 8192-byte window does not count.
        let mut data = vec![b'a'; 8192];
        data.push(0);
        assert!(!looks_binary(&data));
        data[8191] = 0;
        assert!(looks_binary(&data));
    }

    #[test]
    fn decode_utf8_with_and_without_bom() {
        assert_eq!(decode_text_preview("halo dunia".as_bytes()), "halo dunia");
        assert_eq!(
            decode_text_preview(&[0xEF, 0xBB, 0xBF, b'h', b'a', b'i']),
            "hai"
        );
        // Invalid UTF-8 becomes replacement chars, not an error.
        assert_eq!(decode_text_preview(&[b'a', 0xFF, b'b']), "a\u{FFFD}b");
        assert_eq!(decode_text_preview(&[]), "");
    }

    #[test]
    fn decode_utf16_both_endians() {
        // "Hai" + emoji (surrogate pair) in UTF-16LE with BOM.
        let mut le = vec![0xFF, 0xFE];
        for unit in "Hai \u{1F600}".encode_utf16() {
            le.extend(unit.to_le_bytes());
        }
        assert_eq!(decode_text_preview(&le), "Hai \u{1F600}");
        let mut be = vec![0xFE, 0xFF];
        for unit in "Hai".encode_utf16() {
            be.extend(unit.to_be_bytes());
        }
        assert_eq!(decode_text_preview(&be), "Hai");
        // Odd trailing byte is dropped, lone surrogate replaced.
        let mut odd = vec![0xFF, 0xFE, b'A', 0, 0x3D, 0xD8, b'X'];
        assert_eq!(decode_text_preview(&odd), "A\u{FFFD}");
        odd.truncate(2);
        assert_eq!(decode_text_preview(&odd), "");
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut data = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        data.extend(13u32.to_be_bytes()); // IHDR length
        data.extend(b"IHDR");
        data.extend(width.to_be_bytes());
        data.extend(height.to_be_bytes());
        data.extend([8, 6, 0, 0, 0]); // depth, color type, ...
        data
    }

    #[test]
    fn png_dimensions_parsed() {
        assert_eq!(
            image_dimensions(&png_header(1920, 1080)),
            Some((1920, 1080, "PNG"))
        );
        assert_eq!(image_dimensions(&png_header(0, 1080)), None);
        let mut corrupt = png_header(10, 10);
        corrupt[12] = b'X'; // not IHDR
        assert_eq!(image_dimensions(&corrupt), None);
    }

    #[test]
    fn gif_dimensions_parsed() {
        let mut data = b"GIF89a".to_vec();
        data.extend(320u16.to_le_bytes());
        data.extend(240u16.to_le_bytes());
        assert_eq!(image_dimensions(&data), Some((320, 240, "GIF")));
        assert_eq!(image_dimensions(b"GIF89a"), None);
    }

    #[test]
    fn bmp_dimensions_info_and_core_and_top_down() {
        let mut info = vec![0u8; 54];
        info[0] = b'B';
        info[1] = b'M';
        info[14..18].copy_from_slice(&40u32.to_le_bytes());
        info[18..22].copy_from_slice(&800i32.to_le_bytes());
        info[22..26].copy_from_slice(&(-600i32).to_le_bytes()); // top-down
        assert_eq!(image_dimensions(&info), Some((800, 600, "BMP")));

        let mut core = vec![0u8; 26];
        core[0] = b'B';
        core[1] = b'M';
        core[14..18].copy_from_slice(&12u32.to_le_bytes());
        core[18..20].copy_from_slice(&64u16.to_le_bytes());
        core[20..22].copy_from_slice(&48u16.to_le_bytes());
        assert_eq!(image_dimensions(&core), Some((64, 48, "BMP")));

        assert_eq!(image_dimensions(b"BM"), None);
        assert_eq!(image_dimensions(b"ZZ...."), None);
    }

    fn jpeg_with_sof(marker: u8, width: u16, height: u16) -> Vec<u8> {
        let mut data = vec![0xFF, 0xD8]; // SOI
                                         // APP0 segment (length 16 including its own 2 bytes).
        data.extend([0xFF, 0xE0, 0x00, 0x10]);
        data.extend(b"JFIF\0");
        data.extend([0u8; 9]);
        // SOF segment: length 17, precision 8, height, width, 3 components.
        data.extend([0xFF, marker, 0x00, 0x11, 8]);
        data.extend(height.to_be_bytes());
        data.extend(width.to_be_bytes());
        data.extend([3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        data
    }

    #[test]
    fn jpeg_dimensions_from_sof() {
        assert_eq!(
            image_dimensions(&jpeg_with_sof(0xC0, 4032, 3024)),
            Some((4032, 3024, "JPEG"))
        );
        // Progressive JPEG (SOF2) works too.
        assert_eq!(
            image_dimensions(&jpeg_with_sof(0xC2, 640, 480)),
            Some((640, 480, "JPEG"))
        );
    }

    #[test]
    fn jpeg_corrupt_inputs_return_none() {
        assert_eq!(image_dimensions(&[0xFF, 0xD8]), None);
        assert_eq!(image_dimensions(&[0xFF, 0xD8, 0xFF, 0xD9]), None); // EOI
                                                                       // SOS before any SOF.
        assert_eq!(
            image_dimensions(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x08, 1, 2]),
            None
        );
        // Segment length running past the buffer.
        assert_eq!(
            image_dimensions(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF, 1, 2]),
            None
        );
        // Garbage where a marker should be.
        assert_eq!(image_dimensions(&[0xFF, 0xD8, 0x12, 0x34]), None);
    }

    fn webp_header(chunk: &[u8; 4]) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend(b"RIFF");
        data.extend(0u32.to_le_bytes()); // file size, not checked
        data.extend(b"WEBP");
        data.extend(chunk);
        data.extend(0u32.to_le_bytes()); // chunk size, not checked
        data
    }

    #[test]
    fn webp_all_three_variants() {
        // Lossy VP8: frame tag + start code + masked 14-bit dims.
        let mut lossy = webp_header(b"VP8 ");
        lossy.extend([0, 0, 0]); // frame tag
        lossy.extend([0x9D, 0x01, 0x2A]);
        lossy.extend((640u16 | (1 << 14)).to_le_bytes()); // scale bits set
        lossy.extend(480u16.to_le_bytes());
        assert_eq!(image_dimensions(&lossy), Some((640, 480, "WebP")));

        // Lossless VP8L: 0x2F + packed 14-bit (dim-1) fields.
        let mut lossless = webp_header(b"VP8L");
        lossless.push(0x2F);
        let packed: u32 = 299 | (199 << 14); // 300x200
        lossless.extend(packed.to_le_bytes());
        assert_eq!(image_dimensions(&lossless), Some((300, 200, "WebP")));

        // Extended VP8X: flags/reserved + 24-bit (dim-1) fields.
        let mut extended = webp_header(b"VP8X");
        extended.extend([0, 0, 0, 0]); // flags + reserved
        extended.extend([799u32.to_le_bytes()[0], 799u32.to_le_bytes()[1], 0]);
        extended.extend([599u32.to_le_bytes()[0], 599u32.to_le_bytes()[1], 0]);
        assert_eq!(image_dimensions(&extended), Some((800, 600, "WebP")));
    }

    #[test]
    fn truncated_and_random_inputs_never_panic() {
        let samples = [
            png_header(100, 50),
            jpeg_with_sof(0xC0, 100, 50),
            webp_header(b"VP8L"),
        ];
        for sample in &samples {
            for end in 0..sample.len() {
                let _ = image_dimensions(&sample[..end]);
                let _ = decode_text_preview(&sample[..end]);
                let _ = looks_binary(&sample[..end]);
            }
        }
        assert_eq!(image_dimensions(&[]), None);
        assert_eq!(image_dimensions(b"definitely not an image"), None);
        // Deterministic pseudo-random bytes.
        let mut state = 0x1234_5678u32;
        let noise: Vec<u8> = (0..512)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        let _ = image_dimensions(&noise);
    }
}

#[cfg(test)]
mod thumbnail_policy_tests {
    use super::*;

    #[test]
    fn thumbnail_policy_excludes_links_and_placeholders() {
        assert!(thumbnail_eligible("foto.png", false, false, false));
        assert!(!thumbnail_eligible("foto.png", true, false, false));
        assert!(!thumbnail_eligible("foto.png", false, true, false));
        assert!(!thumbnail_eligible("foto.png", false, false, true));
        assert!(!thumbnail_eligible("lagu.mp3", false, false, false));
        assert_ne!(
            thumbnail_cache_key("C:/A/Foto.PNG", 1, 2),
            thumbnail_cache_key("C:/A/Foto.PNG", 2, 2)
        );
    }

    #[test]
    fn aspect_fit_preserves_ratio_and_rejects_invalid() {
        assert_eq!(aspect_fit(400, 200, 100.0, 100.0), (100.0, 50.0));
        assert_eq!(aspect_fit(200, 400, 100.0, 100.0), (50.0, 100.0));
        assert_eq!(aspect_fit(0, 400, 100.0, 100.0), (0.0, 0.0));
        assert_eq!(aspect_fit(200, 400, f32::NAN, 100.0), (0.0, 0.0));
    }

    #[test]
    fn drop_decision_is_copy_first_and_rejects_unsafe_moves() {
        assert_eq!(
            drop_decision(false, false, false, false, false, false),
            DropDecision::Copy
        );
        assert_eq!(
            drop_decision(false, true, false, false, false, false),
            DropDecision::Move
        );
        assert_eq!(
            drop_decision(true, true, false, false, false, false),
            DropDecision::Copy
        );
        assert_eq!(
            drop_decision(false, true, false, true, false, false),
            DropDecision::Reject
        );
        assert_eq!(
            drop_decision(false, false, true, false, false, false),
            DropDecision::Reject
        );
        assert_eq!(
            drop_decision(false, false, false, false, true, false),
            DropDecision::Reject
        );
        assert_eq!(
            drop_decision(false, false, false, false, false, true),
            DropDecision::Reject
        );
    }
}
