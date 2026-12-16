//! Tab strip state for the file manager: several folders open at once,
//! each with its own back/forward history.
//!
//! Invariant: there is always at least one tab — closing the last one
//! is refused, so [`Tabs::active_tab`] always has something to return.

use super::files_nav::History;

/// One open folder: its current path plus navigation history. The two
/// are kept in sync by [`Tab::navigate`], [`Tab::back`], and
/// [`Tab::forward`]; direct field writes are possible but then syncing
/// is the caller's problem.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    pub path: String,
    pub history: History,
}

impl Tab {
    pub fn new(path: String) -> Self {
        Tab {
            history: History::new(path.clone()),
            path,
        }
    }

    /// Go to `path`, recording it in this tab's history.
    pub fn navigate(&mut self, path: String) {
        self.history.push(path.clone());
        self.path = path;
    }

    /// Step back in history; returns the now-current path, or `None`
    /// (leaving the tab where it is) at the oldest entry.
    pub fn back(&mut self) -> Option<&str> {
        let path = self.history.back()?.to_string();
        self.path = path;
        Some(&self.path)
    }

    /// Step forward in history; see [`Tab::back`].
    pub fn forward(&mut self) -> Option<&str> {
        let path = self.history.forward()?.to_string();
        self.path = path;
        Some(&self.path)
    }

    /// Short label for the tab strip: folder name, or the drive/share
    /// for roots.
    pub fn title(&self) -> String {
        title_of(&self.path)
    }
}

fn title_of(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    if trimmed.is_empty() {
        // "\" (current-drive root) or an empty path.
        return path.to_string();
    }
    if trimmed.len() == 2 && trimmed.ends_with(':') {
        // Drive root "C:\" (trimmed to "C:"): show it with its slash.
        return format!("{trimmed}\\");
    }
    match trimmed.rfind(['\\', '/']) {
        // UNC share root "\\srv\share" titles as "share"; ordinary
        // folders title as their last component.
        Some(cut) => trimmed[cut + 1..].to_string(),
        None => trimmed.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tabs {
    tabs: Vec<Tab>,
    active: usize,
}

impl Tabs {
    /// A tab strip with one tab open at `path`, active.
    pub fn new(path: String) -> Self {
        Tabs {
            tabs: vec![Tab::new(path)],
            active: 0,
        }
    }

    /// Open `path` in a new tab at the end and activate it.
    /// Returns the new tab's index.
    pub fn open(&mut self, path: String) -> usize {
        self.tabs.push(Tab::new(path));
        self.active = self.tabs.len() - 1;
        self.active
    }

    /// Close the tab at `index`. Returns `false` without changing
    /// anything for an out-of-range index or when it is the last tab.
    /// Closing the active tab activates its right neighbor (or the new
    /// last tab); closing a tab left of the active one keeps the same
    /// tab active.
    pub fn close(&mut self, index: usize) -> bool {
        if self.tabs.len() <= 1 || index >= self.tabs.len() {
            return false;
        }
        self.tabs.remove(index);
        if index < self.active {
            self.active -= 1;
        } else if self.active >= self.tabs.len() {
            self.active = self.tabs.len() - 1;
        }
        true
    }

    /// Activate the tab at `index`; `false` if out of range.
    pub fn activate(&mut self, index: usize) -> bool {
        if index >= self.tabs.len() {
            return false;
        }
        self.active = index;
        true
    }

    pub fn active_tab(&self) -> &Tab {
        // Invariant: `tabs` is never empty and `active` is in range
        // (close/open/activate all maintain it).
        &self.tabs[self.active]
    }

    pub fn active_tab_mut(&mut self) -> &mut Tab {
        &mut self.tabs[self.active]
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    /// All tabs in strip order, for rendering.
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// Tab labels in strip order (see [`Tab::title`]).
    pub fn titles(&self) -> Vec<String> {
        self.tabs.iter().map(Tab::title).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_navigation_keeps_path_and_history_in_sync() {
        let mut tab = Tab::new("C:\\".to_string());
        tab.navigate("C:\\Users".to_string());
        tab.navigate("C:\\Users\\Mason".to_string());
        assert_eq!(tab.path, "C:\\Users\\Mason");
        assert_eq!(tab.history.current(), "C:\\Users\\Mason");
        assert_eq!(tab.back(), Some("C:\\Users"));
        assert_eq!(tab.path, "C:\\Users");
        assert_eq!(tab.forward(), Some("C:\\Users\\Mason"));
        assert_eq!(tab.forward(), None);
        assert_eq!(tab.path, "C:\\Users\\Mason");
    }

    #[test]
    fn open_activates_and_titles() {
        let mut tabs = Tabs::new("C:\\Users\\Mason".to_string());
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.active_tab().path, "C:\\Users\\Mason");

        let index = tabs.open("D:\\Data\\Laporan".to_string());
        assert_eq!(index, 1);
        assert_eq!(tabs.active_index(), 1);
        assert_eq!(tabs.titles(), vec!["Mason", "Laporan"]);
    }

    #[test]
    fn titles_for_roots_and_trailing_separators() {
        let mut tabs = Tabs::new("C:\\".to_string());
        tabs.open("\\\\srv\\share".to_string());
        tabs.open("C:\\Users\\Mason\\".to_string());
        tabs.open("Dokumen".to_string());
        assert_eq!(tabs.titles(), vec!["C:\\", "share", "Mason", "Dokumen"]);
    }

    #[test]
    fn close_rules_and_active_adjustment() {
        let mut tabs = Tabs::new("C:\\a".to_string());
        tabs.open("C:\\b".to_string());
        tabs.open("C:\\c".to_string());
        assert!(tabs.activate(1));
        assert!(!tabs.activate(3));

        // Closing left of active keeps the same tab active.
        assert!(tabs.close(0));
        assert_eq!(tabs.active_tab().path, "C:\\b");
        assert_eq!(tabs.active_index(), 0);

        // Closing the active (last) tab activates the new last.
        assert!(tabs.activate(1));
        assert!(tabs.close(1));
        assert_eq!(tabs.active_tab().path, "C:\\b");

        // The last remaining tab cannot be closed.
        assert!(!tabs.close(0));
        assert_eq!(tabs.len(), 1);
        assert!(!tabs.close(5));
    }

    #[test]
    fn close_active_middle_activates_right_neighbor() {
        let mut tabs = Tabs::new("C:\\a".to_string());
        tabs.open("C:\\b".to_string());
        tabs.open("C:\\c".to_string());
        assert!(tabs.activate(1));
        assert!(tabs.close(1));
        assert_eq!(tabs.active_tab().path, "C:\\c");
        assert_eq!(tabs.titles(), vec!["a", "c"]);
    }

    #[test]
    fn tabs_have_independent_histories() {
        let mut tabs = Tabs::new("C:\\".to_string());
        tabs.active_tab_mut().navigate("C:\\Users".to_string());
        tabs.open("D:\\".to_string());
        assert_eq!(tabs.active_tab().path, "D:\\");
        assert!(!tabs.active_tab().history.can_back());
        assert!(tabs.activate(0));
        assert_eq!(tabs.active_tab().path, "C:\\Users");
        assert!(tabs.active_tab().history.can_back());
    }
}
