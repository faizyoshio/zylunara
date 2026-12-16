//! Navigation state for one file-manager tab: back/forward history,
//! parent computation, breadcrumb segments, and path-text cleanup.
//!
//! Paths are Windows-shaped strings (`C:\Users\...`, `\\server\share\...`)
//! handled as text only — nothing here touches the filesystem, so drive
//! letters and UNC roots are parsed by rule, not by probing.

/// Back/forward history for a single tab. Pushing a new path truncates
/// any forward entries, matching browser/file-manager behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    entries: Vec<String>,
    index: usize,
}

impl History {
    pub fn new(initial: String) -> Self {
        History {
            entries: vec![initial],
            index: 0,
        }
    }

    pub fn current(&self) -> &str {
        // `index` is only ever moved within `entries` bounds and
        // `entries` never shrinks below one element.
        self.entries.get(self.index).map_or("", String::as_str)
    }

    /// Navigate to `path`. Forward entries are discarded. Pushing the
    /// path already showing is a no-op (a refresh must not grow the
    /// history or destroy the forward stack).
    pub fn push(&mut self, path: String) {
        if path == self.current() {
            return;
        }
        self.entries.truncate(self.index + 1);
        self.entries.push(path);
        self.index += 1;
    }

    /// Move one step back, returning the now-current path, or `None`
    /// (without moving) when already at the oldest entry.
    pub fn back(&mut self) -> Option<&str> {
        if self.index == 0 {
            return None;
        }
        self.index -= 1;
        Some(self.current())
    }

    /// Move one step forward, returning the now-current path, or `None`
    /// (without moving) when already at the newest entry.
    pub fn forward(&mut self) -> Option<&str> {
        if self.index + 1 >= self.entries.len() {
            return None;
        }
        self.index += 1;
        Some(self.current())
    }

    pub fn can_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_forward(&self) -> bool {
        self.index + 1 < self.entries.len()
    }
}

fn is_sep(c: char) -> bool {
    c == '\\' || c == '/'
}

fn is_unc(path: &str) -> bool {
    let mut chars = path.chars();
    matches!(chars.next(), Some('\\' | '/')) && matches!(chars.next(), Some('\\' | '/'))
}

/// Split into non-empty components on either separator.
fn components(path: &str) -> Vec<&str> {
    path.split(is_sep).filter(|part| !part.is_empty()).collect()
}

/// Parent folder of `path`, or `None` at a root. Drive roots
/// (`C:\`), UNC share roots (`\\srv\share`), and bare names have no
/// parent. Trailing separators are ignored; forward slashes are
/// accepted as separators but the result keeps backslash form at roots.
pub fn parent_path(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(is_sep);
    if trimmed.is_empty() {
        return None;
    }
    if is_unc(trimmed) {
        let parts = components(trimmed);
        if parts.len() <= 2 {
            return None; // \\srv or \\srv\share: already at the root.
        }
        return Some(format!("\\\\{}", parts[..parts.len() - 1].join("\\")));
    }
    let cut = trimmed.rfind(is_sep)?;
    let parent = &trimmed[..cut];
    if parent.is_empty() {
        // "\Users" -> "\" (root of the current drive).
        return Some("\\".to_string());
    }
    if parent.ends_with(':') {
        // "C:\Users" -> "C:\" (keep the root's trailing backslash).
        return Some(format!("{parent}\\"));
    }
    Some(parent.to_string())
}

/// Breadcrumb trail as `(label, full path)` pairs, root first:
/// `C:\Users\a` becomes `C:\`, `Users`, `a` with cumulative paths.
/// UNC paths root at the share (`\\srv\share` is one segment).
/// Relative paths accumulate from their first component. Empty input
/// yields no segments.
pub fn breadcrumb_segments(path: &str) -> Vec<(String, String)> {
    let trimmed = path.trim_end_matches(is_sep);
    if trimmed.is_empty() {
        // A lone "\" is still a root worth showing.
        if path.starts_with(is_sep) && !is_unc(path) {
            return vec![("\\".to_string(), "\\".to_string())];
        }
        return Vec::new();
    }
    if is_unc(trimmed) {
        let parts = components(trimmed);
        if parts.is_empty() {
            return Vec::new();
        }
        let root = if parts.len() >= 2 {
            format!("\\\\{}\\{}", parts[0], parts[1])
        } else {
            format!("\\\\{}", parts[0])
        };
        let mut segments = vec![(root.clone(), root)];
        let mut current = segments[0].1.clone();
        for part in parts.iter().skip(2) {
            current = format!("{current}\\{part}");
            segments.push((part.to_string(), current.clone()));
        }
        return segments;
    }

    let bytes = trimmed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    let (root_label, root_path, rest) = if has_drive {
        let drive = &trimmed[..2];
        if trimmed.len() > 2 && is_sep(trimmed[2..].chars().next().unwrap_or(' ')) {
            (format!("{drive}\\"), format!("{drive}\\"), &trimmed[3..])
        } else if trimmed.len() == 2 && path.len() > trimmed.len() {
            // Bare drive root "C:\" — trimming ate its separator, but
            // the root label keeps it.
            (format!("{drive}\\"), format!("{drive}\\"), "")
        } else {
            // Drive-relative ("C:Users"): root is the bare drive.
            (drive.to_string(), drive.to_string(), &trimmed[2..])
        }
    } else if trimmed.starts_with(is_sep) {
        ("\\".to_string(), "\\".to_string(), &trimmed[1..])
    } else {
        (String::new(), String::new(), trimmed)
    };

    let mut segments = Vec::new();
    let mut current = root_path;
    if !root_label.is_empty() {
        segments.push((root_label, current.clone()));
    }
    for part in components(rest) {
        current = if current.is_empty() {
            part.to_string()
        } else if current.ends_with('\\') || current.ends_with(':') {
            format!("{current}{part}")
        } else {
            format!("{current}\\{part}")
        };
        segments.push((part.to_string(), current.clone()));
    }
    segments
}

/// Clean up path text typed or pasted by the user: trim whitespace,
/// strip one pair of surrounding quotes, convert forward slashes to
/// backslashes (a leading UNC pair is preserved as `\\`, never
/// collapsed to one), collapse repeated separators elsewhere, and drop
/// a trailing separator unless it is part of a root (`C:\`, `\`).
pub fn normalize_path_text(text: &str) -> String {
    let mut cleaned = text.trim();
    if cleaned.len() >= 2 {
        let bytes = cleaned.as_bytes();
        let first = bytes[0];
        let last = bytes[cleaned.len() - 1];
        if (first == b'"' && last == b'"') || (first == b'\'' && last == b'\'') {
            cleaned = cleaned[1..cleaned.len() - 1].trim();
        }
    }
    if cleaned.is_empty() {
        return String::new();
    }
    let unc = is_unc(cleaned);
    let mut out = String::with_capacity(cleaned.len());
    let mut last_was_sep = false;
    for c in cleaned.chars() {
        if is_sep(c) {
            if last_was_sep {
                continue; // collapse repeats; UNC prefix re-added below
            }
            out.push('\\');
            last_was_sep = true;
        } else {
            out.push(c);
            last_was_sep = false;
        }
    }
    if unc {
        // The collapse above left a single leading backslash; a UNC
        // path needs its pair.
        out.insert(0, '\\');
    }
    // Drop trailing separator, but keep roots: "\", "C:\".
    while out.len() > 1 && out.ends_with('\\') {
        let bytes = out.as_bytes();
        if bytes.len() == 3 && bytes[1] == b':' {
            break;
        }
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_back_forward_and_truncation() {
        let mut h = History::new("C:\\".to_string());
        assert_eq!(h.current(), "C:\\");
        assert!(!h.can_back() && !h.can_forward());
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), None);

        h.push("C:\\Users".to_string());
        h.push("C:\\Users\\Mason".to_string());
        assert_eq!(h.current(), "C:\\Users\\Mason");
        assert!(h.can_back() && !h.can_forward());

        assert_eq!(h.back(), Some("C:\\Users"));
        assert!(h.can_back() && h.can_forward());
        assert_eq!(h.back(), Some("C:\\"));
        assert_eq!(h.back(), None);
        assert_eq!(h.current(), "C:\\");

        assert_eq!(h.forward(), Some("C:\\Users"));
        // New navigation truncates the forward stack.
        h.push("D:\\Data".to_string());
        assert_eq!(h.current(), "D:\\Data");
        assert!(!h.can_forward());
        assert_eq!(h.forward(), None);
        assert_eq!(h.back(), Some("C:\\Users"));
    }

    #[test]
    fn history_push_current_is_noop() {
        let mut h = History::new("C:\\".to_string());
        h.push("C:\\Users".to_string());
        assert_eq!(h.back(), Some("C:\\"));
        h.push("C:\\".to_string()); // refresh: forward stack survives
        assert!(h.can_forward());
        assert_eq!(h.forward(), Some("C:\\Users"));
    }

    #[test]
    fn parent_of_drive_paths() {
        assert_eq!(parent_path("C:\\Users\\a").as_deref(), Some("C:\\Users"));
        assert_eq!(parent_path("C:\\Users").as_deref(), Some("C:\\"));
        assert_eq!(parent_path("C:\\"), None);
        assert_eq!(parent_path("C:"), None);
        assert_eq!(parent_path("C:\\Users\\a\\").as_deref(), Some("C:\\Users"));
        assert_eq!(parent_path("D:/Data/file.txt").as_deref(), Some("D:/Data"));
    }

    #[test]
    fn parent_of_unc_paths() {
        assert_eq!(
            parent_path("\\\\srv\\share\\dir").as_deref(),
            Some("\\\\srv\\share")
        );
        assert_eq!(
            parent_path("\\\\srv\\share\\dir\\sub").as_deref(),
            Some("\\\\srv\\share\\dir")
        );
        assert_eq!(parent_path("\\\\srv\\share"), None);
        assert_eq!(parent_path("\\\\srv\\share\\"), None);
        assert_eq!(parent_path("\\\\srv"), None);
    }

    #[test]
    fn parent_of_relative_and_rooted_paths() {
        assert_eq!(parent_path("folder\\sub").as_deref(), Some("folder"));
        assert_eq!(parent_path("folder"), None);
        assert_eq!(parent_path("\\Users\\a").as_deref(), Some("\\Users"));
        assert_eq!(parent_path("\\Users").as_deref(), Some("\\"));
        assert_eq!(parent_path("\\"), None);
        assert_eq!(parent_path(""), None);
    }

    #[test]
    fn breadcrumbs_drive_path() {
        assert_eq!(
            breadcrumb_segments("C:\\Users\\Mason\\Dokumen"),
            vec![
                ("C:\\".to_string(), "C:\\".to_string()),
                ("Users".to_string(), "C:\\Users".to_string()),
                ("Mason".to_string(), "C:\\Users\\Mason".to_string()),
                (
                    "Dokumen".to_string(),
                    "C:\\Users\\Mason\\Dokumen".to_string()
                ),
            ]
        );
        assert_eq!(
            breadcrumb_segments("C:\\"),
            vec![("C:\\".to_string(), "C:\\".to_string())]
        );
        // Trailing separator and forward slashes normalize away.
        assert_eq!(breadcrumb_segments("C:/Users/").len(), 2);
    }

    #[test]
    fn breadcrumbs_unc_path() {
        assert_eq!(
            breadcrumb_segments("\\\\srv\\share\\dir\\sub"),
            vec![
                ("\\\\srv\\share".to_string(), "\\\\srv\\share".to_string()),
                ("dir".to_string(), "\\\\srv\\share\\dir".to_string()),
                ("sub".to_string(), "\\\\srv\\share\\dir\\sub".to_string()),
            ]
        );
        assert_eq!(
            breadcrumb_segments("\\\\srv\\share"),
            vec![("\\\\srv\\share".to_string(), "\\\\srv\\share".to_string())]
        );
    }

    #[test]
    fn breadcrumbs_relative_and_empty() {
        assert_eq!(
            breadcrumb_segments("Dokumen\\Laporan"),
            vec![
                ("Dokumen".to_string(), "Dokumen".to_string()),
                ("Laporan".to_string(), "Dokumen\\Laporan".to_string()),
            ]
        );
        assert_eq!(
            breadcrumb_segments("\\Users"),
            vec![
                ("\\".to_string(), "\\".to_string()),
                ("Users".to_string(), "\\Users".to_string()),
            ]
        );
        assert!(breadcrumb_segments("").is_empty());
    }

    #[test]
    fn normalize_trims_quotes_and_slashes() {
        assert_eq!(
            normalize_path_text("  C:/Users/Mason  "),
            "C:\\Users\\Mason"
        );
        assert_eq!(
            normalize_path_text("\"C:\\Users\\Mason\""),
            "C:\\Users\\Mason"
        );
        assert_eq!(normalize_path_text("'D:/Data'"), "D:\\Data");
        assert_eq!(normalize_path_text(""), "");
        assert_eq!(normalize_path_text("   "), "");
    }

    #[test]
    fn normalize_keeps_unc_pair_and_roots() {
        assert_eq!(
            normalize_path_text("//srv/share/dir"),
            "\\\\srv\\share\\dir"
        );
        assert_eq!(normalize_path_text("\\\\srv\\share\\"), "\\\\srv\\share");
        assert_eq!(normalize_path_text("C:/"), "C:\\");
        assert_eq!(normalize_path_text("C:\\Users\\"), "C:\\Users");
        assert_eq!(normalize_path_text("/"), "\\");
        // Repeated separators inside collapse to one.
        assert_eq!(normalize_path_text("C:\\\\Users\\\\a"), "C:\\Users\\a");
    }
}
