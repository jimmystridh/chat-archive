//! The sidebar's model: every Conversation in the Archive and the order rows
//! are shown in.
//!
//! The shown order is frozen between re-sorts. New data updates rows in place
//! (title, time) and appends unseen Conversations at the end; only `resort`
//! moves rows, and the app calls it when the sidebar has been idle for a
//! while, so a Conversation never jumps under the pointer.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use chat_archive_lib::{Archive, Kind, Meta, Source};
use chrono::{Datelike, Local, TimeZone};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ConversationKey {
    pub source: Source,
    pub id: String,
}

impl ConversationKey {
    pub fn of(meta: &Meta) -> Self {
        Self {
            source: meta.source,
            id: meta.id.clone(),
        }
    }

    fn order_key(&self) -> (&'static str, &str) {
        (self.source.dir_name(), &self.id)
    }

    pub fn row_key(&self) -> String {
        format!("conversation/{}/{}", self.source.dir_name(), self.id)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub meta: Meta,
    pub dir: PathBuf,
    pub title: String,
    pub updated_ms: i64,
    pub created_ms: i64,
}

impl Entry {
    pub fn from_stored(meta: Meta, dir: PathBuf) -> Self {
        let title = match meta.title.trim() {
            "" => "Untitled".to_string(),
            title => single_line(title, 120),
        };
        Self {
            title,
            updated_ms: meta.updated_at.timestamp_millis(),
            created_ms: meta.created_at.timestamp_millis(),
            meta,
            dir,
        }
    }

    pub fn key(&self) -> ConversationKey {
        ConversationKey::of(&self.meta)
    }

    /// The time the sidebar orders and dates this row by.
    pub fn time_ms(&self, order: RecentOrder) -> i64 {
        match order {
            RecentOrder::Updated => self.updated_ms,
            RecentOrder::Created => self.created_ms,
        }
    }

    /// "12 messages", or "Design chat · 4 messages".
    pub fn subtitle(&self) -> String {
        let messages = match self.meta.message_count {
            1 => "1 message".to_string(),
            n => format!("{n} messages"),
        };
        match self.meta.kind {
            Kind::Conversation => messages,
            Kind::DesignChat => format!("Design chat · {messages}"),
        }
    }
}

/// Which time the list goes by: last activity or when it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecentOrder {
    #[default]
    Updated,
    Created,
}

impl RecentOrder {
    pub const ALL: [Self; 2] = [Self::Updated, Self::Created];

    pub fn setting(self) -> &'static str {
        match self {
            Self::Updated => "updated",
            Self::Created => "created",
        }
    }

    pub fn from_setting(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|order| order.setting() == value)
            .unwrap_or_default()
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Updated => "Updated",
            Self::Created => "Created",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarItem {
    Group {
        key: String,
        title: String,
        count: usize,
        collapsed: bool,
    },
    Conversation(ConversationKey),
}

impl SidebarItem {
    pub fn key(&self) -> String {
        match self {
            Self::Group { key, .. } => format!("group/{key}"),
            Self::Conversation(conversation) => conversation.row_key(),
        }
    }

    pub fn is_conversation(&self, key: &ConversationKey) -> bool {
        matches!(self, Self::Conversation(conversation) if conversation == key)
    }
}

#[derive(Default)]
pub struct Catalog {
    entries: HashMap<ConversationKey, Entry>,
    /// Shown order, most recent first; changes only in `resort` or `merge`.
    order: Vec<ConversationKey>,
    loaded: bool,
    order_by: RecentOrder,
}

impl Catalog {
    pub fn ordered_by(order_by: RecentOrder) -> Self {
        Self {
            order_by,
            ..Self::default()
        }
    }

    pub fn order_by(&self) -> RecentOrder {
        self.order_by
    }

    /// Asked for by the person, so rows move at once rather than when idle.
    pub fn set_order_by(&mut self, order_by: RecentOrder) {
        if self.order_by != order_by {
            self.order_by = order_by;
            self.resort();
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn get(&self, key: &ConversationKey) -> Option<&Entry> {
        self.entries.get(key)
    }

    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.order.iter().filter_map(|key| self.entries.get(key))
    }

    pub fn find_id(&self, source: Source, id: &str) -> Option<&Entry> {
        self.entries.get(&ConversationKey {
            source,
            id: id.to_string(),
        })
    }

    /// Takes a new listing. Rows already shown keep their place; new ones go
    /// after them until the next re-sort. Returns whether anything changed.
    pub fn merge(&mut self, fresh: Vec<Entry>) -> bool {
        let first_load = !self.loaded;
        self.loaded = true;
        let fresh_keys: HashSet<ConversationKey> = fresh.iter().map(Entry::key).collect();
        let mut changed = first_load;
        let before = self.order.len();
        self.order.retain(|key| fresh_keys.contains(key));
        changed |= self.order.len() != before;
        let mut new_keys = Vec::new();
        for entry in fresh {
            let key = entry.key();
            match self.entries.get(&key) {
                Some(old) if same_row(old, &entry) => {}
                Some(_) => {
                    changed = true;
                    self.entries.insert(key, entry);
                }
                None => {
                    changed = true;
                    new_keys.push((entry.time_ms(self.order_by), key.clone()));
                    self.entries.insert(key, entry);
                }
            }
        }
        self.entries.retain(|key, _| fresh_keys.contains(key));
        new_keys.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| a.1.order_key().cmp(&b.1.order_key()))
        });
        self.order.extend(new_keys.into_iter().map(|(_, key)| key));
        changed
    }

    /// Whether `resort` would move any row.
    pub fn needs_resort(&self) -> bool {
        self.order.windows(2).any(|pair| {
            let (a, b) = (&self.entries[&pair[0]], &self.entries[&pair[1]]);
            a.time_ms(self.order_by) < b.time_ms(self.order_by)
        })
    }

    pub fn resort(&mut self) {
        let (entries, order_by) = (&self.entries, self.order_by);
        self.order.sort_by(|a, b| {
            entries[b]
                .time_ms(order_by)
                .cmp(&entries[a].time_ms(order_by))
                .then_with(|| a.order_key().cmp(&b.order_key()))
        });
    }

    /// The rows the sidebar shows, flattened with their date headers; Starred
    /// Conversations lead in a group of their own.
    pub fn items(
        &self,
        keep: &dyn Fn(&Entry) -> bool,
        collapsed: &HashSet<String>,
        now_ms: i64,
        starred: &HashSet<ConversationKey>,
    ) -> Vec<SidebarItem> {
        let mut groups: Vec<(DateGroup, Vec<ConversationKey>)> = Vec::new();
        let mut group_index: HashMap<DateGroup, usize> = HashMap::new();
        let mut stars = Vec::new();
        for entry in self.entries().filter(|entry| keep(entry)) {
            if starred.contains(&entry.key()) {
                stars.push(entry.key());
                continue;
            }
            let group = DateGroup::of(entry.time_ms(self.order_by), now_ms);
            let index = *group_index.entry(group).or_insert_with(|| {
                groups.push((group, Vec::new()));
                groups.len() - 1
            });
            groups[index].1.push(entry.key());
        }
        groups.sort_by_key(|(group, _)| *group);
        let mut items = Vec::new();
        let mut push = |key: String, title: String, keys: Vec<ConversationKey>| {
            let is_collapsed = collapsed.contains(&key);
            items.push(SidebarItem::Group {
                key,
                title,
                count: keys.len(),
                collapsed: is_collapsed,
            });
            if !is_collapsed {
                items.extend(keys.into_iter().map(SidebarItem::Conversation));
            }
        };
        if !stars.is_empty() {
            push(STARRED_GROUP.into(), "Starred".into(), stars);
        }
        for (group, keys) in groups {
            push(group.key(), group.title(), keys);
        }
        items
    }

    /// The Conversation shown just before or after `current` in `items`.
    pub fn neighbour(
        items: &[SidebarItem],
        current: Option<&ConversationKey>,
        forward: bool,
    ) -> Option<ConversationKey> {
        let conversations: Vec<&ConversationKey> = items
            .iter()
            .filter_map(|item| match item {
                SidebarItem::Conversation(key) => Some(key),
                SidebarItem::Group { .. } => None,
            })
            .collect();
        let position =
            current.and_then(|current| conversations.iter().position(|key| *key == current));
        let next = match (position, forward) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(conversations.len().saturating_sub(1)),
            (Some(i), false) => i.saturating_sub(1),
        };
        conversations.get(next).map(|key| (*key).clone())
    }
}

fn same_row(a: &Entry, b: &Entry) -> bool {
    a.meta == b.meta && a.dir == b.dir
}

/// The group key of the Starred section, kept apart from date keys.
const STARRED_GROUP: &str = "starred";

/// Today, Yesterday, This week, This month, each earlier month of this year,
/// then each earlier year; ordered newest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DateGroup {
    Today,
    Yesterday,
    ThisWeek,
    ThisMonth,
    /// An earlier month of this year, latest first.
    Month(std::cmp::Reverse<u32>),
    /// An earlier year, latest first.
    Year(std::cmp::Reverse<i32>),
}

impl DateGroup {
    pub fn of(time_ms: i64, now_ms: i64) -> Self {
        let day = |ms: i64| {
            Local
                .timestamp_millis_opt(ms)
                .single()
                .map(|t| t.date_naive())
        };
        let (Some(then), Some(today)) = (day(time_ms), day(now_ms)) else {
            return Self::Year(std::cmp::Reverse(0));
        };
        let days = (today - then).num_days();
        if days <= 0 {
            Self::Today
        } else if days == 1 {
            Self::Yesterday
        } else if days < 7 {
            Self::ThisWeek
        } else if then.year() != today.year() {
            Self::Year(std::cmp::Reverse(then.year()))
        } else if then.month() == today.month() {
            Self::ThisMonth
        } else {
            Self::Month(std::cmp::Reverse(then.month()))
        }
    }

    pub fn key(self) -> String {
        match self {
            Self::Today => "today".into(),
            Self::Yesterday => "yesterday".into(),
            Self::ThisWeek => "week".into(),
            Self::ThisMonth => "month".into(),
            Self::Month(month) => format!("month-{}", month.0),
            Self::Year(year) => format!("year-{}", year.0),
        }
    }

    pub fn title(self) -> String {
        match self {
            Self::Today => "Today".into(),
            Self::Yesterday => "Yesterday".into(),
            Self::ThisWeek => "This week".into(),
            Self::ThisMonth => "This month".into(),
            Self::Month(month) => chrono::Month::try_from(month.0 as u8)
                .map(|m| m.name().to_string())
                .unwrap_or_default(),
            Self::Year(year) => year.0.to_string(),
        }
    }
}

/// Every Conversation and design chat in the Archive. Runs off the UI
/// thread: it reads one `meta.json` per Conversation.
pub fn load(archive: &Archive) -> Result<Vec<Entry>, String> {
    archive
        .conversations()
        .map(|stored| {
            stored
                .into_iter()
                .map(|stored| Entry::from_stored(stored.meta, stored.dir))
                .collect()
        })
        .map_err(|error| error.to_string())
}

pub fn single_line(text: &str, max_chars: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars {
        flat
    } else {
        let cut: String = flat.chars().take(max_chars).collect();
        format!("{}…", cut.trim_end())
    }
}

/// "now", "5m", "3h", "2d", "Mar 4", "Mar 2024".
pub fn relative_time(ms: i64, now_ms: i64) -> String {
    let seconds = (now_ms - ms).max(0) / 1000;
    match seconds {
        0..=59 => "now".to_string(),
        60..=3599 => format!("{}m", seconds / 60),
        3600..=86_399 => format!("{}h", seconds / 3600),
        86_400..=604_799 => format!("{}d", seconds / 86_400),
        _ => Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|t| {
                let this_year = Local
                    .timestamp_millis_opt(now_ms)
                    .single()
                    .map(|n| n.year());
                if this_year == Some(t.year()) {
                    t.format("%b %-d").to_string()
                } else {
                    t.format("%b %Y").to_string()
                }
            })
            .unwrap_or_default(),
    }
}

/// "14 Mar 2025".
pub fn long_date(ms: i64) -> String {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|t| t.format("%-d %b %Y").to_string())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, Utc};

    const DAY: i64 = 86_400_000;

    fn entry(id: &str, updated_ms: i64) -> Entry {
        let at = |ms: i64| DateTime::<Utc>::from_timestamp_millis(ms).unwrap();
        Entry::from_stored(
            Meta {
                format: 1,
                source: Source::Claude,
                kind: Kind::Conversation,
                id: id.into(),
                title: id.into(),
                created_at: at(updated_ms),
                updated_at: at(updated_ms),
                message_count: 2,
                account: None,
                content_hash: id.into(),
                exported_at: at(updated_ms),
                imported_at: at(updated_ms),
                imported_from: "_exports".into(),
            },
            PathBuf::from(format!("/{id}")),
        )
    }

    fn shown(catalog: &Catalog) -> Vec<String> {
        catalog.entries().map(|e| e.meta.id.clone()).collect()
    }

    fn titles(items: &[SidebarItem]) -> Vec<String> {
        items
            .iter()
            .filter_map(|item| match item {
                SidebarItem::Group { title, .. } => Some(title.clone()),
                SidebarItem::Conversation(_) => None,
            })
            .collect()
    }

    #[test]
    fn activity_does_not_move_rows_until_resort() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![entry("a", 300), entry("b", 200), entry("c", 100)]);
        assert_eq!(shown(&catalog), ["a", "b", "c"]);

        let changed = catalog.merge(vec![entry("a", 300), entry("b", 200), entry("c", 900)]);
        assert!(changed);
        assert_eq!(shown(&catalog), ["a", "b", "c"], "c stays put while busy");
        assert!(catalog.needs_resort());

        catalog.resort();
        assert_eq!(shown(&catalog), ["c", "a", "b"]);
        assert!(!catalog.needs_resort());
    }

    #[test]
    fn new_conversations_append_and_removed_ones_disappear() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![entry("a", 300), entry("b", 200)]);
        catalog.merge(vec![entry("b", 200), entry("n", 999)]);
        assert_eq!(shown(&catalog), ["b", "n"]);
        assert!(
            !catalog.merge(vec![entry("b", 200), entry("n", 999)]),
            "same data is no change"
        );
    }

    #[test]
    fn rows_group_by_day_week_month_then_months_and_years() {
        // 2026-12-10 12:00 UTC.
        let now = 1_796_904_000_000;
        let mut catalog = Catalog::default();
        catalog.merge(vec![
            entry("today", now - 3_600_000),
            entry("yesterday", now - DAY),
            entry("week", now - 3 * DAY),
            entry("month", now - 8 * DAY),
            entry("october", now - 50 * DAY),
            entry("march", now - 270 * DAY),
            entry("last-year", now - 400 * DAY),
            entry("long-ago", now - 1000 * DAY),
        ]);
        let items = catalog.items(&|_| true, &HashSet::new(), now, &HashSet::new());
        assert_eq!(
            titles(&items),
            [
                "Today",
                "Yesterday",
                "This week",
                "This month",
                "October",
                "March",
                "2025",
                "2024"
            ]
        );
    }

    #[test]
    fn starred_conversations_lead_in_their_own_group() {
        let mut catalog = Catalog::default();
        catalog.merge(vec![entry("a", 300), entry("s1", 250), entry("s2", 400)]);
        let starred: HashSet<ConversationKey> = ["s1", "s2"]
            .map(|id| ConversationKey {
                source: Source::Claude,
                id: id.into(),
            })
            .into();
        let keys: Vec<String> = catalog
            .items(&|_| true, &HashSet::new(), 1000, &starred)
            .iter()
            .map(SidebarItem::key)
            .collect();
        assert_eq!(
            keys,
            [
                "group/starred",
                "conversation/claude/s2",
                "conversation/claude/s1",
                "group/today",
                "conversation/claude/a",
            ]
        );
    }

    #[test]
    fn created_order_ranks_rows_by_their_start() {
        let now = 40 * DAY;
        let started = |id, created_ms: i64, updated_ms| {
            let mut e = entry(id, updated_ms);
            e.created_ms = created_ms;
            e
        };
        let mut catalog = Catalog::default();
        catalog.merge(vec![
            started("old-but-busy", now - 20 * DAY, now),
            started("new-and-quiet", now - 2 * DAY, now - 2 * DAY),
        ]);
        catalog.resort();
        assert_eq!(shown(&catalog), ["old-but-busy", "new-and-quiet"]);
        catalog.set_order_by(RecentOrder::Created);
        assert_eq!(shown(&catalog), ["new-and-quiet", "old-but-busy"]);
    }

    #[test]
    fn relative_times_read_short() {
        assert_eq!(relative_time(1_000, 31_000), "now");
        assert_eq!(relative_time(0, 5 * 60_000), "5m");
        assert_eq!(relative_time(0, 3 * 3_600_000), "3h");
        assert_eq!(single_line("a\n  b   c", 3), "a b…");
    }
}
