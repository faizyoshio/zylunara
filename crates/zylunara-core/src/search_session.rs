//! Quick-search panel session model: query text, selection, results,
//! panel geometry, and index-refresh policy. The platform layer feeds
//! key/mouse events and draws; every decision that can be tested
//! without Windows lives here.

use crate::geometry::Rect;
#[cfg(test)]
use crate::search::rank;
use crate::search::{rank_with_usage, EntryKind, SearchEntry, UsageStats};

pub const MAX_QUERY_CHARS: usize = 256;
/// Total results kept for scrolling.
pub const MAX_RESULTS: usize = 50;
/// Rows visible at once in the panel.
pub const MAX_VISIBLE_RESULTS: usize = 8;
pub const SEARCH_PANEL_WIDTH: f32 = 640.0;
pub const SEARCH_QUERY_HEIGHT: f32 = 56.0;
pub const SEARCH_ROW_HEIGHT: f32 = 44.0;
pub const SEARCH_FOOTER_HEIGHT: f32 = 28.0;
pub const SEARCH_PANEL_PADDING: f32 = 8.0;

/// Index bounds enforced by the platform indexer. Core owns the
/// numbers and the skip predicates so they are unit-tested; the
/// platform layer only walks directories.
pub const MAX_APP_ENTRIES: usize = 2_000;
pub const MAX_FILE_ENTRIES: usize = 6_000;
pub const MAX_ENTRIES_PER_ROOT: usize = 2_500;
pub const MAX_INDEX_DEPTH: usize = 4;
/// Hard cap on directory entries examined in one directory, so one
/// pathological folder cannot stall the indexer thread.
pub const MAX_SCANNED_PER_DIR: usize = 2_000;
/// Hard cap on the walk stack (pending directories).
pub const MAX_WALK_STACK: usize = 4_000;
/// Cooperative wall-clock budget for one full catalog build, seconds.
pub const INDEX_DEADLINE_SECONDS: u64 = 20;
/// Minimum seconds between index refreshes triggered by panel opens.
pub const INDEX_REFRESH_MIN_SECONDS: f64 = 60.0;

const SKIP_DIR_NAMES: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "appdata",
    ".cache",
    "__pycache__",
];

/// Should the indexer descend into / include this path component?
/// Hidden (dot) names and known junk directories are skipped.
pub fn index_skip_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with('.') || SKIP_DIR_NAMES.contains(&lower.as_str())
}

/// Uninstaller shortcuts are noise in a launcher.
pub fn is_uninstaller_title(title: &str) -> bool {
    let lower = title.to_ascii_lowercase();
    lower.contains("uninstall") || lower.contains("copot pemasangan")
}

/// Gate for throttled index refresh: refresh at most once per
/// interval, never continuously. Times are monotonic seconds supplied
/// by the platform layer (core does not read clocks).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RefreshGate {
    last_refresh: Option<f64>,
    min_interval: f64,
}

impl RefreshGate {
    pub fn new(min_interval: f64) -> Self {
        RefreshGate {
            last_refresh: None,
            min_interval: min_interval.max(0.0),
        }
    }

    pub fn should_refresh(&self, now_seconds: f64) -> bool {
        match self.last_refresh {
            None => true,
            Some(last) => now_seconds - last >= self.min_interval,
        }
    }

    pub fn mark_refreshed(&mut self, now_seconds: f64) {
        self.last_refresh = Some(now_seconds);
    }
}

/// Dedupe entries by normalized title, keeping the first occurrence
/// (platform feeds per-user shortcuts before all-users ones, so the
/// user's own shortcut wins). Entries with empty titles are dropped.
pub fn dedupe_entries(entries: Vec<SearchEntry>) -> Vec<SearchEntry> {
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for entry in entries {
        let key = entry.title.trim().to_ascii_lowercase();
        if key.is_empty() || seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(entry);
    }
    out
}

/// One open search panel session over a fixed entry catalog.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchSession {
    entries: Vec<SearchEntry>,
    /// Entry ids shown for an empty query, in display order.
    suggestion_ids: Vec<String>,
    query: String,
    /// Indices into `entries`, best first.
    results: Vec<usize>,
    selected: usize,
    scroll_offset: usize,
    usage: UsageStats,
    now_unix: i64,
}

impl SearchSession {
    pub fn new(entries: Vec<SearchEntry>, suggestion_ids: Vec<String>) -> Self {
        Self::new_with_usage(entries, suggestion_ids, UsageStats::new(), 0)
    }

    pub fn new_with_usage(
        entries: Vec<SearchEntry>,
        suggestion_ids: Vec<String>,
        usage: UsageStats,
        now_unix: i64,
    ) -> Self {
        let mut session = SearchSession {
            entries,
            suggestion_ids,
            query: String::new(),
            results: Vec::new(),
            selected: 0,
            scroll_offset: 0,
            usage,
            now_unix,
        };
        session.refresh_results();
        session
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn is_empty_query(&self) -> bool {
        self.query.trim().is_empty()
    }

    pub fn results(&self) -> Vec<&SearchEntry> {
        self.results
            .iter()
            .filter_map(|i| self.entries.get(*i))
            .collect()
    }

    pub fn result_count(&self) -> usize {
        self.results.len()
    }

    pub fn selected_index(&self) -> usize {
        self.selected
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    /// The visible window of results plus its starting index.
    pub fn visible_results(&self) -> (usize, Vec<&SearchEntry>) {
        let start = self.scroll_offset.min(self.results.len());
        let end = (start + MAX_VISIBLE_RESULTS).min(self.results.len());
        (
            start,
            self.results[start..end]
                .iter()
                .filter_map(|i| self.entries.get(*i))
                .collect(),
        )
    }

    fn ensure_selected_visible(&mut self) {
        if self.selected < self.scroll_offset {
            self.scroll_offset = self.selected;
        } else if self.selected >= self.scroll_offset + MAX_VISIBLE_RESULTS {
            self.scroll_offset = self.selected + 1 - MAX_VISIBLE_RESULTS;
        }
        let max_offset = self.results.len().saturating_sub(MAX_VISIBLE_RESULTS);
        self.scroll_offset = self.scroll_offset.min(max_offset);
    }

    /// Scroll the visible window by `delta` rows (mouse wheel).
    /// Selection follows into the window so Enter always activates
    /// a visible row.
    pub fn scroll_by(&mut self, delta: i32) {
        if self.results.is_empty() {
            return;
        }
        let max_offset = self.results.len().saturating_sub(MAX_VISIBLE_RESULTS) as i32;
        let next = (self.scroll_offset as i32 + delta).clamp(0, max_offset.max(0));
        self.scroll_offset = next as usize;
        if self.selected < self.scroll_offset {
            self.selected = self.scroll_offset;
        } else if self.selected >= self.scroll_offset + MAX_VISIBLE_RESULTS {
            self.selected = self.scroll_offset + MAX_VISIBLE_RESULTS - 1;
        }
    }

    pub fn page_down(&mut self) {
        if !self.results.is_empty() {
            self.selected = (self.selected + MAX_VISIBLE_RESULTS).min(self.results.len() - 1);
            self.ensure_selected_visible();
        }
    }

    pub fn page_up(&mut self) {
        self.selected = self.selected.saturating_sub(MAX_VISIBLE_RESULTS);
        self.ensure_selected_visible();
    }

    pub fn selected_entry(&self) -> Option<&SearchEntry> {
        self.results
            .get(self.selected)
            .and_then(|i| self.entries.get(*i))
    }

    fn refresh_results(&mut self) {
        self.results = if self.is_empty_query() {
            // Suggestions ordered by usage, stable for equal bonus.
            let mut suggestions: Vec<(usize, usize)> = self
                .suggestion_ids
                .iter()
                .enumerate()
                .filter_map(|(order, id)| {
                    self.entries
                        .iter()
                        .position(|e| &e.id == id)
                        .map(|index| (order, index))
                })
                .collect();
            suggestions.sort_by(|a, b| {
                let bonus = |index: usize| {
                    self.entries
                        .get(index)
                        .map(|e| self.usage.bonus(&e.id, self.now_unix))
                        .unwrap_or(0)
                };
                bonus(b.1).cmp(&bonus(a.1)).then(a.0.cmp(&b.0))
            });
            suggestions
                .into_iter()
                .map(|(_, index)| index)
                .take(MAX_RESULTS)
                .collect()
        } else {
            rank_with_usage(
                &self.query,
                &self.entries,
                MAX_RESULTS,
                &self.usage,
                self.now_unix,
            )
            .into_iter()
            .filter_map(|(entry, _)| self.entries.iter().position(|e| e.id == entry.id))
            .collect()
        };
        self.selected = 0;
        self.scroll_offset = 0;
    }

    /// Replace the whole query (paste, reopen-preserve). Capped so a
    /// huge paste cannot wedge ranking.
    pub fn set_query(&mut self, query: &str) {
        self.query = query.chars().take(MAX_QUERY_CHARS).collect();
        self.refresh_results();
    }

    /// Append one typed character. Control characters are ignored;
    /// returns true when the query changed.
    pub fn push_char(&mut self, c: char) -> bool {
        if c.is_control() || self.query.chars().count() >= MAX_QUERY_CHARS {
            return false;
        }
        self.query.push(c);
        self.refresh_results();
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.query.pop().is_some() {
            self.refresh_results();
            true
        } else {
            false
        }
    }

    /// Ctrl+Backspace: delete the last word (and trailing spaces).
    pub fn delete_word(&mut self) -> bool {
        let trimmed = self.query.trim_end();
        if trimmed.is_empty() {
            let changed = !self.query.is_empty();
            self.query.clear();
            if changed {
                self.refresh_results();
            }
            return changed;
        }
        let cut = trimmed
            .rfind(|c: char| c.is_whitespace())
            .map(|i| i + 1)
            .unwrap_or(0);
        self.query.truncate(cut);
        self.refresh_results();
        true
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.refresh_results();
    }

    /// Move selection down, wrapping past the last result.
    pub fn move_down(&mut self) {
        if !self.results.is_empty() {
            self.selected = (self.selected + 1) % self.results.len();
            self.ensure_selected_visible();
        }
    }

    /// Move selection up, wrapping past the first result.
    pub fn move_up(&mut self) {
        if !self.results.is_empty() {
            self.selected = if self.selected == 0 {
                self.results.len() - 1
            } else {
                self.selected - 1
            };
            self.ensure_selected_visible();
        }
    }

    /// Select a result row directly (mouse hover/click).
    pub fn select(&mut self, index: usize) -> bool {
        if index < self.results.len() {
            self.selected = index;
            self.ensure_selected_visible();
            true
        } else {
            false
        }
    }
}

/// Panel geometry in logical pixels, centered in the work area with
/// its top edge at 18% of the work-area height.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchPanelLayout {
    /// Panel rectangle in screen coordinates.
    pub rect: Rect,
    /// Query field rectangle relative to the panel.
    pub query_rect: Rect,
    /// Result row rectangles relative to the panel.
    pub row_rects: Vec<Rect>,
    /// Footer hint strip relative to the panel.
    pub footer_rect: Rect,
}

impl SearchPanelLayout {
    pub fn layout(work_area: Rect, result_count: usize) -> SearchPanelLayout {
        let rows = result_count.min(MAX_VISIBLE_RESULTS);
        let width = SEARCH_PANEL_WIDTH
            .min((work_area.width - 32.0).max(1.0))
            .max(1.0);
        let height = SEARCH_PANEL_PADDING * 2.0
            + SEARCH_QUERY_HEIGHT
            + rows as f32 * SEARCH_ROW_HEIGHT
            + SEARCH_FOOTER_HEIGHT;
        let x = work_area.x + (work_area.width - width) / 2.0;
        let y = (work_area.y + work_area.height * 0.18)
            .min((work_area.bottom() - height).max(work_area.y));
        let rect = Rect::new(x, y, width, height);
        let query_rect = Rect::new(
            SEARCH_PANEL_PADDING,
            SEARCH_PANEL_PADDING,
            width - SEARCH_PANEL_PADDING * 2.0,
            SEARCH_QUERY_HEIGHT,
        );
        let mut row_rects = Vec::with_capacity(rows);
        let mut row_y = SEARCH_PANEL_PADDING + SEARCH_QUERY_HEIGHT;
        for _ in 0..rows {
            row_rects.push(Rect::new(
                SEARCH_PANEL_PADDING,
                row_y,
                width - SEARCH_PANEL_PADDING * 2.0,
                SEARCH_ROW_HEIGHT,
            ));
            row_y += SEARCH_ROW_HEIGHT;
        }
        let footer_rect = Rect::new(
            SEARCH_PANEL_PADDING,
            row_y,
            width - SEARCH_PANEL_PADDING * 2.0,
            SEARCH_FOOTER_HEIGHT,
        );
        SearchPanelLayout {
            rect,
            query_rect,
            row_rects,
            footer_rect,
        }
    }

    /// Which result row is under a panel-relative pointer position.
    pub fn hit_test(&self, px: f32, py: f32) -> Option<usize> {
        self.row_rects.iter().position(|r| r.contains(px, py))
    }
}

/// Glyph shown on a result tile when no real icon exists yet.
pub fn kind_glyph(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::App => "Ap",
        EntryKind::File => "Fi",
        EntryKind::Folder => "Fo",
        EntryKind::Setting => "Se",
        EntryKind::Action => "Ak",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, title: &str, kind: EntryKind, keywords: &[&str]) -> SearchEntry {
        SearchEntry::new(id, title, kind).with_keywords(keywords)
    }

    /// Fixture resembling a real machine, for the 20 recorded queries
    /// (also listed in docs/SEARCH-QUERIES.md).
    fn fixture() -> Vec<SearchEntry> {
        vec![
            entry(
                "app.explorer",
                "Berkas",
                EntryKind::App,
                &["file explorer", "folder", "explorer"],
            ),
            entry(
                "app.notepad",
                "Catatan",
                EntryKind::App,
                &["notepad", "notes", "memo"],
            ),
            entry(
                "app.calculator",
                "Kalkulator",
                EntryKind::App,
                &["calculator", "calc", "hitung"],
            ),
            entry(
                "app.settings",
                "Pengaturan",
                EntryKind::App,
                &["settings", "sistem", "system", "preferences"],
            ),
            entry(
                "app.vscode",
                "Visual Studio Code",
                EntryKind::App,
                &["vscode", "code", "editor"],
            ),
            entry(
                "app.chrome",
                "Google Chrome",
                EntryKind::App,
                &["browser", "internet", "web"],
            ),
            entry(
                "app.spotify",
                "Spotify",
                EntryKind::App,
                &["musik", "music", "lagu"],
            ),
            entry(
                "folder.downloads",
                "Unduhan",
                EntryKind::Folder,
                &["downloads", "download"],
            ),
            entry(
                "folder.documents",
                "Dokumen",
                EntryKind::Folder,
                &["documents", "document"],
            ),
            entry(
                "folder.desktop",
                "Desktop",
                EntryKind::Folder,
                &["meja", "layar utama"],
            ),
            entry(
                "setting.wifi",
                "Wi-Fi",
                EntryKind::Setting,
                &["jaringan", "network", "internet", "nirkabel"],
            ),
            entry(
                "setting.bluetooth",
                "Bluetooth",
                EntryKind::Setting,
                &["bluetooth", "nirkabel", "perangkat"],
            ),
            entry(
                "setting.display",
                "Layar",
                EntryKind::Setting,
                &["display", "monitor", "kecerahan", "brightness"],
            ),
            entry(
                "setting.update",
                "Pembaruan Windows",
                EntryKind::Setting,
                &["windows update", "update", "pembaruan"],
            ),
            entry(
                "action.theme",
                "Tema Gelap",
                EntryKind::Action,
                &["dark theme", "tema", "terang", "gelap", "tampilan"],
            ),
            entry(
                "action.quit",
                "Keluar dari Zylunara",
                EntryKind::Action,
                &["quit", "exit", "tutup"],
            ),
            entry(
                "file.laporan",
                "laporan-akhir.pdf",
                EntryKind::File,
                &["pdf", "dokumen"],
            ),
            entry("file.resume", "Résumé.pdf", EntryKind::File, &["pdf"]),
            entry(
                "app.terminal",
                "Terminal",
                EntryKind::App,
                &["powershell", "cmd", "konsol", "console"],
            ),
            entry(
                "app.paint",
                "Paint",
                EntryKind::App,
                &["gambar", "drawing", "lukis"],
            ),
        ]
    }

    #[test]
    fn twenty_recorded_queries_top_hit() {
        let entries = fixture();
        let cases: [(&str, &str); 20] = [
            ("pengaturan", "app.settings"),
            ("settings", "app.settings"),
            ("berkas", "app.explorer"),
            ("explorer", "app.explorer"),
            ("kalkulator", "app.calculator"),
            ("calc", "app.calculator"),
            ("wifi", "setting.wifi"),
            ("jaringan", "setting.wifi"),
            ("bluetooth", "setting.bluetooth"),
            ("unduhan", "folder.downloads"),
            ("downloads", "folder.downloads"),
            ("visual code", "app.vscode"),
            ("vscode", "app.vscode"),
            ("catatan", "app.notepad"),
            ("notepad", "app.notepad"),
            ("tema gelap", "action.theme"),
            ("update", "setting.update"),
            ("layar", "setting.display"),
            ("musik", "app.spotify"),
            ("laporan", "file.laporan"),
        ];
        for (query, expected) in cases {
            let results = rank(query, &entries, MAX_RESULTS);
            assert_eq!(
                results.first().map(|(e, _)| e.id.as_str()),
                Some(expected),
                "query {query:?}"
            );
        }
    }

    #[test]
    fn empty_query_shows_suggestions_in_order() {
        let session = SearchSession::new(
            fixture(),
            vec![
                "app.explorer".to_string(),
                "app.settings".to_string(),
                "missing.id".to_string(),
            ],
        );
        let ids: Vec<&str> = session.results().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["app.explorer", "app.settings"]);
        assert_eq!(
            session.selected_entry().map(|e| e.id.as_str()),
            Some("app.explorer")
        );
    }

    #[test]
    fn typing_backspace_and_selection_wrap() {
        let mut session = SearchSession::new(fixture(), vec![]);
        for c in "peng".chars() {
            assert!(session.push_char(c));
        }
        assert_eq!(session.query(), "peng");
        assert_eq!(session.selected_index(), 0);
        let count = session.result_count();
        assert!(count >= 1);
        session.move_up();
        assert_eq!(session.selected_index(), count - 1, "wraps to last");
        session.move_down();
        assert_eq!(session.selected_index(), 0, "wraps to first");
        assert!(session.backspace());
        assert_eq!(session.query(), "pen");
        assert_eq!(session.selected_index(), 0, "query change resets selection");
        // Control chars never enter the query.
        assert!(!session.push_char('\u{1}'));
        assert!(!session.push_char('\n'));
    }

    #[test]
    fn delete_word_and_query_cap() {
        let mut session = SearchSession::new(fixture(), vec![]);
        session.set_query("visual studio code");
        assert!(session.delete_word());
        assert_eq!(session.query(), "visual studio ");
        assert!(session.delete_word());
        assert_eq!(session.query(), "visual ");
        session.set_query(&"a".repeat(1000));
        assert_eq!(session.query().chars().count(), MAX_QUERY_CHARS);
        session.clear();
        assert!(session.is_empty_query());
        assert!(!session.backspace());
    }

    #[test]
    fn select_bounds_checked() {
        let mut session = SearchSession::new(fixture(), vec!["app.explorer".to_string()]);
        assert!(session.select(0));
        assert!(!session.select(99));
        session.set_query("zzzzqq");
        assert_eq!(session.result_count(), 0);
        assert_eq!(session.selected_entry(), None);
        session.move_down();
        session.move_up();
    }

    #[test]
    fn panel_layout_centered_and_hit_test() {
        let work = Rect::new(0.0, 32.0, 1920.0, 1016.0);
        let layout = SearchPanelLayout::layout(work, 8);
        assert_eq!(layout.rect.width, SEARCH_PANEL_WIDTH);
        assert!((layout.rect.center_x() - 960.0).abs() < 0.01);
        assert_eq!(layout.row_rects.len(), 8);
        let row = layout.row_rects[2];
        assert_eq!(layout.hit_test(row.center_x(), row.y + 2.0), Some(2));
        assert_eq!(layout.hit_test(1.0, 1.0), None);
        // Narrow work area: panel shrinks instead of overflowing.
        let narrow = SearchPanelLayout::layout(Rect::new(0.0, 0.0, 500.0, 800.0), 3);
        assert!(narrow.rect.width <= 468.0);
        assert_eq!(narrow.row_rects.len(), 3);
    }

    #[test]
    fn refresh_gate_throttles() {
        let mut gate = RefreshGate::new(INDEX_REFRESH_MIN_SECONDS);
        assert!(gate.should_refresh(0.0));
        gate.mark_refreshed(0.0);
        assert!(!gate.should_refresh(30.0));
        assert!(gate.should_refresh(61.0));
    }

    #[test]
    fn index_policy_predicates() {
        assert!(index_skip_name(".git"));
        assert!(index_skip_name("node_modules"));
        assert!(index_skip_name("AppData"));
        assert!(!index_skip_name("Dokumen"));
        assert!(is_uninstaller_title("Uninstall Spotify"));
        assert!(!is_uninstaller_title("Spotify"));
    }

    #[test]
    fn dedupe_keeps_first_and_drops_empty() {
        let entries = vec![
            entry("a", "Spotify", EntryKind::App, &[]),
            entry("b", "spotify", EntryKind::App, &[]),
            entry("c", "  ", EntryKind::App, &[]),
            entry("d", "Chrome", EntryKind::App, &[]),
        ];
        let deduped = dedupe_entries(entries);
        let ids: Vec<&str> = deduped.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["a", "d"]);
    }

    #[test]
    fn scrolling_window_follows_selection() {
        let entries: Vec<SearchEntry> = (0..30)
            .map(|i| {
                entry(
                    &format!("app.{i}"),
                    &format!("App {i:02}"),
                    EntryKind::App,
                    &[],
                )
            })
            .collect();
        let mut session = SearchSession::new(entries, Vec::new());
        session.set_query("app");
        assert_eq!(session.result_count(), 30);
        assert_eq!(session.visible_results().1.len(), MAX_VISIBLE_RESULTS);
        for _ in 0..10 {
            session.move_down();
        }
        assert_eq!(session.selected_index(), 10);
        assert_eq!(session.scroll_offset(), 3);
        assert_eq!(session.visible_results().0, 3);
        session.page_down();
        assert_eq!(session.selected_index(), 18);
        session.scroll_by(100);
        assert_eq!(session.scroll_offset(), 22);
        assert!(session.selected_index() >= session.scroll_offset());
        session.move_up();
        session.set_query("app 01");
        assert_eq!(session.scroll_offset(), 0);
    }

    #[test]
    fn suggestions_order_by_usage() {
        let entries = vec![
            entry("app.a", "Alpha", EntryKind::App, &[]),
            entry("app.b", "Beta", EntryKind::App, &[]),
        ];
        let mut usage = UsageStats::new();
        usage.record("app.b", 1_000);
        let session = SearchSession::new_with_usage(
            entries,
            vec!["app.a".into(), "app.b".into()],
            usage,
            1_100,
        );
        assert_eq!(session.results()[0].id, "app.b");
    }
}
