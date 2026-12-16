//! Notification center model (Phase 5): an in-memory list the panel
//! draws, fed by Zylunara's own events today and by a future signed
//! helper process for Windows notifications.
//!
//! Honesty rules baked into the model:
//!
//! * Windows toast capture needs package identity + user permission
//!   (`UserNotificationListener` is a restricted capability). Until
//!   the signed helper exists, [`CaptureState`] says so and the panel
//!   shows that state instead of an empty list pretending to work.
//! * The center never swallows anything: dismissing here removes
//!   only Zylunara's copy unless the user explicitly asks the helper
//!   to remove it from Action Center too (a later, separate action).
//! * Contents are personal data: memory only, bounded count and
//!   retention, never logged, never persisted in this phase.

/// Where a notification came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationSource {
    /// Zylunara itself (theme changed, hotkey fallback, file op done…).
    Internal,
    /// A Windows app, forwarded by the signed helper (future).
    Helper,
}

/// Whether Windows notification capture is actually working.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureState {
    /// No signed helper installed: capture unavailable, panel says so.
    HelperNotInstalled,
    /// Helper present but the user has not granted (or revoked)
    /// permission in Windows Settings.
    PermissionDenied,
    /// Helper connected and forwarding.
    Active,
}

impl CaptureState {
    pub fn i18n_key(self) -> &'static str {
        match self {
            CaptureState::HelperNotInstalled => "notifications.capture.helper",
            CaptureState::PermissionDenied => "notifications.capture.permission",
            CaptureState::Active => "notifications.capture.active",
        }
    }
}

/// One notification as the panel shows it. `id` is stable per source
/// (helper: Windows notification id; internal: allocated locally),
/// which is what makes dedupe possible.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotificationItem {
    pub id: u64,
    pub source: NotificationSource,
    pub app: String,
    pub title: String,
    pub body: String,
    /// Unix milliseconds when it arrived/was created.
    pub created_ms: i64,
    pub read: bool,
}

/// Hard bounds so a chatty app (or a buggy helper) cannot grow the
/// shell's memory without limit.
pub const MAX_NOTIFICATIONS: usize = 200;
/// Retention: items older than this are pruned on push.
pub const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Title/body are truncated to this many chars on the way in; the
/// panel is a summary, not an archive, and IPC frames are bounded.
pub const MAX_TEXT_CHARS: usize = 512;

fn truncate(text: &str) -> String {
    if text.chars().count() <= MAX_TEXT_CHARS {
        return text.to_string();
    }
    text.chars().take(MAX_TEXT_CHARS).collect()
}

/// The center: newest-first list + unread bookkeeping + quiet mode.
#[derive(Debug, Clone, PartialEq)]
pub struct NotificationCenter {
    items: Vec<NotificationItem>,
    next_internal_id: u64,
    pub capture: CaptureState,
    /// Zylunara quiet mode: items still record, but the bar badge
    /// stays silent. (Not Windows Focus — labeled as ours in UI.)
    pub quiet: bool,
}

impl Default for NotificationCenter {
    fn default() -> Self {
        NotificationCenter {
            items: Vec::new(),
            next_internal_id: 1,
            capture: CaptureState::HelperNotInstalled,
            quiet: false,
        }
    }
}

impl NotificationCenter {
    /// Record an item. Same `(source, id)` replaces the old copy
    /// (helper re-sends on reconnect must not duplicate). Returns
    /// true when the list visibly changed.
    pub fn push(&mut self, mut item: NotificationItem, now_ms: i64) -> bool {
        item.title = truncate(&item.title);
        item.body = truncate(&item.body);
        item.app = truncate(&item.app);
        // A helper clock ahead of ours must not make an item immortal:
        // clamp future timestamps to now (audit M8). Negative values
        // (wrapped u64 from IPC) clamp to 0 and prune as expired.
        item.created_ms = item.created_ms.min(now_ms.max(0));
        if let Some(existing) = self
            .items
            .iter_mut()
            .find(|i| i.source == item.source && i.id == item.id)
        {
            // Compare content only, never the read flag: a helper
            // reconnect re-sending an already-read item unchanged
            // must not resurrect the unread badge (audit M8).
            let changed = existing.app != item.app
                || existing.title != item.title
                || existing.body != item.body
                || existing.created_ms != item.created_ms;
            let was_read = existing.read;
            *existing = item;
            existing.read = was_read && !changed;
            self.prune(now_ms);
            self.sort_newest_first();
            return changed;
        }
        self.items.push(item);
        self.prune(now_ms);
        self.sort_newest_first();
        true
    }

    /// Convenience for Zylunara's own events; allocates the id.
    pub fn push_internal(&mut self, app: &str, title: &str, body: &str, now_ms: i64) -> bool {
        let id = self.next_internal_id;
        self.next_internal_id = self.next_internal_id.wrapping_add(1).max(1);
        self.push(
            NotificationItem {
                id,
                source: NotificationSource::Internal,
                app: app.to_string(),
                title: title.to_string(),
                body: body.to_string(),
                created_ms: now_ms,
                read: false,
            },
            now_ms,
        )
    }

    fn sort_newest_first(&mut self) {
        // Stable sort: equal timestamps keep arrival order.
        self.items
            .sort_by_key(|item| std::cmp::Reverse(item.created_ms));
    }

    /// Drop expired items and cap the count (oldest first out).
    pub fn prune(&mut self, now_ms: i64) {
        self.items.retain(|item| {
            item.created_ms >= 0
                && item.created_ms <= now_ms
                && now_ms.saturating_sub(item.created_ms) <= RETENTION_MS
        });
        if self.items.len() > MAX_NOTIFICATIONS {
            self.sort_newest_first();
            self.items.truncate(MAX_NOTIFICATIONS);
        }
    }

    pub fn items(&self) -> &[NotificationItem] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn unread_count(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    /// What the bar badge shows: unread count, silenced by quiet
    /// mode (items are still recorded and readable in the panel).
    pub fn badge_count(&self) -> usize {
        if self.quiet {
            0
        } else {
            self.unread_count()
        }
    }

    pub fn mark_all_read(&mut self) {
        for item in &mut self.items {
            item.read = true;
        }
    }

    /// Remove Zylunara's copy of one item. Returns whether it existed.
    /// (Removing from Windows Action Center is a separate explicit
    /// helper action, not a side effect of this.)
    pub fn dismiss(&mut self, source: NotificationSource, id: u64) -> bool {
        let before = self.items.len();
        self.items
            .retain(|item| !(item.source == source && item.id == id));
        self.items.len() != before
    }

    /// Clear the whole list (Zylunara's copies only).
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Items grouped by app, groups ordered by their newest item,
    /// items newest-first inside each group. The panel draws groups;
    /// a flat list would bury a chatty app's context.
    pub fn grouped(&self) -> Vec<(&str, Vec<&NotificationItem>)> {
        let mut groups: Vec<(&str, Vec<&NotificationItem>)> = Vec::new();
        for item in &self.items {
            match groups.iter_mut().find(|(app, _)| *app == item.app.as_str()) {
                Some((_, group)) => group.push(item),
                None => groups.push((item.app.as_str(), vec![item])),
            }
        }
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, app: &str, created_ms: i64) -> NotificationItem {
        NotificationItem {
            id,
            source: NotificationSource::Helper,
            app: app.to_string(),
            title: format!("judul {id}"),
            body: "isi".to_string(),
            created_ms,
            read: false,
        }
    }

    #[test]
    fn dedupe_replaces_same_source_and_id() {
        let mut center = NotificationCenter::default();
        assert!(center.push(item(7, "Chat", 1_000), 1_000));
        // Helper reconnect re-sends the same notification.
        assert!(!center.push(item(7, "Chat", 1_000), 2_000));
        assert_eq!(center.items().len(), 1);
        // Same id from a different source is a different item.
        let mut internal = item(7, "Zylunara", 1_500);
        internal.source = NotificationSource::Internal;
        assert!(center.push(internal, 2_000));
        assert_eq!(center.items().len(), 2);
    }

    #[test]
    fn newest_first_and_grouped_by_app() {
        let mut center = NotificationCenter::default();
        center.push(item(1, "Chat", 100), 100);
        center.push(item(2, "Mail", 300), 300);
        center.push(item(3, "Chat", 200), 300);
        let ids: Vec<u64> = center.items().iter().map(|i| i.id).collect();
        assert_eq!(ids, vec![2, 3, 1]);
        let groups = center.grouped();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].0, "Mail");
        assert_eq!(groups[1].0, "Chat");
        assert_eq!(groups[1].1.len(), 2);
        assert_eq!(groups[1].1[0].id, 3);
    }

    #[test]
    fn retention_and_count_cap_evict_oldest() {
        let mut center = NotificationCenter::default();
        let now = RETENTION_MS + 10_000;
        center.push(item(1, "A", 0), now);
        // Expired on arrival: pruned immediately.
        assert!(center.is_empty());
        for id in 0..(MAX_NOTIFICATIONS as u64 + 25) {
            center.push(item(id, "A", now), now);
        }
        assert_eq!(center.items().len(), MAX_NOTIFICATIONS);
    }

    #[test]
    fn unread_badge_and_quiet_mode() {
        let mut center = NotificationCenter::default();
        center.push_internal("Zylunara", "Tema diganti", "", 1_000);
        center.push_internal("Zylunara", "Pencarian siap", "", 2_000);
        assert_eq!(center.unread_count(), 2);
        assert_eq!(center.badge_count(), 2);
        center.quiet = true;
        // Quiet silences the badge, not the record.
        assert_eq!(center.badge_count(), 0);
        assert_eq!(center.unread_count(), 2);
        center.mark_all_read();
        assert_eq!(center.unread_count(), 0);
    }

    #[test]
    fn dismiss_and_clear_only_touch_our_copy() {
        let mut center = NotificationCenter::default();
        center.push(item(1, "Chat", 100), 100);
        center.push(item(2, "Chat", 200), 200);
        assert!(center.dismiss(NotificationSource::Helper, 1));
        assert!(!center.dismiss(NotificationSource::Helper, 99));
        assert_eq!(center.items().len(), 1);
        center.clear();
        assert!(center.is_empty());
    }

    #[test]
    fn long_text_is_truncated() {
        let mut center = NotificationCenter::default();
        let mut big = item(1, "Chat", 100);
        big.body = "x".repeat(5_000);
        center.push(big, 100);
        assert_eq!(center.items()[0].body.chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn resend_of_read_item_does_not_resurrect_unread() {
        let mut center = NotificationCenter::default();
        center.push(item(7, "Chat", 1_000), 1_000);
        center.mark_all_read();
        // Helper reconnect re-sends the identical item (read=false
        // on the wire): content unchanged, badge must stay silent.
        assert!(!center.push(item(7, "Chat", 1_000), 2_000));
        assert_eq!(center.unread_count(), 0);
        // Genuinely changed content does become unread again.
        let mut changed = item(7, "Chat", 1_000);
        changed.body = "isi baru".to_string();
        assert!(center.push(changed, 2_000));
        assert_eq!(center.unread_count(), 1);
    }

    #[test]
    fn future_and_wrapped_timestamps_are_clamped() {
        let mut center = NotificationCenter::default();
        center.push(item(1, "A", i64::MAX), 5_000);
        assert_eq!(center.items()[0].created_ms, 5_000);
        // Wrapped-negative timestamp prunes as long expired.
        center.push(item(2, "A", -1), 5_000);
        assert_eq!(center.items().len(), 1);
    }

    #[test]
    fn capture_default_is_honest_about_helper() {
        let center = NotificationCenter::default();
        assert_eq!(center.capture, CaptureState::HelperNotInstalled);
    }
}
