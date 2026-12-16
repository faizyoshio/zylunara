//! File-entry model plus sorting, filtering, and display formatting for
//! the file manager.
//!
//! Pure data and string logic only: the Windows layer fills [`FileEntry`]
//! from directory enumeration, and everything here (ordering, search
//! filtering, size/date text) stays testable without touching a disk.
//! Formatting takes a plain `indonesian: bool` so this module has no
//! dependency on the i18n module; callers map their locale onto it.

use std::cmp::Ordering;

/// One row in a folder listing. Timestamps are Unix seconds (UTC);
/// `0` means "unknown" and formats as `-`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_unix: i64,
    pub created_unix: i64,
    pub hidden: bool,
    pub system: bool,
    pub readonly: bool,
    /// Symlink / junction / other reparse point.
    pub reparse: bool,
    /// Cloud placeholder (not fully materialized locally).
    pub placeholder: bool,
}

impl FileEntry {
    /// Entry with zeroed size/timestamps and no attribute flags; the
    /// platform layer overwrites the fields it knows.
    pub fn new(name: impl Into<String>, path: impl Into<String>, is_dir: bool) -> Self {
        FileEntry {
            name: name.into(),
            path: path.into(),
            is_dir,
            size: 0,
            modified_unix: 0,
            created_unix: 0,
            hidden: false,
            system: false,
            readonly: false,
            reparse: false,
            placeholder: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Kind,
}

/// Case-insensitive "natural" ordering: runs of ASCII digits compare by
/// numeric value, so `file2` sorts before `file10`. Numerically equal
/// runs with different zero padding (`file01` vs `file1`) tie-break on
/// the shorter padding, but only after the rest of the name compares
/// equal, so padding never outweighs a later real difference.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a: Vec<char> = a.chars().flat_map(|c| c.to_lowercase()).collect();
    let b: Vec<char> = b.chars().flat_map(|c| c.to_lowercase()).collect();
    let (mut i, mut j) = (0usize, 0usize);
    let mut padding_tiebreak = Ordering::Equal;
    while i < a.len() && j < b.len() {
        if a[i].is_ascii_digit() && b[j].is_ascii_digit() {
            let start_a = i;
            while i < a.len() && a[i].is_ascii_digit() {
                i += 1;
            }
            let start_b = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            // Compare by value: strip leading zeros, then longer wins,
            // then lexicographic on equal-length digit strings.
            let run_a = &a[start_a..i];
            let run_b = &b[start_b..j];
            let sig_a: &[char] = {
                let zeros = run_a.iter().take_while(|c| **c == '0').count();
                &run_a[zeros..]
            };
            let sig_b: &[char] = {
                let zeros = run_b.iter().take_while(|c| **c == '0').count();
                &run_b[zeros..]
            };
            match sig_a.len().cmp(&sig_b.len()).then_with(|| sig_a.cmp(sig_b)) {
                Ordering::Equal => {
                    if padding_tiebreak == Ordering::Equal {
                        padding_tiebreak = run_a.len().cmp(&run_b.len());
                    }
                }
                other => return other,
            }
        } else {
            match a[i].cmp(&b[j]) {
                Ordering::Equal => {
                    i += 1;
                    j += 1;
                }
                other => return other,
            }
        }
    }
    // Shorter remainder first; padding only breaks a full tie.
    match (a.len() - i).cmp(&(b.len() - j)) {
        Ordering::Equal => padding_tiebreak,
        other => other,
    }
}

/// Sort in place, ascending by `key`, ties broken by natural name order.
/// With `dirs_first`, folders group before files regardless of key
/// (ordering still applies inside each group). The sort is stable.
pub fn sort_entries(entries: &mut [FileEntry], key: SortKey, dirs_first: bool) {
    entries.sort_by(|a, b| {
        if dirs_first {
            match b.is_dir.cmp(&a.is_dir) {
                Ordering::Equal => {}
                other => return other,
            }
        }
        let primary = match key {
            SortKey::Name => Ordering::Equal,
            SortKey::Size => a.size.cmp(&b.size),
            SortKey::Modified => a.modified_unix.cmp(&b.modified_unix),
            SortKey::Kind => kind_of(a).cmp(&kind_of(b)),
        };
        primary.then_with(|| natural_cmp(&a.name, &b.name))
    });
}

/// Kind grouping key: folders share the empty kind (sorting first within
/// their group), files group by lowercase extension.
fn kind_of(entry: &FileEntry) -> String {
    if entry.is_dir {
        String::new()
    } else {
        extension_of(&entry.name)
    }
}

/// Indices of entries matching `query`, for in-folder filtering.
/// Empty/whitespace query returns every index. Otherwise substring
/// matches (case-insensitive) come first, then subsequence ("fuzzy")
/// matches; the entries' existing order is preserved inside each group,
/// so filtering a sorted listing keeps it sorted.
pub fn filter_indices(entries: &[FileEntry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return (0..entries.len()).collect();
    }
    let mut substring = Vec::new();
    let mut subsequence = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let name = entry.name.to_lowercase();
        if name.contains(&query) {
            substring.push(index);
        } else if is_subsequence(&query, &name) {
            subsequence.push(index);
        }
    }
    substring.extend(subsequence);
    substring
}

/// True if every char of `query` appears in `text` in order. Both must
/// already be lowercased.
fn is_subsequence(query: &str, text: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|q| chars.by_ref().any(|t| t == q))
}

/// Human size with 1024-based units: `0 B`, `999 B`, then one decimal
/// below 10 (`1,0 KB` Indonesian / `1.0 KB` English) and no decimal at
/// 10 and above (`512 KB`, `1.5 GB`). Values that would round up to
/// 1024 of a unit promote to the next unit (`1,0 MB`, never `1024 KB`).
pub fn format_size(bytes: u64, indonesian: bool) -> String {
    const UNITS: [&str; 7] = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    // Rounding can push e.g. 1023.96 KB to "1024 KB"; promote instead.
    if value >= 1023.5 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let separator = if indonesian { ',' } else { '.' };
    if value < 9.95 {
        // One decimal; the 9.95 bound keeps "10,0" from ever printing
        // (9.96 rounds to 10 with no decimal instead).
        let whole = value.trunc() as u64;
        let tenth = ((value - whole as f64) * 10.0).round() as u64;
        if tenth == 10 {
            // 1.998 KB rounds to "2,0 KB", not "2 KB"; only crossing
            // into double digits drops the decimal.
            if whole + 1 < 10 {
                return format!("{}{separator}0 {}", whole + 1, UNITS[unit]);
            }
            return format!("{} {}", whole + 1, UNITS[unit]);
        }
        format!("{whole}{separator}{tenth} {}", UNITS[unit])
    } else {
        format!("{} {}", value.round() as u64, UNITS[unit])
    }
}

/// `16 Des 2026 22.36` (Indonesian, 24-hour, dot separator) or
/// `Dec 16, 2026 10:36 PM` (English). The value is read as UTC fields;
/// callers wanting local wall-clock add their UTC offset before calling.
/// Zero, negative, and absurdly large values render as `-`.
pub fn format_datetime(unix: i64, indonesian: bool) -> String {
    // Upper bound keeps the year at four digits (9999-12-31 23:59:59).
    const MAX_UNIX: i64 = 253_402_300_799;
    if unix <= 0 || unix > MAX_UNIX {
        return "-".to_string();
    }
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = secs / 3600;
    let minute = (secs % 3600) / 60;
    if indonesian {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des",
        ];
        let name = MONTHS.get((month - 1) as usize).copied().unwrap_or("?");
        format!("{day} {name} {year} {hour:02}.{minute:02}")
    } else {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let name = MONTHS.get((month - 1) as usize).copied().unwrap_or("?");
        let (hour12, meridiem) = match hour {
            0 => (12, "AM"),
            1..=11 => (hour, "AM"),
            12 => (12, "PM"),
            _ => (hour - 12, "PM"),
        };
        format!("{name} {day}, {year} {hour12}:{minute:02} {meridiem}")
    }
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's
/// civil-from-days algorithm; exact across leap years, no lookup tables.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // day of era, [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year, Mar-based
    let mp = (5 * doy + 2) / 153; // month index, Mar=0 .. Feb=11
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = if month <= 2 { y + 1 } else { y };
    (year, month, day)
}

/// Lowercase extension without the dot: `"Photo.JPG"` -> `"jpg"`.
/// Empty for no extension, a trailing dot, and dotfiles (`.gitignore`
/// has no extension; `.config.json` -> `"json"`).
pub fn extension_of(name: &str) -> String {
    let base = name.rsplit(['\\', '/']).next().unwrap_or(name);
    match base.rfind('.') {
        // Dot must not lead the name and must not be the last char.
        Some(pos) if pos > 0 && pos + 1 < base.len() => base[pos + 1..].to_lowercase(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, is_dir: bool) -> FileEntry {
        FileEntry::new(name, format!("C:\\{name}"), is_dir)
    }

    fn names(entries: &[FileEntry]) -> Vec<&str> {
        entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn new_defaults_are_zeroed() {
        let e = FileEntry::new("a.txt", "C:\\a.txt", false);
        assert_eq!(e.size, 0);
        assert_eq!(e.modified_unix, 0);
        assert!(!e.hidden && !e.system && !e.readonly && !e.reparse && !e.placeholder);
    }

    #[test]
    fn natural_orders_numeric_runs_by_value() {
        assert_eq!(natural_cmp("file2", "file10"), Ordering::Less);
        assert_eq!(natural_cmp("file10", "file2"), Ordering::Greater);
        assert_eq!(natural_cmp("a1b2", "a1b10"), Ordering::Less);
        assert_eq!(natural_cmp("img9.png", "img10.png"), Ordering::Less);
        assert_eq!(natural_cmp("file", "file1"), Ordering::Less);
        assert_eq!(natural_cmp("file1", "file1"), Ordering::Equal);
    }

    #[test]
    fn natural_is_case_insensitive() {
        assert_eq!(natural_cmp("Apple", "apple"), Ordering::Equal);
        assert_eq!(natural_cmp("banana", "Cherry"), Ordering::Less);
        assert_eq!(natural_cmp("FILE2", "file10"), Ordering::Less);
    }

    #[test]
    fn natural_padding_only_breaks_full_ties() {
        // Less padding first when everything else is equal...
        assert_eq!(natural_cmp("file1", "file01"), Ordering::Less);
        assert_eq!(natural_cmp("file01", "file1"), Ordering::Greater);
        // ...but a later real difference outweighs padding.
        assert_eq!(natural_cmp("a01b", "a1c"), Ordering::Less);
        assert_eq!(natural_cmp("a1c", "a01b"), Ordering::Greater);
        // All-zero runs compare equal in value.
        assert_eq!(natural_cmp("a0", "a00"), Ordering::Less);
    }

    #[test]
    fn sort_by_name_dirs_first() {
        let mut v = vec![
            entry("zebra.txt", false),
            entry("beta", true),
            entry("file10.txt", false),
            entry("alpha", true),
            entry("file2.txt", false),
        ];
        sort_entries(&mut v, SortKey::Name, true);
        assert_eq!(
            names(&v),
            ["alpha", "beta", "file2.txt", "file10.txt", "zebra.txt"]
        );
        sort_entries(&mut v, SortKey::Name, false);
        assert_eq!(
            names(&v),
            ["alpha", "beta", "file2.txt", "file10.txt", "zebra.txt"]
        );
    }

    #[test]
    fn sort_by_size_and_modified_ascending_with_name_ties() {
        let mut big = entry("big.bin", false);
        big.size = 5000;
        big.modified_unix = 300;
        let mut small_b = entry("b.bin", false);
        small_b.size = 10;
        small_b.modified_unix = 100;
        let mut small_a = entry("a.bin", false);
        small_a.size = 10;
        small_a.modified_unix = 200;
        let mut v = vec![big, small_b, small_a];
        sort_entries(&mut v, SortKey::Size, false);
        assert_eq!(names(&v), ["a.bin", "b.bin", "big.bin"]);
        sort_entries(&mut v, SortKey::Modified, false);
        assert_eq!(names(&v), ["b.bin", "a.bin", "big.bin"]);
    }

    #[test]
    fn sort_by_kind_groups_extensions() {
        let mut v = vec![
            entry("b.txt", false),
            entry("a.jpg", false),
            entry("folder", true),
            entry("c.JPG", false),
            entry("noext", false),
        ];
        sort_entries(&mut v, SortKey::Kind, true);
        assert_eq!(names(&v), ["folder", "noext", "a.jpg", "c.JPG", "b.txt"]);
    }

    #[test]
    fn filter_empty_query_returns_all() {
        let v = vec![entry("a", false), entry("b", true)];
        assert_eq!(filter_indices(&v, ""), vec![0, 1]);
        assert_eq!(filter_indices(&v, "   "), vec![0, 1]);
        assert!(filter_indices(&[], "x").is_empty());
    }

    #[test]
    fn filter_substring_beats_subsequence_preserving_order() {
        let v = vec![
            entry("laporan-akhir.docx", false), // subsequence l-a-p? no: substring "lap"
            entry("selesai.txt", false),        // subsequence s..l..a..p? no p; no match
            entry("belajar-pemrograman.pdf", false), // subsequence only
            entry("LAPORAN.txt", false),        // substring, case-insensitive
        ];
        // "lap": substring hits are 0 and 3 (original order kept);
        // "belajar-pemrograman" contains l..a..p in order -> fuzzy last.
        assert_eq!(filter_indices(&v, "lap"), vec![0, 3, 2]);
        assert_eq!(filter_indices(&v, "LAP"), vec![0, 3, 2]);
        assert!(filter_indices(&v, "zzz").is_empty());
    }

    #[test]
    fn format_size_bytes_and_units() {
        assert_eq!(format_size(0, true), "0 B");
        assert_eq!(format_size(999, false), "999 B");
        assert_eq!(format_size(1023, true), "1023 B");
        assert_eq!(format_size(1024, true), "1,0 KB");
        assert_eq!(format_size(1024, false), "1.0 KB");
        assert_eq!(format_size(1536, true), "1,5 KB");
        assert_eq!(format_size(1536, false), "1.5 KB");
        assert_eq!(format_size(1_610_612_736, false), "1.5 GB"); // 1.5 GiB
        assert_eq!(format_size(10 * 1024, true), "10 KB");
        assert_eq!(format_size(512 * 1024, false), "512 KB");
        assert_eq!(format_size(5 * 1024 * 1024, true), "5,0 MB");
    }

    #[test]
    fn format_size_promotes_instead_of_printing_1024() {
        // 1 MiB - 1 byte is 1023.999... KB; must read "1,0 MB".
        assert_eq!(format_size(1024 * 1024 - 1, true), "1,0 MB");
        assert_eq!(format_size(u64::MAX, false), "16 EB");
    }

    #[test]
    fn format_datetime_both_locales() {
        // 2026-12-16 22:36:00 UTC.
        assert_eq!(format_datetime(1_797_460_560, true), "16 Des 2026 22.36");
        assert_eq!(
            format_datetime(1_797_460_560, false),
            "Dec 16, 2026 10:36 PM"
        );
        // Leap day, just after midnight.
        assert_eq!(format_datetime(1_709_165_100, true), "29 Feb 2024 00.05");
        assert_eq!(
            format_datetime(1_709_165_100, false),
            "Feb 29, 2024 12:05 AM"
        );
        // Noon and single-digit hour.
        assert_eq!(
            format_datetime(43_200 + 86_400, false),
            "Jan 2, 1970 12:00 PM"
        );
        assert_eq!(format_datetime(3_600 + 86_400, true), "2 Jan 1970 01.00");
    }

    #[test]
    fn format_datetime_unknown_values_are_dash() {
        assert_eq!(format_datetime(0, true), "-");
        assert_eq!(format_datetime(-1, false), "-");
        assert_eq!(format_datetime(i64::MIN, true), "-");
        assert_eq!(format_datetime(i64::MAX, false), "-");
    }

    #[test]
    fn extension_rules() {
        assert_eq!(extension_of("Photo.JPG"), "jpg");
        assert_eq!(extension_of("archive.tar.gz"), "gz");
        assert_eq!(extension_of("README"), "");
        assert_eq!(extension_of(".gitignore"), "");
        assert_eq!(extension_of(".config.json"), "json");
        assert_eq!(extension_of("trailing."), "");
        assert_eq!(extension_of(""), "");
        assert_eq!(extension_of("C:\\dir.name\\file.txt"), "txt");
        assert_eq!(extension_of("C:\\dir.name\\file"), "");
    }
}
