//! Search ranking for the Spotlight-like launcher.
//!
//! Deliberately small and explainable: exact/prefix/substring matches beat
//! subsequence ("fuzzy") matches, title matches beat keyword matches, and
//! shorter titles win ties. No index structures yet — ranking a few
//! thousand entries linearly is fine, and the platform layer can add an
//! index later without changing these scoring rules.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    App,
    File,
    Folder,
    Setting,
    Action,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchEntry {
    pub id: String,
    pub title: String,
    pub subtitle: String,
    pub keywords: Vec<String>,
    pub kind: EntryKind,
}

impl SearchEntry {
    pub fn new(id: impl Into<String>, title: impl Into<String>, kind: EntryKind) -> Self {
        SearchEntry {
            id: id.into(),
            title: title.into(),
            subtitle: String::new(),
            keywords: Vec::new(),
            kind,
        }
    }

    pub fn with_keywords(mut self, keywords: &[&str]) -> Self {
        self.keywords = keywords.iter().map(|k| k.to_string()).collect();
        self
    }
}

/// Lowercase + fold common Latin diacritics, so "resume" finds
/// "Résumé.pdf". Small hand table; core stays zero-dependency.
fn normalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.trim().chars() {
        for lower in c.to_lowercase() {
            match lower {
                'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' => out.push('a'),
                'è' | 'é' | 'ê' | 'ë' => out.push('e'),
                'ì' | 'í' | 'î' | 'ï' => out.push('i'),
                'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' => out.push('o'),
                'ù' | 'ú' | 'û' | 'ü' => out.push('u'),
                'ý' | 'ÿ' => out.push('y'),
                'ñ' => out.push('n'),
                'ç' => out.push('c'),
                'ß' => out.push_str("ss"),
                other => out.push(other),
            }
        }
    }
    out
}

/// Small kind prior: apps/settings beat files on near-ties, never
/// enough to beat an exact title match elsewhere (exact = 1000).
fn kind_bonus(kind: EntryKind) -> i32 {
    match kind {
        EntryKind::App => 40,
        EntryKind::Setting | EntryKind::Action => 30,
        EntryKind::Folder => 10,
        EntryKind::File => 0,
    }
}

/// True if every char of `query` appears in `text` in order (not
/// necessarily adjacent). Both must already be normalized.
fn is_subsequence(query: &str, text: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|q| chars.by_ref().any(|t| t == q))
}

/// Score one text field against the query. `None` = no match at all.
fn score_field(query: &str, field: &str) -> Option<i32> {
    if query.is_empty() || field.is_empty() {
        return None;
    }
    if field == query {
        return Some(1000);
    }
    if field.starts_with(query) {
        // Prefer shorter completions: "dock" beats "docker-desktop".
        return Some(800 - (field.len() - query.len()).min(100) as i32);
    }
    // Word-boundary prefix, e.g. query "set" in "system settings".
    if field
        .split(|c: char| !c.is_alphanumeric())
        .any(|word| word.starts_with(query))
    {
        return Some(650);
    }
    if field.contains(query) {
        return Some(500);
    }
    if is_subsequence(query, field) {
        // Tighter subsequence (fewer skipped chars) scores higher.
        let slack = field.len().saturating_sub(query.len()).min(200) as i32;
        return Some(300 - slack);
    }
    None
}

fn score_one(query: &str, entry: &SearchEntry) -> Option<i32> {
    let title = score_field(query, &normalize(&entry.title));
    let subtitle = score_field(query, &normalize(&entry.subtitle)).map(|s| s - 150);
    let keyword = entry
        .keywords
        .iter()
        .filter_map(|k| score_field(query, &normalize(k)))
        .max()
        .map(|s| s - 200);
    [title, subtitle, keyword].into_iter().flatten().max()
}

/// Score an entry; title matches count full, subtitle/keywords at a
/// discount so a title hit always outranks a keyword-only hit.
/// Multi-word queries ("visual code") require every token to match
/// somewhere; the full phrase matching adds a bonus on top.
pub fn score(query: &str, entry: &SearchEntry) -> Option<i32> {
    let query = normalize(query);
    if query.is_empty() {
        return None;
    }
    let tokens: Vec<&str> = query.split_whitespace().collect();
    let base = if tokens.len() <= 1 {
        score_one(&query, entry)?
    } else {
        let mut total = 0;
        for token in &tokens {
            total += score_one(token, entry)?;
        }
        // Average token score keeps multi-word results comparable to
        // single-word ones; a full-phrase hit is a strong signal.
        let phrase_bonus = score_one(&query, entry).map(|s| s / 4).unwrap_or(0);
        total / tokens.len() as i32 + phrase_bonus
    };
    Some(base + kind_bonus(entry.kind))
}

/// Rank entries for `query`, best first, at most `limit` results.
/// Ties keep the caller's order (stable), so the platform layer can feed
/// recently-used apps first and have that respected.
pub fn rank<'a>(
    query: &str,
    entries: &'a [SearchEntry],
    limit: usize,
) -> Vec<(&'a SearchEntry, i32)> {
    let mut scored: Vec<(usize, &SearchEntry, i32)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| score(query, entry).map(|s| (i, entry, s)))
        .collect();
    scored.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, entry, s)| (entry, s))
        .collect()
}

/// Launch-usage statistics for ordering: per-entry launch count and
/// last-launch unix time. The bonus is deliberately capped (max
/// ~120) so usage can reorder near-ties and suggestions but can
/// never beat an exact/prefix title match (700+) with a fuzzy hit.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UsageStats {
    entries: std::collections::HashMap<String, (u32, i64)>,
}

pub const MAX_USAGE_ENTRIES: usize = 500;
pub const MAX_USAGE_COUNT: u32 = 10_000;

impl UsageStats {
    pub fn new() -> Self {
        UsageStats::default()
    }

    pub fn record(&mut self, id: &str, now_unix: i64) {
        if id.is_empty() || id.len() > 512 || id.chars().any(|c| c.is_control()) {
            return;
        }
        if !self.entries.contains_key(id) && self.entries.len() >= MAX_USAGE_ENTRIES {
            // Evict the least recently used entry.
            if let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, last))| *last)
                .map(|(id, _)| id.clone())
            {
                self.entries.remove(&oldest);
            }
        }
        let entry = self.entries.entry(id.to_string()).or_insert((0, 0));
        entry.0 = entry.0.saturating_add(1).min(MAX_USAGE_COUNT);
        entry.1 = now_unix;
    }

    pub fn count(&self, id: &str) -> u32 {
        self.entries.get(id).map(|(count, _)| *count).unwrap_or(0)
    }

    pub fn bonus(&self, id: &str, now_unix: i64) -> i32 {
        let Some((count, last)) = self.entries.get(id) else {
            return 0;
        };
        let count_bonus = (*count).min(40) as i32 * 2;
        let age = now_unix.saturating_sub(*last);
        let recency_bonus = if age < 0 {
            0
        } else if age < 86_400 {
            40
        } else if age < 7 * 86_400 {
            25
        } else if age < 30 * 86_400 {
            10
        } else {
            0
        };
        count_bonus + recency_bonus
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Serialize as `id<TAB>count<TAB>last_unix` lines, most recent
    /// first. Ids with tabs/control characters are never recorded,
    /// so the format needs no escaping.
    pub fn to_text(&self) -> String {
        let mut rows: Vec<(&String, &(u32, i64))> = self.entries.iter().collect();
        rows.sort_by(|a, b| b.1 .1.cmp(&a.1 .1).then(a.0.cmp(b.0)));
        let mut out = String::new();
        for (id, (count, last)) in rows.into_iter().take(MAX_USAGE_ENTRIES) {
            out.push_str(&format!("{id}\t{count}\t{last}\n"));
        }
        out
    }

    /// Parse usage text. Malformed lines are skipped and counted as
    /// warnings; the caller must not overwrite a file that produced
    /// warnings (it may be a newer format or user-edited).
    pub fn parse_text(text: &str) -> (UsageStats, usize) {
        let mut stats = UsageStats::new();
        let mut warnings = 0usize;
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let mut parts = line.split('\t');
            let parsed = (|| {
                let id = parts.next()?;
                let count: u32 = parts.next()?.parse().ok()?;
                let last: i64 = parts.next()?.parse().ok()?;
                if parts.next().is_some()
                    || id.is_empty()
                    || id.len() > 512
                    || id.chars().any(|c| c.is_control())
                    || count == 0
                    || count > MAX_USAGE_COUNT
                {
                    return None;
                }
                Some((id.to_string(), count, last))
            })();
            match parsed {
                Some((id, count, last)) => {
                    if stats.entries.len() < MAX_USAGE_ENTRIES {
                        stats.entries.insert(id, (count, last));
                    }
                }
                None => warnings += 1,
            }
        }
        (stats, warnings)
    }
}

/// Rank with usage bonus added. Exact matches still win: the bonus
/// cap is far below the exact/prefix score gap.
pub fn rank_with_usage<'a>(
    query: &str,
    entries: &'a [SearchEntry],
    limit: usize,
    usage: &UsageStats,
    now_unix: i64,
) -> Vec<(&'a SearchEntry, i32)> {
    let mut scored: Vec<(usize, &SearchEntry, i32)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, entry)| {
            score(query, entry).map(|s| (i, entry, s + usage.bonus(&entry.id, now_unix)))
        })
        .collect();
    scored.sort_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    scored
        .into_iter()
        .take(limit)
        .map(|(_, entry, s)| (entry, s))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<SearchEntry> {
        vec![
            SearchEntry::new("app.files", "Berkas", EntryKind::App).with_keywords(&[
                "finder",
                "file manager",
                "folder",
            ]),
            SearchEntry::new("app.settings", "Pengaturan Sistem", EntryKind::App)
                .with_keywords(&["settings", "preferences"]),
            SearchEntry::new("app.dock", "Dock", EntryKind::Setting),
            SearchEntry::new("app.docker", "Docker Desktop", EntryKind::App),
            SearchEntry::new("app.notes", "Catatan", EntryKind::App)
                .with_keywords(&["notes", "memo"]),
        ]
    }

    #[test]
    fn exact_and_prefix_beat_fuzzy() {
        let all = entries();
        let results = rank("dock", &all, 10);
        let ids: Vec<&str> = results.iter().map(|(e, _)| e.id.as_str()).collect();
        assert_eq!(ids[0], "app.dock");
        assert_eq!(ids[1], "app.docker");
    }

    #[test]
    fn keyword_match_finds_app_by_alias() {
        let all = entries();
        let results = rank("finder", &all, 10);
        assert_eq!(results[0].0.id, "app.files");
    }

    #[test]
    fn word_boundary_and_case_insensitive() {
        let all = entries();
        let results = rank("SISTEM", &all, 10);
        assert_eq!(results[0].0.id, "app.settings");
    }

    #[test]
    fn subsequence_matches_abbreviations() {
        // "pgtrn" is a subsequence of "pengaturan".
        let all = entries();
        let results = rank("pgtrn", &all, 10);
        assert!(results.iter().any(|(e, _)| e.id == "app.settings"));
    }

    #[test]
    fn no_match_and_empty_query_return_nothing() {
        assert!(rank("zzzzqq", &entries(), 10).is_empty());
        assert!(rank("   ", &entries(), 10).is_empty());
        assert!(rank("dock", &entries(), 0).is_empty());
    }

    #[test]
    fn limit_is_respected() {
        assert!(rank("a", &entries(), 2).len() <= 2);
    }

    #[test]
    fn multi_token_query_matches_across_words() {
        let all = vec![
            SearchEntry::new("app.vscode", "Visual Studio Code", EntryKind::App),
            SearchEntry::new("app.vs", "Visual Studio", EntryKind::App),
            SearchEntry::new("file.code", "code-notes.txt", EntryKind::File),
        ];
        let results = rank("visual code", &all, 10);
        assert_eq!(results[0].0.id, "app.vscode");
        // Every token must match: "Visual Studio" has no "code".
        assert!(results.iter().all(|(e, _)| e.id != "app.vs"));
    }

    #[test]
    fn diacritics_fold() {
        let all = vec![SearchEntry::new(
            "file.resume",
            "Résumé.pdf",
            EntryKind::File,
        )];
        assert_eq!(rank("resume", &all, 10)[0].0.id, "file.resume");
    }

    #[test]
    fn kind_bonus_breaks_near_ties_for_apps() {
        let all = vec![
            SearchEntry::new("file.pengaturan", "pengaturan.txt", EntryKind::File),
            SearchEntry::new("app.pengaturan", "Pengaturan", EntryKind::App),
        ];
        assert_eq!(rank("pengaturan", &all, 10)[0].0.id, "app.pengaturan");
    }

    #[test]
    fn usage_bonus_reorders_near_ties_not_exact() {
        let all = vec![
            SearchEntry::new("app.dock", "Dock", EntryKind::Setting),
            SearchEntry::new("app.docker", "Docker Desktop", EntryKind::App),
            SearchEntry::new("file.dock", "dock-notes.txt", EntryKind::File),
        ];
        let mut usage = UsageStats::new();
        for _ in 0..50 {
            usage.record("app.docker", 1_000_000);
        }
        let results = rank_with_usage("dock", &all, 10, &usage, 1_000_100);
        // Exact title still first despite heavy Docker usage.
        assert_eq!(results[0].0.id, "app.dock");
        assert!(usage.bonus("app.docker", 1_000_100) <= 120);
    }

    #[test]
    fn usage_text_roundtrip_and_warnings() {
        let mut usage = UsageStats::new();
        usage.record("app.terminal", 123);
        usage.record("app.terminal", 456);
        usage.record("bad\tid", 789);
        assert_eq!(usage.count("app.terminal"), 2);
        assert_eq!(usage.len(), 1);
        let (parsed, warnings) = UsageStats::parse_text(&usage.to_text());
        assert_eq!(warnings, 0);
        assert_eq!(parsed.count("app.terminal"), 2);
        let (_, warnings) = UsageStats::parse_text("garbage line\napp.x\t0\t1\n");
        assert_eq!(warnings, 2);
    }
}
