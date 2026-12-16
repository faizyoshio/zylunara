//! Notes model (Phase 7): metadata, titles, index text, search, autosave.
//!
//! Core never touches the file system. The platform layer owns where note
//! bodies live (one file per note, named by [`NoteMeta::id`]) and where the
//! index text produced by [`serialize_notes_index`] is stored; this module
//! only decides the pure rules: how a title is derived from a body, how ids
//! are minted, how the index is written/read back leniently, how notes sort
//! and rank in search, and when a debounced autosave is due.
//!
//! Bodies are plain text / light Markdown. There is deliberately no stored
//! title field: the title is always [`title_from_body`], so it can never
//! drift out of sync with the body. An empty title is returned as `""` and
//! the caller substitutes its localized fallback (e.g. "Catatan baru").

use crate::search::{score as search_score, EntryKind, SearchEntry};
use std::cmp::Ordering;
use std::collections::HashSet;

/// Current notes-index format version written by [`serialize_notes_index`].
pub const NOTES_INDEX_VERSION: u32 = 1;

/// Maximum title length in chars (Unicode scalar values), ellipsis included.
pub const TITLE_MAX_CHARS: usize = 80;

/// Longest an [`AutosaveGate`] stays dirty under continuous typing before
/// [`AutosaveGate::should_save`] fires anyway, so a long writing session
/// without a pause still reaches disk. Never shortens a longer debounce
/// the caller asked for.
pub const AUTOSAVE_MAX_WAIT_MS: i64 = 10_000;

/// Largest note body the platform layer will read *or write*, in
/// bytes. Read cap, editor limit, and save guard all derive from
/// this one number so the app can never write a body it would refuse
/// to read back (audit H1): a body that fails the read cap must be
/// opened read-only, never replaced with an empty editor buffer.
pub const NOTE_BODY_MAX_BYTES: usize = 4 * 1024 * 1024;

/// A note body as loaded by the platform layer. The distinction
/// between the variants is the audit-H1 fix: `Loaded("")` is a
/// genuinely empty note that may be edited and saved, while
/// `Unreadable` means the file on disk could not be read (over
/// [`NOTE_BODY_MAX_BYTES`], not UTF-8, locked, I/O error) and its
/// real content is unknown — it must be shown read-only and never
/// autosaved over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteBody {
    Loaded(String),
    Unreadable,
}

impl NoteBody {
    /// The body text, or `""` for an unreadable body (display/search
    /// fallback only — never write this back for `Unreadable`).
    pub fn text(&self) -> &str {
        match self {
            NoteBody::Loaded(text) => text,
            NoteBody::Unreadable => "",
        }
    }

    pub fn is_unreadable(&self) -> bool {
        matches!(self, NoteBody::Unreadable)
    }

    /// True when this body may be edited and saved.
    pub fn is_editable(&self) -> bool {
        matches!(self, NoteBody::Loaded(_))
    }
}

impl Default for NoteBody {
    fn default() -> Self {
        NoteBody::Loaded(String::new())
    }
}

/// Metadata for one note. The body itself lives outside core, keyed by `id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteMeta {
    /// Filesystem-safe unique id; see [`make_note_id`] / [`is_valid_note_id`].
    pub id: String,
    pub pinned: bool,
    /// Creation time, milliseconds since the Unix epoch.
    pub created_ms: i64,
    /// Last edit (or trash/restore) time, milliseconds since the Unix epoch.
    pub updated_ms: i64,
    pub trashed: bool,
}

impl NoteMeta {
    /// A fresh, unpinned, non-trashed note created and updated at `now_ms`.
    pub fn new(id: impl Into<String>, now_ms: i64) -> Self {
        NoteMeta {
            id: id.into(),
            pinned: false,
            created_ms: now_ms,
            updated_ms: now_ms,
            trashed: false,
        }
    }

    /// Record an edit at `now_ms`. Monotonic: a clock that jumped backwards
    /// never moves `updated_ms` earlier (that would scramble sort order).
    pub fn touch(&mut self, now_ms: i64) {
        self.updated_ms = self.updated_ms.max(now_ms);
    }
}

/// Derive a display title from a note body: the first non-empty line, with
/// Markdown heading markers (`#`, `##`, … and a closing `##`) stripped and
/// internal whitespace collapsed to single spaces. Truncated to
/// [`TITLE_MAX_CHARS`] chars with a trailing `…` when longer.
///
/// Returns `""` for an empty / whitespace-only / headings-only body; the
/// caller supplies the localized fallback label.
pub fn title_from_body(body: &str) -> String {
    for line in body.lines() {
        let mut text = line.trim();
        // Strip a leading run of '#'s only when it is a heading marker:
        // followed by whitespace or end-of-line, so "#hashtag" stays intact.
        let hashes = text.chars().take_while(|c| *c == '#').count();
        if hashes > 0 {
            let rest = &text[hashes..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                text = rest.trim();
                // Closing ATX sequence: "# Judul ##" -> "Judul".
                let trimmed = text.trim_end_matches('#');
                if trimmed.len() < text.len()
                    && (trimmed.is_empty() || trimmed.ends_with(char::is_whitespace))
                {
                    text = trimmed.trim_end();
                }
            }
        }
        if text.is_empty() {
            continue;
        }
        let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.chars().count() <= TITLE_MAX_CHARS {
            return collapsed;
        }
        let mut out: String = collapsed.chars().take(TITLE_MAX_CHARS - 1).collect();
        // Avoid "kata …" with a dangling space before the ellipsis.
        while out.ends_with(' ') {
            out.pop();
        }
        out.push('…');
        return out;
    }
    String::new()
}

/// Mint a filesystem-safe, unique, roughly time-sortable note id:
/// `note-<created_ms:013>-<seq:010>`, e.g. `note-1798000000000-0000000003`.
///
/// `seq` is the caller's per-process (or persisted) counter that makes ids
/// unique within the same millisecond; different `(created_ms, seq)` pairs
/// always produce different ids. Negative timestamps clamp to 0.
pub fn make_note_id(created_ms: i64, seq: u32) -> String {
    format!("note-{:013}-{:010}", created_ms.max(0), seq)
}

/// The `seq` component of an id minted by [`make_note_id`], or `None`
/// for ids in any other shape (hand-imported notes).
pub fn note_id_seq(id: &str) -> Option<u32> {
    let rest = id.strip_prefix("note-")?;
    let (_, seq) = rest.rsplit_once('-')?;
    if seq.is_empty() || !seq.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    seq.parse::<u32>().ok()
}

/// Where a fresh process should start its id sequence: one past the
/// largest `seq` already present, so a restart (or a backwards
/// system clock) cannot re-mint an existing id (audit M9). Returns 0
/// when no existing id carries a sequence.
pub fn initial_note_seq<'a>(existing_ids: impl IntoIterator<Item = &'a str>) -> u32 {
    existing_ids
        .into_iter()
        .filter_map(note_id_seq)
        .max()
        .map(|max| max.saturating_add(1))
        .unwrap_or(0)
}

/// Mint the next note id, advancing `seq` until the id is not in
/// `taken`. The collision check is the load-bearing part (audit M9):
/// even with a backwards clock, an imported future index, or a
/// same-millisecond burst after restart, the returned id never
/// equals an existing note's id, so creating the note can never
/// truncate an old body file. `seq` is left one past the value used.
pub fn mint_note_id(created_ms: i64, seq: &mut u32, taken: &HashSet<String>) -> String {
    loop {
        let candidate = make_note_id(created_ms, *seq);
        *seq = seq.saturating_add(1);
        if !taken.contains(&candidate) {
            return candidate;
        }
        // Saturating seq at u32::MAX would loop forever on the same
        // candidate; step the timestamp instead. Practically
        // unreachable (4 billion notes in one process), but the loop
        // must be provably terminating.
        if *seq == u32::MAX {
            return make_note_id(created_ms.saturating_add(1), *seq);
        }
    }
}

/// True if `id` is safe to use verbatim as a file name on Windows and POSIX:
/// non-empty, at most 128 chars of `[A-Za-z0-9._-]`, not `.`/`..`, not
/// starting or ending with `.`, and not a reserved Windows device name
/// (`CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9`, `LPT1`–`LPT9`, with or
/// without an extension).
pub fn is_valid_note_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 128 || id.starts_with('.') || id.ends_with('.') {
        return false;
    }
    if !id
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
    {
        return false;
    }
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") {
        return false;
    }
    let bytes = stem.as_bytes();
    !(bytes.len() == 4
        && (stem.starts_with("COM") || stem.starts_with("LPT"))
        && matches!(bytes[3], b'1'..=b'9'))
}

// ---------------------------------------------------------------------------
// Index text
// ---------------------------------------------------------------------------

/// Result of [`parse_notes_index`]: the notes that could be read, plus one
/// human-readable warning per problem line (Indonesian, like settings).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParsedNotesIndex {
    pub notes: Vec<NoteMeta>,
    pub warnings: Vec<String>,
}

/// Percent-encode an id so any string survives one index line. Ids from
/// [`make_note_id`] pass through unchanged.
fn encode_id(id: &str) -> String {
    let mut out = String::with_capacity(id.len());
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Inverse of [`encode_id`]. A `%` not followed by two hex digits is kept
/// literally (hand-edited files); `None` only if the decoded bytes are not
/// valid UTF-8.
fn decode_id(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex_pair = if bytes[i] == b'%' && i + 2 < bytes.len() {
            match (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                (Some(hi), Some(lo)) => Some((hi * 16 + lo) as u8),
                _ => None,
            }
        } else {
            None
        };
        if let Some(byte) = hex_pair {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Serialize the index as versioned, hand-editable text, preserving the
/// caller's order (sort first with [`sort_notes`] if a sorted file is
/// wanted):
///
/// ```text
/// # Indeks catatan Zylunara — boleh diedit tangan.
/// version = 1
/// note id=note-1798000000000-0000000001 pinned=true created_ms=1798000000000 updated_ms=1798000005000 trashed=false
/// ```
pub fn serialize_notes_index(notes: &[NoteMeta]) -> String {
    let mut out = String::from(
        "# Indeks catatan Zylunara — boleh diedit tangan.\n\
         # Baris rusak diabaikan saat dibaca, catatan lain tetap aman.\n",
    );
    out.push_str(&format!("version = {NOTES_INDEX_VERSION}\n"));
    for note in notes {
        out.push_str(&format!(
            "note id={} pinned={} created_ms={} updated_ms={} trashed={}\n",
            encode_id(&note.id),
            note.pinned,
            note.created_ms,
            note.updated_ms,
            note.trashed,
        ));
    }
    out
}

fn parse_bool(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" => Some(true),
        "false" | "0" | "no" => Some(false),
        _ => None,
    }
}

/// Parse index text leniently — this file may be hand-edited or partially
/// written by a crash, and one bad line must never lose the rest:
///
/// - blank lines and `#` comments are ignored;
/// - a missing `version = N` warns and assumes version 1; a newer version
///   warns but known fields are still read (forward compatibility);
/// - note lines are `note key=value …` in any field order; a bare first
///   token (`note <id> pinned=true …`) is accepted as the id;
/// - missing `pinned`/`trashed` default to `false`, missing `created_ms`
///   to 0, missing `updated_ms` to `created_ms`;
/// - unknown keys warn but keep the note; a malformed value, a missing or
///   empty id, or an undecodable id skips that note with a warning;
/// - duplicate ids keep the first occurrence and warn about the rest;
/// - `updated_ms < created_ms` is repaired to `created_ms` with a warning.
///
/// Nothing here panics on hostile input.
pub fn parse_notes_index(input: &str) -> ParsedNotesIndex {
    let mut notes: Vec<NoteMeta> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut saw_version = false;

    for (index, raw_line) in input.lines().enumerate() {
        let line_no = index + 1;
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }

        // `version = 1` / `version=1`
        if let Some(rest) = line.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(value) = rest.strip_prefix('=') {
                saw_version = true;
                match value.trim().parse::<u32>() {
                    Ok(v) if v > NOTES_INDEX_VERSION => warnings.push(format!(
                        "baris {line_no}: versi indeks {v} lebih baru dari yang didukung \
                         ({NOTES_INDEX_VERSION}), field yang dikenal tetap dibaca"
                    )),
                    Ok(_) => {}
                    Err(_) => warnings.push(format!(
                        "baris {line_no}: versi indeks tidak valid, dianggap {NOTES_INDEX_VERSION}"
                    )),
                }
                continue;
            }
        }

        let Some(rest) = line.strip_prefix("note") else {
            warnings.push(format!("baris {line_no}: baris tidak dikenal, diabaikan"));
            continue;
        };
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            warnings.push(format!("baris {line_no}: baris tidak dikenal, diabaikan"));
            continue;
        }

        let mut id: Option<String> = None;
        let mut pinned = false;
        let mut trashed = false;
        let mut created_ms: Option<i64> = None;
        let mut updated_ms: Option<i64> = None;
        let mut corrupt = false;

        for token in rest.split_whitespace() {
            let Some((key, value)) = token.split_once('=') else {
                // Bare token: accepted as the id if we do not have one yet.
                if id.is_none() {
                    id = Some(token.to_string());
                } else {
                    warnings.push(format!(
                        "baris {line_no}: token '{token}' tidak dikenal, diabaikan"
                    ));
                }
                continue;
            };
            match key {
                "id" => {
                    if id.is_some() {
                        warnings.push(format!(
                            "baris {line_no}: id ganda dalam satu baris, yang terakhir dipakai"
                        ));
                    }
                    id = Some(value.to_string());
                }
                "pinned" | "trashed" => match parse_bool(value) {
                    Some(parsed) => {
                        if key == "pinned" {
                            pinned = parsed;
                        } else {
                            trashed = parsed;
                        }
                    }
                    None => {
                        warnings.push(format!(
                            "baris {line_no}: nilai {key}='{value}' tidak valid, catatan dilewati"
                        ));
                        corrupt = true;
                    }
                },
                "created_ms" | "updated_ms" => match value.parse::<i64>() {
                    Ok(parsed) => {
                        if key == "created_ms" {
                            created_ms = Some(parsed);
                        } else {
                            updated_ms = Some(parsed);
                        }
                    }
                    Err(_) => {
                        warnings.push(format!(
                            "baris {line_no}: nilai {key}='{value}' bukan angka, catatan dilewati"
                        ));
                        corrupt = true;
                    }
                },
                _ => warnings.push(format!(
                    "baris {line_no}: field '{key}' tidak dikenal, diabaikan"
                )),
            }
        }
        if corrupt {
            continue;
        }

        let Some(raw_id) = id.filter(|value| !value.is_empty()) else {
            warnings.push(format!("baris {line_no}: catatan tanpa id, dilewati"));
            continue;
        };
        let Some(decoded_id) = decode_id(&raw_id) else {
            warnings.push(format!(
                "baris {line_no}: id '{raw_id}' tidak bisa dibaca, catatan dilewati"
            ));
            continue;
        };
        if !seen_ids.insert(decoded_id.clone()) {
            warnings.push(format!(
                "baris {line_no}: id '{decoded_id}' duplikat, kemunculan pertama dipakai"
            ));
            continue;
        }

        let created = created_ms.unwrap_or(0);
        let mut updated = updated_ms.unwrap_or(created);
        if updated < created {
            warnings.push(format!(
                "baris {line_no}: updated_ms lebih awal dari created_ms, diperbaiki"
            ));
            updated = created;
        }
        notes.push(NoteMeta {
            id: decoded_id,
            pinned,
            created_ms: created,
            updated_ms: updated,
            trashed,
        });
    }

    if !saw_version {
        warnings.push(format!(
            "versi indeks tidak ada, dianggap {NOTES_INDEX_VERSION}"
        ));
    }
    ParsedNotesIndex { notes, warnings }
}

// ---------------------------------------------------------------------------
// Sorting & trash policy
// ---------------------------------------------------------------------------

/// Canonical list order: active notes first, trashed notes last; within
/// each group pinned first, then most recently updated, then most recently
/// created, then id ascending so the order is fully deterministic.
pub fn sort_notes(notes: &mut [NoteMeta]) {
    notes.sort_by(|a, b| {
        a.trashed
            .cmp(&b.trashed)
            .then(b.pinned.cmp(&a.pinned))
            .then(b.updated_ms.cmp(&a.updated_ms))
            .then(b.created_ms.cmp(&a.created_ms))
            .then(a.id.cmp(&b.id))
    });
}

/// Active (non-trashed) notes, in input order.
pub fn active_notes(notes: &[NoteMeta]) -> Vec<&NoteMeta> {
    notes.iter().filter(|note| !note.trashed).collect()
}

/// Trashed notes, in input order.
pub fn trashed_notes(notes: &[NoteMeta]) -> Vec<&NoteMeta> {
    notes.iter().filter(|note| note.trashed).collect()
}

pub fn can_trash(note: &NoteMeta) -> bool {
    !note.trashed
}

pub fn can_restore(note: &NoteMeta) -> bool {
    note.trashed
}

/// Pinning only makes sense for notes in the active list.
pub fn can_pin(note: &NoteMeta) -> bool {
    !note.trashed
}

/// True when the trash holds at least one note, i.e. "empty trash" should
/// be enabled in the UI.
pub fn can_empty_trash(notes: &[NoteMeta]) -> bool {
    notes.iter().any(|note| note.trashed)
}

/// Ids that emptying the trash would permanently delete, in input order.
pub fn empty_trash_ids(notes: &[NoteMeta]) -> Vec<String> {
    notes
        .iter()
        .filter(|note| note.trashed)
        .map(|note| note.id.clone())
        .collect()
}

/// Ids of trashed notes old enough to purge automatically: trashed and not
/// touched for at least `retention_ms` (a retention of 0 or less purges
/// every trashed note). Age is measured from `updated_ms`, which the
/// platform layer bumps when a note is trashed. Overflow-safe; a clock
/// earlier than `updated_ms` never purges.
pub fn notes_to_purge(notes: &[NoteMeta], now_ms: i64, retention_ms: i64) -> Vec<String> {
    let cutoff = now_ms.saturating_sub(retention_ms.max(0));
    notes
        .iter()
        .filter(|note| note.trashed && note.updated_ms <= cutoff)
        .map(|note| note.id.clone())
        .collect()
}

// ---------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------

/// Rank notes for `query`, best first, returning `(id, score)` pairs.
///
/// Title matching reuses [`crate::search`] ranking (exact/prefix/word/
/// substring/subsequence, diacritic folding), so note titles behave like
/// launcher results. Body matching is a discounted case-insensitive
/// substring check — deliberately not the fuzzy subsequence scorer, which
/// would match almost any short query inside a long body. A title hit
/// therefore always outranks a body-only hit for the same query. Every
/// whitespace-separated query token must match the title (fuzzily) or the
/// body (substring).
///
/// Trashed notes are excluded. An empty query returns every active note
/// with score 0 in [`sort_notes`] order, which is what a notes list wants
/// when the search box is cleared. Ties break pinned-first, then most
/// recently updated, then id.
pub fn search_notes_scored(notes: &[(NoteMeta, String)], query: &str) -> Vec<(String, i32)> {
    let query = query.trim();
    if query.is_empty() {
        let mut active: Vec<NoteMeta> = notes
            .iter()
            .filter(|(meta, _)| !meta.trashed)
            .map(|(meta, _)| meta.clone())
            .collect();
        sort_notes(&mut active);
        return active.into_iter().map(|meta| (meta.id, 0)).collect();
    }

    let tokens: Vec<String> = query
        .split_whitespace()
        .map(|token| token.to_lowercase())
        .collect();
    let phrase = query.to_lowercase();

    let mut scored: Vec<(i32, &NoteMeta)> = Vec::new();
    for (meta, body) in notes {
        if meta.trashed {
            continue;
        }
        let title = title_from_body(body);
        let entry = SearchEntry::new(meta.id.clone(), title.clone(), EntryKind::File);
        let title_lower = title.to_lowercase();
        let body_lower = body.to_lowercase();

        // Every token must land somewhere: fuzzy title or substring body.
        let mut token_title_scores: Vec<i32> = Vec::new();
        let mut all_tokens_match = true;
        for token in &tokens {
            let in_body = body_lower.contains(token.as_str());
            match search_score(token, &entry) {
                Some(score) => token_title_scores.push(score),
                None if in_body || title_lower.contains(token.as_str()) => {}
                None => {
                    all_tokens_match = false;
                    break;
                }
            }
        }
        if !all_tokens_match {
            continue;
        }

        let mut score = match search_score(query, &entry) {
            Some(whole) => whole,
            // Tokens matched across title/body: credit the average title
            // token score, scaled by how many tokens the title covered.
            None if !token_title_scores.is_empty() => {
                let sum: i32 = token_title_scores.iter().sum();
                sum / tokens.len() as i32
            }
            None => 0,
        };
        // Body bonus, capped well below any title substring hit (500).
        if body_lower.contains(&phrase) {
            score += 120;
        } else {
            let body_hits = tokens
                .iter()
                .filter(|token| body_lower.contains(token.as_str()))
                .count() as i32;
            score += (body_hits * 40).min(120);
        }
        scored.push((score, meta));
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then(b.1.pinned.cmp(&a.1.pinned))
            .then(b.1.updated_ms.cmp(&a.1.updated_ms))
            .then(a.1.id.cmp(&b.1.id))
            .then(Ordering::Equal)
    });
    scored
        .into_iter()
        .map(|(score, meta)| (meta.id.clone(), score))
        .collect()
}

/// [`search_notes_scored`] without the scores: matching note ids, best first.
pub fn search_notes(notes: &[(NoteMeta, String)], query: &str) -> Vec<String> {
    search_notes_scored(notes, query)
        .into_iter()
        .map(|(id, _)| id)
        .collect()
}

// ---------------------------------------------------------------------------
// Counts
// ---------------------------------------------------------------------------

/// Text statistics for a note body, for the status bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct NoteCounts {
    /// Whitespace-separated words (Unicode whitespace).
    pub words: usize,
    /// Chars as Unicode scalar values — an emoji counts as 1, a combining
    /// accent counts separately from its base letter. Not grapheme clusters.
    pub chars: usize,
    /// [`NoteCounts::chars`] excluding whitespace.
    pub chars_no_whitespace: usize,
    /// Lines; an empty body has 0, a trailing newline adds no extra line.
    pub lines: usize,
}

pub fn count_note_text(body: &str) -> NoteCounts {
    NoteCounts {
        words: body.split_whitespace().count(),
        chars: body.chars().count(),
        chars_no_whitespace: body.chars().filter(|c| !c.is_whitespace()).count(),
        lines: body.lines().count(),
    }
}

pub fn word_count(body: &str) -> usize {
    body.split_whitespace().count()
}

pub fn char_count(body: &str) -> usize {
    body.chars().count()
}

// ---------------------------------------------------------------------------
// Autosave debounce
// ---------------------------------------------------------------------------

/// Pure debounce gate for autosave: the platform layer feeds it timestamps
/// and asks whether to write; it never reads a clock itself, so timing is
/// fully unit-testable.
///
/// Typical loop: on every edit call [`AutosaveGate::mark_dirty`]; on a
/// timer tick, if [`AutosaveGate::should_save`] then write the file and
/// call [`AutosaveGate::mark_saved`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct AutosaveGate {
    first_dirty_ms: Option<i64>,
    last_edit_ms: Option<i64>,
}

impl AutosaveGate {
    pub fn new() -> Self {
        AutosaveGate::default()
    }

    pub fn is_dirty(&self) -> bool {
        self.last_edit_ms.is_some()
    }

    /// When the current dirty streak began, if dirty.
    pub fn dirty_since_ms(&self) -> Option<i64> {
        self.first_dirty_ms
    }

    pub fn last_edit_ms(&self) -> Option<i64> {
        self.last_edit_ms
    }

    /// Record an edit at `now_ms`, (re)starting the debounce window.
    /// Timestamps are kept monotonic within a dirty streak, so a backwards
    /// clock jump cannot make a save fire early.
    pub fn mark_dirty(&mut self, now_ms: i64) {
        if self.first_dirty_ms.is_none() {
            self.first_dirty_ms = Some(now_ms);
        }
        self.last_edit_ms = Some(match self.last_edit_ms {
            Some(previous) => previous.max(now_ms),
            None => now_ms,
        });
    }

    /// True when dirty and either `debounce_ms` has elapsed since the last
    /// edit, or the dirty streak is at least [`AUTOSAVE_MAX_WAIT_MS`] old
    /// (whichever comes first; a debounce longer than the max wait is
    /// honored as-is). A debounce of 0 or less saves as soon as dirty.
    pub fn should_save(&self, now_ms: i64, debounce_ms: i64) -> bool {
        let (Some(first), Some(last)) = (self.first_dirty_ms, self.last_edit_ms) else {
            return false;
        };
        if debounce_ms <= 0 {
            return true;
        }
        now_ms.saturating_sub(last) >= debounce_ms
            || now_ms.saturating_sub(first) >= AUTOSAVE_MAX_WAIT_MS.max(debounce_ms)
    }

    /// Mark the current content as written; the gate is clean until the
    /// next [`AutosaveGate::mark_dirty`].
    pub fn mark_saved(&mut self) {
        self.first_dirty_ms = None;
        self.last_edit_ms = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, pinned: bool, created: i64, updated: i64, trashed: bool) -> NoteMeta {
        NoteMeta {
            id: id.to_string(),
            pinned,
            created_ms: created,
            updated_ms: updated,
            trashed,
        }
    }

    #[test]
    fn title_from_first_non_empty_line_strips_markdown() {
        assert_eq!(title_from_body("# Judul Besar\n\nisi"), "Judul Besar");
        assert_eq!(title_from_body("\n\n  ## Sub judul ##  \nisi"), "Sub judul");
        assert_eq!(title_from_body("Judul biasa\nbaris kedua"), "Judul biasa");
        assert_eq!(
            title_from_body("#hashtag bukan judul"),
            "#hashtag bukan judul"
        );
        assert_eq!(
            title_from_body("kata   dengan\tspasi  ganda"),
            "kata dengan spasi ganda"
        );
        // A headings-only / empty body yields "", caller adds the fallback.
        assert_eq!(title_from_body(""), "");
        assert_eq!(title_from_body("   \n\n\t\n"), "");
        assert_eq!(title_from_body("###\n"), "");
        assert_eq!(title_from_body("###\nJudul setelahnya"), "Judul setelahnya");
    }

    #[test]
    fn title_is_capped_with_ellipsis() {
        let long = "a".repeat(200);
        let title = title_from_body(&long);
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS);
        assert!(title.ends_with('…'));
        // Multi-byte chars are never split.
        let emoji = "🎉".repeat(100);
        let title = title_from_body(&emoji);
        assert_eq!(title.chars().count(), TITLE_MAX_CHARS);
        assert!(title.ends_with('…'));
        // Exactly at the cap: untouched, no ellipsis.
        let exact = "b".repeat(TITLE_MAX_CHARS);
        assert_eq!(title_from_body(&exact), exact);
    }

    #[test]
    fn note_ids_are_filesystem_safe_and_unique() {
        let id = make_note_id(1_798_000_000_000, 3);
        assert_eq!(id, "note-1798000000000-0000000003");
        assert!(is_valid_note_id(&id));
        assert_ne!(make_note_id(1000, 1), make_note_id(1000, 2));
        assert_ne!(make_note_id(1000, 1), make_note_id(1001, 1));
        // Same-millisecond burst stays unique and sortable.
        let ids: Vec<String> = (0..5).map(|seq| make_note_id(1000, seq)).collect();
        let mut sorted = ids.clone();
        sorted.sort();
        assert_eq!(ids, sorted);
        // Negative timestamps clamp instead of producing a stray '-'.
        assert!(is_valid_note_id(&make_note_id(-5, 0)));
    }

    #[test]
    fn note_body_distinguishes_empty_from_unreadable() {
        // H1: an empty note is editable; an unreadable one is not,
        // and its display text must never be mistaken for content.
        let empty = NoteBody::Loaded(String::new());
        assert!(empty.is_editable());
        assert!(!empty.is_unreadable());
        assert_eq!(empty.text(), "");
        let unreadable = NoteBody::Unreadable;
        assert!(unreadable.is_unreadable());
        assert!(!unreadable.is_editable());
        assert_eq!(unreadable.text(), "");
        assert_ne!(empty, unreadable);
        assert_eq!(NoteBody::default(), empty);
    }

    #[test]
    fn mint_note_id_never_collides() {
        // M9: seq restarts at 0 and the clock went backwards to a
        // millisecond that already has notes.
        let taken: HashSet<String> = [
            make_note_id(1_000, 0),
            make_note_id(1_000, 1),
            make_note_id(1_000, 2),
            make_note_id(2_000, 7),
        ]
        .into_iter()
        .collect();
        let mut seq = 0;
        let id = mint_note_id(1_000, &mut seq, &taken);
        assert_eq!(id, make_note_id(1_000, 3));
        assert!(!taken.contains(&id));
        assert_eq!(seq, 4);
        // A free slot is used as-is.
        let mut seq = 10;
        assert_eq!(
            mint_note_id(1_000, &mut seq, &taken),
            make_note_id(1_000, 10)
        );
    }

    #[test]
    fn initial_note_seq_starts_past_existing_max() {
        let ids = [
            make_note_id(1_000, 3),
            make_note_id(2_000, 41),
            "impor-tangan".to_string(),
            make_note_id(500, 9),
        ];
        assert_eq!(initial_note_seq(ids.iter().map(|id| id.as_str())), 42);
        assert_eq!(initial_note_seq([] as [&str; 0]), 0);
        assert_eq!(note_id_seq(&make_note_id(1_000, 7)), Some(7));
        assert_eq!(note_id_seq("note-abc"), None);
        assert_eq!(note_id_seq("lainnya"), None);
    }

    #[test]
    fn valid_note_id_rejects_unsafe_names() {
        assert!(is_valid_note_id("note-1_2.3"));
        for bad in [
            "",
            ".",
            "..",
            ".hidden",
            "trailing.",
            "a/b",
            "a\\b",
            "a b",
            "CON",
            "con.txt",
            "COM1",
            "lpt9.md",
        ] {
            assert!(!is_valid_note_id(bad), "{bad:?} should be invalid");
        }
    }

    #[test]
    fn index_roundtrip_preserves_notes() {
        let notes = vec![
            meta("note-1", true, 100, 200, false),
            meta("note-2", false, 300, 300, true),
        ];
        let text = serialize_notes_index(&notes);
        assert!(text.contains("version = 1"));
        let parsed = parse_notes_index(&text);
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
        assert_eq!(parsed.notes, notes);
        // Empty index roundtrips too.
        let parsed = parse_notes_index(&serialize_notes_index(&[]));
        assert!(parsed.notes.is_empty());
        assert!(parsed.warnings.is_empty(), "{:?}", parsed.warnings);
    }

    #[test]
    fn index_parse_is_lenient_and_skips_corrupt_lines() {
        let text = "\
# komentar
note note-bare pinned=yes created_ms=10 updated_ms=20
note id=note-a unknown_field=xyz created_ms=5
note id=note-bad created_ms=bukan-angka
note pinned=true created_ms=1
baris sampah
note id=note-c pinned=mungkin created_ms=1
version = 99
";
        let parsed = parse_notes_index(text);
        let ids: Vec<&str> = parsed.notes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["note-bare", "note-a"]);
        assert!(parsed.notes[0].pinned);
        assert_eq!(parsed.notes[0].updated_ms, 20);
        // Missing updated_ms defaults to created_ms; unknown field kept note.
        assert_eq!(parsed.notes[1].updated_ms, 5);
        // Warnings: unknown field, bad number, missing id, junk line,
        // bad bool, future version.
        assert_eq!(parsed.warnings.len(), 6, "{:?}", parsed.warnings);
    }

    #[test]
    fn index_parse_dedupes_ids_keeping_first() {
        let text = "\
version = 1
note id=note-a pinned=true created_ms=1 updated_ms=2
note id=note-a pinned=false created_ms=9 updated_ms=9
note id=note-b created_ms=3 updated_ms=1
";
        let parsed = parse_notes_index(text);
        assert_eq!(parsed.notes.len(), 2);
        assert!(parsed.notes[0].pinned);
        assert_eq!(parsed.notes[0].created_ms, 1);
        // updated < created repaired.
        assert_eq!(parsed.notes[1].updated_ms, 3);
        assert_eq!(parsed.warnings.len(), 2, "{:?}", parsed.warnings);
    }

    #[test]
    fn index_missing_version_warns_but_parses() {
        let parsed = parse_notes_index("note id=note-a created_ms=1\n");
        assert_eq!(parsed.notes.len(), 1);
        assert_eq!(parsed.warnings.len(), 1);
        let parsed = parse_notes_index("");
        assert!(parsed.notes.is_empty());
        assert_eq!(parsed.warnings.len(), 1);
    }

    #[test]
    fn sort_pinned_first_updated_desc_trashed_last() {
        let mut notes = vec![
            meta("old", false, 1, 10, false),
            meta("pinned-old", true, 1, 5, false),
            meta("new", false, 1, 99, false),
            meta("pinned-new", true, 1, 50, false),
            meta("trashed-pinned", true, 1, 999, true),
            meta("trashed", false, 1, 888, true),
        ];
        sort_notes(&mut notes);
        let ids: Vec<&str> = notes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "pinned-new",
                "pinned-old",
                "new",
                "old",
                "trashed-pinned",
                "trashed"
            ]
        );
    }

    fn searchable() -> Vec<(NoteMeta, String)> {
        vec![
            (
                meta("title-hit", false, 1, 10, false),
                "# Belanja mingguan\nsusu dan telur".to_string(),
            ),
            (
                meta("body-hit", false, 1, 99, false),
                "# Catatan lain\njangan lupa belanja besok".to_string(),
            ),
            (
                meta("no-hit", false, 1, 50, false),
                "# Rapat\nbahas anggaran".to_string(),
            ),
            (
                meta("trashed-hit", false, 1, 999, true),
                "# Belanja di sampah\nbelanja".to_string(),
            ),
        ]
    }

    #[test]
    fn search_title_hit_outranks_body_hit_and_skips_trash() {
        let notes = searchable();
        assert_eq!(search_notes(&notes, "belanja"), ["title-hit", "body-hit"]);
        // Case-insensitive, and every token must match somewhere.
        assert_eq!(search_notes(&notes, "BELANJA susu"), ["title-hit"]);
        assert!(search_notes(&notes, "belanja zzzqq").is_empty());
        assert!(search_notes(&notes, "zzzqq").is_empty());
    }

    #[test]
    fn search_empty_query_lists_active_in_sort_order() {
        let notes = searchable();
        // updated desc among active: body-hit(99), no-hit(50), title-hit(10).
        assert_eq!(
            search_notes(&notes, "  "),
            ["body-hit", "no-hit", "title-hit"]
        );
    }

    #[test]
    fn counts_handle_unicode() {
        let counts = count_note_text("halo dunia 🎉\nbaris kedua");
        assert_eq!(counts.words, 5);
        assert_eq!(counts.lines, 2);
        // '🎉' is one scalar value.
        assert_eq!(char_count("a🎉b"), 3);
        // Combining accent counts separately (documented, not graphemes).
        assert_eq!(char_count("e\u{301}"), 2);
        assert_eq!(word_count("  satu\t dua\n\ntiga  "), 3);
        let empty = count_note_text("");
        assert_eq!(empty, NoteCounts::default());
        assert_eq!(count_note_text("a b\n").chars_no_whitespace, 2);
        assert_eq!(count_note_text("a b\n").lines, 1);
    }

    #[test]
    fn autosave_gate_debounce_timing() {
        let mut gate = AutosaveGate::new();
        assert!(!gate.is_dirty());
        assert!(!gate.should_save(10_000, 800));

        gate.mark_dirty(1_000);
        assert!(gate.is_dirty());
        assert!(!gate.should_save(1_799, 800));
        assert!(gate.should_save(1_800, 800));

        // Typing again pushes the deadline out.
        gate.mark_dirty(1_700);
        assert!(!gate.should_save(1_800, 800));
        assert!(gate.should_save(2_500, 800));
        assert_eq!(gate.dirty_since_ms(), Some(1_000));
        assert_eq!(gate.last_edit_ms(), Some(1_700));

        gate.mark_saved();
        assert!(!gate.is_dirty());
        assert!(!gate.should_save(99_000, 800));

        // Zero debounce saves immediately once dirty.
        gate.mark_dirty(5_000);
        assert!(gate.should_save(5_000, 0));
    }

    #[test]
    fn autosave_gate_max_wait_and_backwards_clock() {
        let mut gate = AutosaveGate::new();
        gate.mark_dirty(0);
        // Continuous typing: debounce never elapses, max wait still fires.
        for t in (1_000..AUTOSAVE_MAX_WAIT_MS).step_by(1_000) {
            gate.mark_dirty(t);
            assert!(!gate.should_save(t, 800), "t={t}");
        }
        gate.mark_dirty(AUTOSAVE_MAX_WAIT_MS);
        assert!(gate.should_save(AUTOSAVE_MAX_WAIT_MS, 800));

        // A backwards clock jump does not fire the save early.
        let mut gate = AutosaveGate::new();
        gate.mark_dirty(10_000);
        gate.mark_dirty(5_000);
        assert_eq!(gate.last_edit_ms(), Some(10_000));
        assert!(!gate.should_save(10_100, 800));
        assert!(gate.should_save(10_800, 800));
    }

    #[test]
    fn trash_policy_helpers() {
        let notes = vec![
            meta("a", false, 1, 100, false),
            meta("b", false, 1, 200, true),
            meta("c", true, 1, 9_000, true),
        ];
        assert_eq!(active_notes(&notes).len(), 1);
        assert_eq!(trashed_notes(&notes).len(), 2);
        assert!(can_empty_trash(&notes));
        assert!(!can_empty_trash(&notes[..1]));
        assert_eq!(empty_trash_ids(&notes), ["b", "c"]);
        assert!(can_trash(&notes[0]) && !can_restore(&notes[0]) && can_pin(&notes[0]));
        assert!(!can_trash(&notes[1]) && can_restore(&notes[1]) && !can_pin(&notes[1]));
        // Retention: only b is old enough at now=10_000 with 5_000 retention.
        assert_eq!(notes_to_purge(&notes, 10_000, 5_000), ["b"]);
        // Zero retention purges all trashed; active notes never purge.
        assert_eq!(notes_to_purge(&notes, 10_000, 0), ["b", "c"]);
        assert!(notes_to_purge(&notes, 0, 5_000).is_empty());
    }
}
