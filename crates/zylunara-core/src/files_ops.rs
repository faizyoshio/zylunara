//! Validation and error mapping for file operations (rename, create,
//! copy/move/delete).
//!
//! Everything here is pre-flight logic the UI can run before asking
//! Windows to do anything: is this name legal, what should a duplicate
//! be called, are these paths safe to hand to a shell file operation,
//! and how does a raw Win32 error code map to a message the user can
//! act on. Message keys follow the i18n naming scheme; the strings
//! themselves live with the other translations.

/// Why a proposed file/folder name is not usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    InvalidChar(char),
    Reserved,
    TrailingDotOrSpace,
    TooLong,
}

impl NameError {
    pub fn message_key(&self) -> &'static str {
        match self {
            NameError::Empty => "files.error.name.empty",
            NameError::InvalidChar(_) => "files.error.name.invalid_char",
            NameError::Reserved => "files.error.name.reserved",
            NameError::TrailingDotOrSpace => "files.error.name.trailing_dot_or_space",
            NameError::TooLong => "files.error.name.too_long",
        }
    }
}

/// Maximum length of one path component on Windows/NTFS, in characters.
pub const MAX_NAME_CHARS: usize = 255;

const RESERVED_STEMS: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn is_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    if RESERVED_STEMS.contains(&upper.as_str()) {
        return true;
    }
    // COM1..COM9 and LPT1..LPT9 (not COM0/LPT0, which Windows allows).
    let bytes = upper.as_bytes();
    bytes.len() == 4
        && (upper.starts_with("COM") || upper.starts_with("LPT"))
        && (b'1'..=b'9').contains(&bytes[3])
}

/// Validate a single file/folder name (one path component, no
/// separators) against Windows naming rules: no `<>:"/\|?*` or control
/// characters, no reserved device names (`CON`, `COM1`, ... with or
/// without extension), no trailing dot or space, at most 255 chars.
pub fn validate_file_name(name: &str) -> Result<(), NameError> {
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(NameError::TooLong);
    }
    for c in name.chars() {
        if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
            return Err(NameError::InvalidChar(c));
        }
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err(NameError::TrailingDotOrSpace);
    }
    // Reserved check applies to the stem before the first dot, so
    // "nul.txt" is as forbidden as "NUL". This also covers "." / ".."
    // via the trailing-dot rule above.
    let stem = name.split('.').next().unwrap_or(name);
    if is_reserved_stem(stem) {
        return Err(NameError::Reserved);
    }
    Ok(())
}

/// A name not already taken in `existing` (compared case-insensitively,
/// as Windows does). Returns `desired` unchanged when free; otherwise
/// appends ` (2)`, ` (3)`, ... before the extension:
/// `Folder Baru` -> `Folder Baru (2)`, `a.txt` -> `a (2).txt`.
/// A desired name already carrying a ` (n)` suffix continues counting
/// from there instead of stacking suffixes.
pub fn unique_name(existing: &[String], desired: &str) -> String {
    let taken = |candidate: &str| {
        existing
            .iter()
            .any(|name| name.to_lowercase() == candidate.to_lowercase())
    };
    if !taken(desired) {
        return desired.to_string();
    }
    let (stem, extension) = split_extension(desired);
    let (base, mut counter) = match parse_counter_suffix(stem) {
        Some((base, n)) => (base, n + 1),
        None => (stem, 2),
    };
    loop {
        let candidate = format!("{base} ({counter}){extension}");
        if !taken(&candidate) {
            return candidate;
        }
        counter += 1;
    }
}

/// Split at the last dot that is not the first character; the extension
/// keeps its dot. Dotfiles and extensionless names get an empty suffix.
fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (&name[..pos], &name[pos..]),
        _ => (name, ""),
    }
}

/// `"a (2)"` -> `("a", 2)`; anything else -> `None`.
fn parse_counter_suffix(stem: &str) -> Option<(&str, u64)> {
    let inner = stem.strip_suffix(')')?;
    let open = inner.rfind(" (")?;
    let digits = &inner[open + 2..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u64 = digits.parse().ok()?;
    Some((&inner[..open], n))
}

/// Why a batch of paths must not be handed to a file operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpPathError {
    EmptyList,
    EmptyPath,
    EmbeddedNul,
    NotAbsolute,
}

impl OpPathError {
    pub fn message_key(&self) -> &'static str {
        match self {
            OpPathError::EmptyList => "files.error.op.empty_list",
            OpPathError::EmptyPath => "files.error.op.empty_path",
            OpPathError::EmbeddedNul => "files.error.op.embedded_nul",
            OpPathError::NotAbsolute => "files.error.op.not_absolute",
        }
    }
}

/// True for fully-qualified Windows paths: `C:\...`, `C:/...`, and UNC
/// `\\server\share\...` (including `\\?\` extended paths). Drive-relative
/// (`C:folder`), rooted-only (`\folder`), and plain relative paths are
/// not absolute — shell file operations resolve those against an
/// unpredictable current directory, so they are rejected up front.
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && matches!(bytes[0], b'\\' | b'/') && matches!(bytes[1], b'\\' | b'/') {
        return true; // UNC or extended-length prefix
    }
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

/// Validate a batch of source/destination paths before an operation:
/// the list must be non-empty and every path non-empty, free of
/// embedded NUL characters, and absolute.
pub fn validate_op_paths(paths: &[String]) -> Result<(), OpPathError> {
    if paths.is_empty() {
        return Err(OpPathError::EmptyList);
    }
    for path in paths {
        if path.trim().is_empty() {
            return Err(OpPathError::EmptyPath);
        }
        if path.contains('\0') {
            return Err(OpPathError::EmbeddedNul);
        }
        if !is_absolute(path) {
            return Err(OpPathError::NotAbsolute);
        }
    }
    Ok(())
}

/// Encode paths as a double-NUL-terminated UTF-16 list, the shape
/// `SHFileOperation` and friends expect: each path followed by a NUL,
/// plus one final extra NUL. Callers should run
/// [`validate_op_paths`] first — an embedded NUL would silently
/// truncate the list as far as Windows is concerned.
pub fn double_nul_wide(paths: &[String]) -> Vec<u16> {
    let mut out = Vec::new();
    for path in paths {
        out.extend(path.encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// User-meaningful grouping of Win32 error codes from file operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    Locked,
    PermissionDenied,
    NotFound,
    DiskFull,
    PathTooLong,
    DriveNotReady,
    AlreadyExists,
    Unknown(u32),
}

impl ErrorCategory {
    pub fn message_key(&self) -> &'static str {
        match self {
            ErrorCategory::Locked => "files.error.locked",
            ErrorCategory::PermissionDenied => "files.error.permission_denied",
            ErrorCategory::NotFound => "files.error.not_found",
            ErrorCategory::DiskFull => "files.error.disk_full",
            ErrorCategory::PathTooLong => "files.error.path_too_long",
            ErrorCategory::DriveNotReady => "files.error.drive_not_ready",
            ErrorCategory::AlreadyExists => "files.error.already_exists",
            ErrorCategory::Unknown(_) => "files.error.unknown",
        }
    }
}

/// Map a Win32 error code (`GetLastError` / `SHFileOperation` result)
/// to its category. Unlisted codes keep their number in
/// [`ErrorCategory::Unknown`] so support reports stay precise.
pub fn categorize_win32(code: u32) -> ErrorCategory {
    match code {
        // ERROR_ACCESS_DENIED
        5 => ErrorCategory::PermissionDenied,
        // ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION
        32 | 33 => ErrorCategory::Locked,
        // ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND
        2 | 3 => ErrorCategory::NotFound,
        // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL
        112 | 39 => ErrorCategory::DiskFull,
        // ERROR_FILENAME_EXCED_RANGE
        206 => ErrorCategory::PathTooLong,
        // ERROR_NOT_READY
        21 => ErrorCategory::DriveNotReady,
        // ERROR_ALREADY_EXISTS, ERROR_FILE_EXISTS
        183 | 80 => ErrorCategory::AlreadyExists,
        other => ErrorCategory::Unknown(other),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn valid_names_pass() {
        for name in [
            "Dokumen",
            "laporan akhir (final).docx",
            "Foto-2026_12.jpg",
            ".gitignore",
            "COM10.txt", // only COM1-9 are reserved
            "console.log",
            "a.b.c",
        ] {
            assert_eq!(validate_file_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn invalid_names_report_specific_errors() {
        assert_eq!(validate_file_name(""), Err(NameError::Empty));
        assert_eq!(validate_file_name("a/b"), Err(NameError::InvalidChar('/')));
        assert_eq!(
            validate_file_name("a\\b"),
            Err(NameError::InvalidChar('\\'))
        );
        assert_eq!(
            validate_file_name("jam:12"),
            Err(NameError::InvalidChar(':'))
        );
        assert_eq!(
            validate_file_name("siapa?"),
            Err(NameError::InvalidChar('?'))
        );
        assert_eq!(
            validate_file_name("tab\tname"),
            Err(NameError::InvalidChar('\t'))
        );
        assert_eq!(
            validate_file_name("nama."),
            Err(NameError::TrailingDotOrSpace)
        );
        assert_eq!(
            validate_file_name("nama "),
            Err(NameError::TrailingDotOrSpace)
        );
        assert_eq!(validate_file_name("."), Err(NameError::TrailingDotOrSpace));
        assert_eq!(validate_file_name(".."), Err(NameError::TrailingDotOrSpace));
    }

    #[test]
    fn reserved_device_names_rejected_with_and_without_extension() {
        for name in [
            "CON", "con", "PRN.txt", "AUX", "nul.log", "COM1", "com9.txt", "LPT3",
        ] {
            assert_eq!(validate_file_name(name), Err(NameError::Reserved), "{name}");
        }
    }

    #[test]
    fn name_length_limit_is_255_chars() {
        assert_eq!(validate_file_name(&"a".repeat(255)), Ok(()));
        assert_eq!(
            validate_file_name(&"a".repeat(256)),
            Err(NameError::TooLong)
        );
        // Counted in chars, not bytes: 255 two-byte chars still fit.
        assert_eq!(validate_file_name(&"é".repeat(255)), Ok(()));
    }

    #[test]
    fn name_error_message_keys() {
        assert_eq!(NameError::Empty.message_key(), "files.error.name.empty");
        assert_eq!(
            NameError::InvalidChar('*').message_key(),
            "files.error.name.invalid_char"
        );
        assert_eq!(
            NameError::Reserved.message_key(),
            "files.error.name.reserved"
        );
        assert_eq!(
            NameError::TrailingDotOrSpace.message_key(),
            "files.error.name.trailing_dot_or_space"
        );
        assert_eq!(
            NameError::TooLong.message_key(),
            "files.error.name.too_long"
        );
    }

    #[test]
    fn unique_name_free_and_taken() {
        let existing = strings(&["Dokumen", "a.txt"]);
        assert_eq!(unique_name(&existing, "Foto"), "Foto");
        assert_eq!(unique_name(&[], "Folder Baru"), "Folder Baru");
        assert_eq!(unique_name(&existing, "Dokumen"), "Dokumen (2)");
        // Case-insensitive, as on Windows.
        assert_eq!(unique_name(&existing, "dokumen"), "dokumen (2)");
        assert_eq!(unique_name(&existing, "a.txt"), "a (2).txt");
    }

    #[test]
    fn unique_name_counts_past_existing_suffixes() {
        let existing = strings(&["Folder Baru", "Folder Baru (2)", "Folder Baru (3)"]);
        assert_eq!(unique_name(&existing, "Folder Baru"), "Folder Baru (4)");
        // Desired already suffixed: continue from its number.
        assert_eq!(unique_name(&existing, "Folder Baru (2)"), "Folder Baru (4)");
        let files = strings(&["a.txt", "a (2).txt"]);
        assert_eq!(unique_name(&files, "a.txt"), "a (3).txt");
    }

    #[test]
    fn unique_name_extension_edge_cases() {
        assert_eq!(
            unique_name(&strings(&[".gitignore"]), ".gitignore"),
            ".gitignore (2)"
        );
        assert_eq!(
            unique_name(&strings(&["archive.tar.gz"]), "archive.tar.gz"),
            "archive.tar (2).gz"
        );
        // Parenthesized text that is not a counter is left alone.
        assert_eq!(
            unique_name(&strings(&["foto (liburan).jpg"]), "foto (liburan).jpg"),
            "foto (liburan) (2).jpg"
        );
    }

    #[test]
    fn op_paths_validation() {
        assert_eq!(validate_op_paths(&[]), Err(OpPathError::EmptyList));
        assert_eq!(
            validate_op_paths(&strings(&[""])),
            Err(OpPathError::EmptyPath)
        );
        assert_eq!(
            validate_op_paths(&strings(&["C:\\a\0b"])),
            Err(OpPathError::EmbeddedNul)
        );
        assert_eq!(
            validate_op_paths(&strings(&["relative\\path"])),
            Err(OpPathError::NotAbsolute)
        );
        assert_eq!(
            validate_op_paths(&strings(&["C:folder"])),
            Err(OpPathError::NotAbsolute)
        );
        assert_eq!(
            validate_op_paths(&strings(&["\\folder"])),
            Err(OpPathError::NotAbsolute)
        );
        assert_eq!(
            validate_op_paths(&strings(&[
                "C:\\Users\\a.txt",
                "D:/Data/b.txt",
                "\\\\srv\\share\\c.txt",
            ])),
            Ok(())
        );
        // One bad path fails the batch.
        assert_eq!(
            validate_op_paths(&strings(&["C:\\ok.txt", "nope"])),
            Err(OpPathError::NotAbsolute)
        );
    }

    #[test]
    fn double_nul_encoding() {
        assert_eq!(
            double_nul_wide(&strings(&["C:\\a", "D:\\b"])),
            vec![
                b'C' as u16,
                b':' as u16,
                b'\\' as u16,
                b'a' as u16,
                0,
                b'D' as u16,
                b':' as u16,
                b'\\' as u16,
                b'b' as u16,
                0,
                0,
            ]
        );
        assert_eq!(double_nul_wide(&strings(&["x"])), vec![b'x' as u16, 0, 0]);
        assert_eq!(double_nul_wide(&[]), vec![0]);
        // Non-BMP characters encode as surrogate pairs.
        let wide = double_nul_wide(&strings(&["\u{1F600}"]));
        assert_eq!(wide, vec![0xD83D, 0xDE00, 0, 0]);
    }

    #[test]
    fn win32_error_categories() {
        assert_eq!(categorize_win32(5), ErrorCategory::PermissionDenied);
        assert_eq!(categorize_win32(32), ErrorCategory::Locked);
        assert_eq!(categorize_win32(33), ErrorCategory::Locked);
        assert_eq!(categorize_win32(2), ErrorCategory::NotFound);
        assert_eq!(categorize_win32(3), ErrorCategory::NotFound);
        assert_eq!(categorize_win32(112), ErrorCategory::DiskFull);
        assert_eq!(categorize_win32(206), ErrorCategory::PathTooLong);
        assert_eq!(categorize_win32(21), ErrorCategory::DriveNotReady);
        assert_eq!(categorize_win32(183), ErrorCategory::AlreadyExists);
        assert_eq!(categorize_win32(80), ErrorCategory::AlreadyExists);
        assert_eq!(categorize_win32(9999), ErrorCategory::Unknown(9999));
        assert_eq!(categorize_win32(0), ErrorCategory::Unknown(0));
    }

    #[test]
    fn error_category_message_keys() {
        assert_eq!(ErrorCategory::Locked.message_key(), "files.error.locked");
        assert_eq!(
            ErrorCategory::PermissionDenied.message_key(),
            "files.error.permission_denied"
        );
        assert_eq!(
            ErrorCategory::NotFound.message_key(),
            "files.error.not_found"
        );
        assert_eq!(
            ErrorCategory::DiskFull.message_key(),
            "files.error.disk_full"
        );
        assert_eq!(
            ErrorCategory::PathTooLong.message_key(),
            "files.error.path_too_long"
        );
        assert_eq!(
            ErrorCategory::DriveNotReady.message_key(),
            "files.error.drive_not_ready"
        );
        assert_eq!(
            ErrorCategory::AlreadyExists.message_key(),
            "files.error.already_exists"
        );
        assert_eq!(
            ErrorCategory::Unknown(1).message_key(),
            "files.error.unknown"
        );
    }
}
