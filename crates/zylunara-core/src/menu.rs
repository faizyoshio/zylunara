//! Menu model for the menu bar and context menus.
//!
//! Menus are data, built by whoever owns the action (shell or app) and
//! rendered by the platform layer. Labels here are already-localized
//! strings; this module knows nothing about languages.

#[derive(Debug, Clone, PartialEq)]
pub struct MenuItem {
    /// Stable action id, e.g. `"app.quit"`. Empty for separators.
    pub id: String,
    pub label: String,
    pub shortcut: Option<String>,
    pub enabled: bool,
    pub checked: bool,
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    pub fn action(id: impl Into<String>, label: impl Into<String>) -> Self {
        MenuItem {
            id: id.into(),
            label: label.into(),
            shortcut: None,
            enabled: true,
            checked: false,
            children: Vec::new(),
        }
    }

    pub fn separator() -> Self {
        MenuItem {
            id: String::new(),
            label: String::new(),
            shortcut: None,
            enabled: false,
            checked: false,
            children: Vec::new(),
        }
    }

    pub fn with_shortcut(mut self, shortcut: impl Into<String>) -> Self {
        self.shortcut = Some(shortcut.into());
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn with_children(mut self, children: Vec<MenuItem>) -> Self {
        self.children = children;
        self
    }

    pub fn is_separator(&self) -> bool {
        self.id.is_empty() && self.label.is_empty()
    }

    pub fn is_submenu(&self) -> bool {
        !self.children.is_empty()
    }

    /// Depth-first search by action id, including submenus.
    pub fn find<'a>(&'a self, id: &str) -> Option<&'a MenuItem> {
        if self.id == id {
            return Some(self);
        }
        self.children.iter().find_map(|child| child.find(id))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Menu {
    pub title: String,
    pub items: Vec<MenuItem>,
}

impl Menu {
    pub fn new(title: impl Into<String>, items: Vec<MenuItem>) -> Self {
        Menu {
            title: title.into(),
            items,
        }
    }

    pub fn find(&self, id: &str) -> Option<&MenuItem> {
        self.items.iter().find_map(|item| item.find(id))
    }

    /// All leaf actions that can actually be triggered right now
    /// (enabled, not separators, not submenu parents), in display order.
    /// Used by keyboard navigation and by tests.
    pub fn enabled_actions(&self) -> Vec<&MenuItem> {
        fn walk<'a>(items: &'a [MenuItem], out: &mut Vec<&'a MenuItem>) {
            for item in items {
                if item.is_separator() {
                    continue;
                }
                if item.is_submenu() {
                    walk(&item.children, out);
                } else if item.enabled {
                    out.push(item);
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.items, &mut out);
        out
    }
}

/// A whole menu bar: an ordered list of menus. The first menu is the
/// active application's own menu by convention; the shell owns the rest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MenuBar {
    pub menus: Vec<Menu>,
}

impl MenuBar {
    pub fn find_action(&self, id: &str) -> Option<&MenuItem> {
        self.menus.iter().find_map(|menu| menu.find(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Menu {
        Menu::new(
            "Berkas",
            vec![
                MenuItem::action("file.new", "Baru").with_shortcut("Ctrl+N"),
                MenuItem::action("file.open", "Buka…").with_shortcut("Ctrl+O"),
                MenuItem::separator(),
                MenuItem::action("file.recent", "Terbaru").with_children(vec![
                    MenuItem::action("file.recent.1", "laporan.txt"),
                    MenuItem::action("file.recent.clear", "Bersihkan").disabled(),
                ]),
                MenuItem::action("app.quit", "Keluar").with_shortcut("Ctrl+Q"),
            ],
        )
    }

    #[test]
    fn find_searches_submenus() {
        let menu = sample();
        assert_eq!(menu.find("file.recent.1").unwrap().label, "laporan.txt");
        assert!(menu.find("tidak.ada").is_none());
    }

    #[test]
    fn enabled_actions_skip_separators_disabled_and_parents() {
        let menu = sample();
        let ids: Vec<&str> = menu
            .enabled_actions()
            .iter()
            .map(|item| item.id.as_str())
            .collect();
        assert_eq!(ids, ["file.new", "file.open", "file.recent.1", "app.quit"]);
    }

    #[test]
    fn builders_set_flags() {
        let item = MenuItem::action("view.dock", "Dock").checked(true);
        assert!(item.checked && item.enabled && !item.is_separator());
        assert!(MenuItem::separator().is_separator());
    }
}
