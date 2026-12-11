//! The window's state and everything that changes it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chat_archive_lib::{
    Archive, FoundBy, IndexProgress, LabelBook, Labels, Part, SearchHit, Source, Thread,
};
use rune::{Image, ImageCache, TextEdit, Waker};
use rune_kit::shell::PaneState;
use serde_json::{Map, Value, json};

use crate::blocks::{self, Block, BlockKind};
use crate::catalog::{Catalog, ConversationKey, DateGroup, Entry, RecentOrder, SidebarItem};
use crate::config::Settings;
use crate::labeling::{LabelFilter, LabelMatch, LabelPicker, PaletteQuery};
use crate::semantic::SemanticView;
use crate::workers::{Marks, Message, SearchRequest, Workers};

/// The sidebar re-sorts only after this long without pointer or keys on it.
pub const SIDEBAR_IDLE_SECONDS: f64 = 2.0;
const TOAST_SECONDS: f64 = 4.0;
/// Failures stay up longer.
const LONG_TOAST_SECONDS: f64 = 10.0;
pub(crate) const SETTINGS_SECTION: &str = "desktop";
/// Images decode to fit this many points square (at 2× for Retina).
pub const IMAGE_DECODE_POINTS: f32 = 640.0;
const IMAGE_DECODE_SCALE: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theme {
    System,
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 3] = [Theme::System, Theme::Light, Theme::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    fn setting(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn from_setting(value: &str) -> Self {
        match value {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::System => system_dark,
            Self::Light => false,
            Self::Dark => true,
        }
    }
}

pub struct OpenConversation {
    pub key: ConversationKey,
    pub entry: Entry,
    pub generation: u64,
    pub thread: Option<Arc<Thread>>,
    pub blocks: Vec<Block>,
    pub error: Option<String>,
    /// Blocks the reader opened; everything that folds starts closed.
    pub toggled: HashSet<String>,
    /// The Conversation's images, by their path inside its folder.
    pub images: HashMap<String, Image>,
    /// How many had decoded when the view last ran; rows re-render as more do.
    pub images_shown: usize,
}

impl OpenConversation {
    pub fn is_expanded(&self, block: &Block) -> bool {
        self.toggled.contains(&block.key)
    }

    pub fn part(&self, block: &Block) -> Option<&Part> {
        let index = block.kind.part()?;
        self.thread
            .as_ref()?
            .messages
            .get(block.message)?
            .parts
            .get(index)
    }

    /// Whether every image has decoded (or failed to).
    pub fn images_settled(&self) -> bool {
        self.images_decoded() == self.images.len()
    }

    /// How many images have decoded (or failed to).
    pub fn images_decoded(&self) -> usize {
        self.images
            .values()
            .filter(|image| image.is_ready() || image.error().is_some())
            .count()
    }
}

pub struct PaletteHit {
    pub key: ConversationKey,
    pub snippet: Option<(String, Vec<std::ops::Range<usize>>)>,
    /// Found by meaning only, not by the query's words.
    pub by_meaning: bool,
}

pub struct Palette {
    pub edit: TextEdit,
    pub hits: Vec<PaletteHit>,
    pub selected: usize,
    /// Labels the `label:` word being typed could complete to.
    pub suggestions: Vec<String>,
    /// The query the shown index hits answer.
    pub answered: String,
    /// Lists the Conversations closest in meaning to this one, until a query
    /// is typed.
    pub similar_to: Option<ConversationKey>,
}

pub struct Find {
    pub edit: TextEdit,
    pub matches: Vec<String>,
    pub current: usize,
}

pub enum Dialog {
    Settings(SettingsForm),
}

pub struct SettingsForm {
    /// Each Label's name as stored, and its name being edited.
    pub labels: Vec<(String, TextEdit)>,
    /// The Label whose delete waits for a second click.
    pub confirm_delete: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub title: String,
    pub detail: Option<String>,
    pub failed: bool,
    pub until: f64,
}

pub enum IndexStatus {
    Starting,
    Building(IndexProgress),
    Ready,
    Failed(String),
}

pub struct App {
    pub workers: Workers,
    pub settings: Settings,
    pub demo: Option<tempfile::TempDir>,
    /// Fixed "now" for demo snapshots; real time otherwise.
    pub fixed_now_ms: Option<i64>,
    /// Whether workers run in the background (off in headless tooling).
    background: bool,
    /// The folder the Archive is in, as configured.
    pub archive_path: Option<PathBuf>,
    /// Why the configured folder couldn't be opened as an Archive.
    pub archive_error: Option<String>,
    /// Why the list couldn't be read.
    pub catalog_error: Option<String>,

    pub catalog: Catalog,
    pub recent_order: RecentOrder,
    pub filter: Option<Source>,
    pub collapsed: HashSet<String>,
    pub sidebar: PaneState,
    pub sidebar_busy_until: f64,
    pub sidebar_hovered: bool,
    pub clock: f64,
    items: Vec<SidebarItem>,

    pub selected: Option<ConversationKey>,
    pub open: Option<OpenConversation>,
    pub palette: Option<Palette>,
    pub find: Option<Find>,
    pub dialog: Option<Dialog>,
    pub toasts: Vec<Toast>,
    next_toast: u64,
    pub stars: HashSet<ConversationKey>,
    pub labels: LabelBook,
    /// How many Conversations in the list have each Label.
    pub label_counts: HashMap<String, usize>,
    pub label_filter: LabelFilter,
    /// Whether the sidebar's Labels section is expanded.
    pub labels_open: bool,
    pub label_picker: Option<LabelPicker>,
    pub theme: Theme,
    pub index: IndexStatus,
    pub semantic: SemanticView,
    /// The first-start card offering semantic search.
    pub semantic_prompt: bool,
    /// Remove was clicked once in Settings; the next click deletes.
    pub semantic_confirm_remove: bool,
    /// Turned on from this window: say so once it's ready.
    pub semantic_announce: bool,
    #[cfg(semantic)]
    pub semantic_search: Option<chat_archive_lib::semantic::SemanticSearch>,
    /// Conversation to select once a refreshed list contains it.
    pending_select: Option<ConversationKey>,
    pub images: Option<ImageCache>,
    waker: Option<Waker>,
}

impl App {
    pub fn new(
        settings: Settings,
        archive_path: Option<PathBuf>,
        demo: Option<tempfile::TempDir>,
        fixed_now_ms: Option<i64>,
        background: bool,
    ) -> Self {
        let section = settings.section(SETTINGS_SECTION);
        let text = |name: &str| {
            section
                .get(name)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let filter = Source::ALL
            .into_iter()
            .find(|source| source.dir_name() == text("source_filter"));
        let label_names: Vec<String> = section
            .get("label_filter")
            .and_then(Value::as_array)
            .map(|names| {
                names
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let prompt_dismissed = section
            .get(crate::semantic::PROMPT_DISMISSED)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let recent_order = RecentOrder::from_setting(&text("recent_order"));
        let mut app = Self {
            workers: Workers::idle(),
            settings,
            demo,
            fixed_now_ms,
            background,
            archive_path: None,
            archive_error: None,
            catalog_error: None,
            catalog: Catalog::ordered_by(recent_order),
            recent_order,
            filter,
            collapsed: HashSet::new(),
            sidebar: PaneState::new(300.0).range(220.0, 520.0),
            sidebar_busy_until: 0.0,
            sidebar_hovered: false,
            clock: 0.0,
            items: Vec::new(),
            selected: None,
            open: None,
            palette: None,
            find: None,
            dialog: None,
            toasts: Vec::new(),
            next_toast: 0,
            stars: HashSet::new(),
            labels: LabelBook::default(),
            label_counts: HashMap::new(),
            label_filter: LabelFilter {
                names: label_names,
                matching: LabelMatch::from_setting(&text("label_match")),
            },
            labels_open: section
                .get("labels_open")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            label_picker: None,
            theme: Theme::from_setting(&text("theme")),
            index: IndexStatus::Starting,
            semantic: SemanticView::Unavailable,
            semantic_prompt: false,
            semantic_confirm_remove: false,
            semantic_announce: false,
            #[cfg(semantic)]
            semantic_search: None,
            pending_select: None,
            images: None,
            waker: None,
        };
        if let Some(path) = archive_path {
            app.open_archive(&path);
        }
        app.semantic_prompt = app.semantic == SemanticView::Off && !prompt_dismissed;
        app
    }

    pub fn archive(&self) -> Option<&Archive> {
        self.workers.archive.as_deref()
    }

    pub fn now_ms(&self) -> i64 {
        self.fixed_now_ms
            .unwrap_or_else(|| chrono::Utc::now().timestamp_millis())
    }

    /// This computer's folder for what is rebuilt from the Archive: the
    /// demo keeps it in its own temporary folder.
    pub(crate) fn data_dir(&self, archive: &Archive) -> PathBuf {
        match &self.demo {
            Some(dir) => dir.path().join("data"),
            None => archive.local_data_dir(),
        }
    }

    /// Switches to the Archive at `path`: everything shown so far goes, and
    /// the workers start over on it. Returns why it couldn't, if it couldn't.
    pub fn open_archive(&mut self, path: &Path) -> Option<String> {
        self.archive_path = Some(path.to_path_buf());
        let archive = match Archive::open(path) {
            Ok(archive) => Arc::new(archive),
            Err(error) => {
                let error = error.to_string();
                self.archive_error = Some(error.clone());
                self.workers = Workers::idle();
                return Some(error);
            }
        };
        self.archive_error = None;
        self.catalog_error = None;
        let data_dir = self.data_dir(&archive);
        #[cfg(semantic)]
        {
            let search = match &self.demo {
                Some(_) => {
                    chat_archive_lib::semantic::SemanticSearch::with_stand_in_model(&data_dir)
                }
                None => chat_archive_lib::semantic::SemanticSearch::for_archive(&archive),
            };
            self.semantic = SemanticView::initial(&search);
            self.semantic_search = Some(search);
        }
        self.workers = Workers::start(
            archive,
            data_dir,
            self.background,
            #[cfg(semantic)]
            self.semantic_search.clone(),
        );
        if let Some(waker) = &self.waker {
            self.workers.set_waker(waker.clone());
        }
        self.catalog = Catalog::ordered_by(self.recent_order);
        self.items.clear();
        self.selected = None;
        self.open = None;
        self.find = None;
        self.palette = None;
        self.label_picker = None;
        self.stars.clear();
        self.labels = LabelBook::default();
        self.index = IndexStatus::Starting;
        None
    }

    /// Shows the window as it is before any Archive is chosen.
    pub fn forget_archive(&mut self) {
        self.workers = Workers::idle();
        self.archive_path = None;
        self.archive_error = None;
        self.catalog_error = None;
        self.catalog = Catalog::ordered_by(self.recent_order);
        self.items.clear();
        self.selected = None;
        self.open = None;
        self.stars.clear();
        self.labels = LabelBook::default();
        self.label_counts.clear();
        self.semantic = SemanticView::Unavailable;
        self.semantic_prompt = false;
    }

    /// Opens the folder the person chose and remembers it.
    pub fn choose_archive(&mut self, path: &Path) {
        if let Err(error) = Archive::open(path) {
            self.toast(
                "That folder isn't an archive",
                Some(format!("{error}. Create one with `ca import`.")),
                true,
            );
            return;
        }
        if self.demo.is_none()
            && let Err(error) = self.settings.set_archive(path)
        {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
        self.open_archive(path);
        if !self.background {
            self.load_now();
        }
    }

    pub fn setup(&mut self, waker: Waker) {
        self.images = Some(ImageCache::new(waker.clone()));
        self.workers.set_waker(waker.clone());
        self.waker = Some(waker);
    }

    /// Loads the list and opens the newest Conversation on this thread, for
    /// deterministic demo snapshots and headless tooling.
    pub fn load_now(&mut self) {
        let Some(archive) = self.workers.archive.clone() else {
            return;
        };
        let (entries, marks) = crate::workers::load_now(&archive);
        self.apply(Message::Catalog { entries, marks });
        if let Some(first) = self.first_visible() {
            self.select(first);
            self.load_open_now();
        }
    }

    /// Reads the open Conversation's Thread on this thread.
    pub fn load_open_now(&mut self) {
        let Some(open) = &self.open else { return };
        let stored = chat_archive_lib::Stored {
            dir: open.entry.dir.clone(),
            meta: open.entry.meta.clone(),
        };
        let thread = chat_archive_lib::load_thread(&stored)
            .map(|(_, thread)| Arc::new(thread))
            .map_err(|error| error.to_string());
        let generation = open.generation;
        self.apply(Message::Thread { generation, thread });
    }

    // ----- background results -----

    /// Applies everything the workers sent. Returns whether state changed.
    pub fn drain(&mut self) -> bool {
        let mut changed = false;
        while let Ok(message) = self.workers.inbox.try_recv() {
            changed |= self.apply(message);
        }
        changed
    }

    pub(crate) fn apply(&mut self, message: Message) -> bool {
        match message {
            Message::Catalog { entries, marks } => {
                let entries = match entries {
                    Ok(entries) => entries,
                    Err(error) => {
                        self.catalog_error = Some(error);
                        return true;
                    }
                };
                self.catalog_error = None;
                let marks_changed = self.set_marks(marks);
                let first_load = !self.catalog.is_loaded();
                let selected_at = self.selected_position();
                let changed = self.catalog.merge(entries);
                if first_load || !self.sidebar_is_busy() {
                    self.catalog.resort();
                }
                if changed || first_load || marks_changed {
                    self.rebuild_items();
                }
                self.refresh_open();
                if self
                    .selected
                    .as_ref()
                    .is_some_and(|key| self.catalog.get(key).is_none())
                {
                    self.select_in_place_of_gone(selected_at);
                }
                if let Some(key) = self.pending_select.take() {
                    if self.catalog.get(&key).is_some() {
                        self.select(key);
                    } else {
                        self.pending_select = Some(key);
                    }
                } else if self.selected.is_none()
                    && let Some(first) = self.first_visible()
                {
                    self.select(first);
                }
                changed || first_load || marks_changed
            }
            Message::Marks(marks) => {
                let changed = self.set_marks(marks);
                if changed {
                    self.rebuild_items();
                }
                changed
            }
            Message::Thread { generation, thread } => {
                let Some(open) = self
                    .open
                    .as_mut()
                    .filter(|open| open.generation == generation)
                else {
                    return false;
                };
                match thread {
                    Ok(thread) => {
                        open.blocks = blocks::blocks(&thread);
                        open.thread = Some(thread);
                        open.error = None;
                        self.load_images();
                        self.refresh_find();
                    }
                    Err(error) => open.error = Some(error),
                }
                true
            }
            Message::IndexProgress(progress) => {
                self.index = IndexStatus::Building(progress);
                true
            }
            Message::IndexReady(result) => {
                let was_ready = matches!(self.index, IndexStatus::Ready);
                self.index = match result {
                    Ok(_) => IndexStatus::Ready,
                    Err(error) => IndexStatus::Failed(error),
                };
                if !was_ready && self.palette.is_some() {
                    self.update_palette();
                }
                true
            }
            Message::SearchResults { query, hits } => self.apply_search_results(query, hits),
            Message::SimilarResults { key, hits } => self.apply_similar_results(key, hits),
            #[cfg(semantic)]
            Message::Semantic(event) => self.apply_semantic_event(event),
        }
    }

    /// Takes a fresh read of the Stars and Labels. Returns whether either changed.
    fn set_marks(&mut self, (stars, labels): Marks) -> bool {
        let stars_changed = stars != self.stars;
        self.stars = stars;
        self.set_labels(labels) | stars_changed
    }

    /// Keeps the open Conversation in step with the list: a re-imported
    /// Conversation is read again, keeping what the reader had opened.
    fn refresh_open(&mut self) {
        let Some(open) = &mut self.open else { return };
        let Some(entry) = self.catalog.get(&open.key) else {
            return;
        };
        let changed =
            entry.meta.content_hash != open.entry.meta.content_hash || entry.dir != open.entry.dir;
        open.entry = entry.clone();
        if changed {
            let stored = chat_archive_lib::Stored {
                dir: entry.dir.clone(),
                meta: entry.meta.clone(),
            };
            open.generation = self.workers.open(stored);
        }
    }

    // ----- sidebar -----

    pub fn items(&self) -> &[SidebarItem] {
        &self.items
    }

    pub fn rebuild_items(&mut self) {
        let (source, labels, filter) = (self.filter, &self.labels, &self.label_filter);
        let keep = |entry: &Entry| {
            source.is_none_or(|s| entry.meta.source == s) && filter.keeps(labels, entry)
        };
        self.items = self
            .catalog
            .items(&keep, &self.collapsed, self.now_ms(), &self.stars);
        let mut counts = HashMap::new();
        for entry in self.catalog.entries() {
            for label in labels.of(entry.meta.source, &entry.meta.id) {
                *counts.entry(label.name.clone()).or_insert(0) += 1;
            }
        }
        self.label_counts = counts;
    }

    fn conversation_keys(&self) -> impl Iterator<Item = &ConversationKey> {
        self.items.iter().filter_map(|item| match item {
            SidebarItem::Conversation(key) => Some(key),
            SidebarItem::Group { .. } => None,
        })
    }

    fn selected_position(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.conversation_keys().position(|key| key == selected)
    }

    /// The selected Conversation left the list (moved or deleted on disk):
    /// open the row that took its place, or nothing.
    fn select_in_place_of_gone(&mut self, position: Option<usize>) {
        let keys: Vec<ConversationKey> = self.conversation_keys().cloned().collect();
        let replacement = position
            .and_then(|at| keys.get(at.min(keys.len().saturating_sub(1))))
            .or(keys.first())
            .cloned();
        match replacement {
            Some(key) => self.select(key),
            None => {
                self.selected = None;
                self.open = None;
            }
        }
    }

    pub(crate) fn first_visible(&self) -> Option<ConversationKey> {
        Catalog::neighbour(self.items(), None, true)
    }

    pub fn sidebar_is_busy(&self) -> bool {
        self.sidebar_hovered || self.clock < self.sidebar_busy_until
    }

    pub fn hover_sidebar(&mut self, inside: bool, clock: f64) {
        self.sidebar_hovered = inside;
        self.touch_sidebar(clock);
    }

    pub fn touch_sidebar(&mut self, clock: f64) {
        self.clock = clock;
        self.sidebar_busy_until = clock + SIDEBAR_IDLE_SECONDS;
    }

    /// Re-sorts the sidebar if it has been idle long enough. Returns whether rows moved.
    pub fn tick(&mut self, clock: f64) -> bool {
        self.clock = clock;
        let mut changed = false;
        if !self.sidebar_is_busy() && self.catalog.needs_resort() {
            self.catalog.resort();
            self.rebuild_items();
            changed = true;
        }
        if let Some(open) = &mut self.open {
            let decoded = open.images_decoded();
            if decoded != open.images_shown {
                open.images_shown = decoded;
                changed = true;
            }
        }
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.until > clock);
        changed | (self.toasts.len() != before)
    }

    pub fn set_recent_order(&mut self, order: RecentOrder) {
        self.recent_order = order;
        self.catalog.set_order_by(order);
        self.rebuild_items();
        self.save_view_settings();
    }

    pub fn set_filter(&mut self, filter: Option<Source>) {
        self.filter = filter;
        self.rebuild_items();
        self.save_view_settings();
        let gone = self
            .selected
            .as_ref()
            .is_some_and(|key| !self.items.iter().any(|item| item.is_conversation(key)));
        if gone && let Some(first) = self.first_visible() {
            self.select(first);
        }
    }

    pub fn toggle_group(&mut self, key: &str) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        self.rebuild_items();
    }

    pub fn select(&mut self, key: ConversationKey) {
        if self.selected.as_ref() == Some(&key) && self.open.is_some() {
            return;
        }
        let Some(entry) = self.catalog.get(&key).cloned() else {
            return;
        };
        let generation = self.workers.open(chat_archive_lib::Stored {
            dir: entry.dir.clone(),
            meta: entry.meta.clone(),
        });
        self.find = None;
        self.open = Some(OpenConversation {
            key: key.clone(),
            entry,
            generation,
            thread: None,
            blocks: Vec::new(),
            error: None,
            toggled: HashSet::new(),
            images: HashMap::new(),
            images_shown: 0,
        });
        self.selected = Some(key);
    }

    pub fn select_neighbour(&mut self, forward: bool) -> Option<ConversationKey> {
        let next = Catalog::neighbour(self.items(), self.selected.as_ref(), forward)?;
        self.select(next.clone());
        Some(next)
    }

    pub fn selected_entry(&self) -> Option<&Entry> {
        self.catalog.get(self.selected.as_ref()?)
    }

    // ----- thread -----

    pub fn toggle_block(&mut self, key: &str) {
        let Some(open) = &mut self.open else { return };
        if !open.toggled.remove(key) {
            open.toggled.insert(key.to_string());
        }
    }

    /// Starts decoding the open Conversation's images, off the UI thread.
    fn load_images(&mut self) {
        let (Some(cache), Some(open)) = (&self.images, &mut self.open) else {
            return;
        };
        let Some(thread) = &open.thread else { return };
        let mut images = HashMap::new();
        for part in thread.messages.iter().flat_map(|m| &m.parts) {
            if let Part::Image {
                path: Some(path), ..
            } = part
            {
                let image = open.images.remove(path).unwrap_or_else(|| {
                    cache.file_scaled(
                        open.entry.dir.join(path),
                        IMAGE_DECODE_POINTS,
                        IMAGE_DECODE_SCALE,
                    )
                });
                images.insert(path.clone(), image);
            }
        }
        open.images = images;
    }

    /// Whether everything the window shows has loaded, for `--settle`.
    pub fn settled(&self) -> bool {
        self.open
            .as_ref()
            .is_none_or(|open| open.thread.is_some() && open.images_settled())
    }

    // ----- find in conversation -----

    pub fn open_find(&mut self) {
        if self.find.is_none() && self.open.is_some() {
            let mut edit = TextEdit::new("");
            edit.focused = true;
            self.find = Some(Find {
                edit,
                matches: Vec::new(),
                current: 0,
            });
        }
    }

    pub fn refresh_find(&mut self) {
        let (Some(find), Some(open)) = (&mut self.find, &self.open) else {
            return;
        };
        let query = find.edit.text.trim().to_lowercase();
        find.matches = match (&open.thread, query.is_empty()) {
            (Some(thread), false) => open
                .blocks
                .iter()
                .filter(|block| {
                    blocks::block_text(thread, block)
                        .to_lowercase()
                        .contains(&query)
                })
                .map(|block| block.key.clone())
                .collect(),
            _ => Vec::new(),
        };
        find.current = find.current.min(find.matches.len().saturating_sub(1));
        let matches = find.matches.clone();
        if let Some(open) = &mut self.open {
            for key in matches {
                let folded = open.blocks.iter().any(|block| {
                    block.key == key
                        && matches!(
                            block.kind,
                            BlockKind::Thinking(_) | BlockKind::Tool(_) | BlockKind::Attachment(_)
                        )
                });
                if folded {
                    open.toggled.insert(key);
                }
            }
        }
    }

    pub fn step_find(&mut self, forward: bool) -> Option<String> {
        let find = self.find.as_mut()?;
        if find.matches.is_empty() {
            return None;
        }
        let len = find.matches.len();
        find.current = if forward {
            (find.current + 1) % len
        } else {
            (find.current + len - 1) % len
        };
        Some(find.matches[find.current].clone())
    }

    pub fn current_find_match(&self) -> Option<&str> {
        let find = self.find.as_ref()?;
        find.matches.get(find.current).map(String::as_str)
    }

    // ----- search palette -----

    pub fn open_palette(&mut self) {
        if self.archive().is_none() {
            return;
        }
        let mut edit = TextEdit::new("");
        edit.focused = true;
        self.palette = Some(Palette {
            edit,
            hits: Vec::new(),
            selected: 0,
            suggestions: Vec::new(),
            answered: String::new(),
            similar_to: None,
        });
        self.update_palette();
    }

    pub fn update_palette(&mut self) {
        let Some(palette) = &self.palette else { return };
        if palette.similar_to.is_some() && palette.edit.text.is_empty() {
            return;
        }
        let parsed = PaletteQuery::parse(&palette.edit.text);
        let query = parsed.text.clone();
        let title_hits = self.title_hits(&parsed);
        let suggestions = parsed
            .partial
            .as_ref()
            .map(|partial| {
                self.labels
                    .labels()
                    .iter()
                    .filter(|label| label.name.starts_with(partial.as_str()))
                    .filter(|label| label.name != *partial)
                    .map(|label| label.name.clone())
                    .collect()
            })
            .unwrap_or_default();
        if let Some(palette) = &mut self.palette {
            palette.hits = title_hits;
            palette.suggestions = suggestions;
            palette.selected = 0;
            palette.similar_to = None;
        }
        if query.chars().count() >= chat_archive_lib::SearchIndex::MIN_TERM_CHARS
            || (self.semantic.is_on() && !query.trim().is_empty())
        {
            self.workers.search(SearchRequest {
                query,
                similar_to: None,
            });
        }
    }

    fn title_hits(&self, query: &PaletteQuery) -> Vec<PaletteHit> {
        let needle = query.text.trim_matches('"').to_lowercase();
        self.catalog
            .entries()
            .filter(|entry| self.filter.is_none_or(|s| entry.meta.source == s))
            .filter(|entry| query.keeps(&self.labels, entry))
            .filter(|entry| needle.is_empty() || entry.title.to_lowercase().contains(&needle))
            .take(if needle.is_empty() { 12 } else { 50 })
            .map(|entry| PaletteHit {
                key: entry.key(),
                snippet: None,
                by_meaning: false,
            })
            .collect()
    }

    pub fn apply_search_results(&mut self, query: String, hits: Vec<SearchHit>) -> bool {
        let Some(palette) = &self.palette else {
            return false;
        };
        let parsed = PaletteQuery::parse(&palette.edit.text);
        if parsed.text != query {
            return false;
        }
        let mut seen: HashMap<ConversationKey, usize> = palette
            .hits
            .iter()
            .enumerate()
            .map(|(i, hit)| (hit.key.clone(), i))
            .collect();
        let mut snippets = Vec::new();
        let mut content_hits = Vec::new();
        for hit in hits {
            let Some(entry) = self.catalog.find_id(hit.source, &hit.id) else {
                continue;
            };
            if !parsed.keeps(&self.labels, entry)
                || self.filter.is_some_and(|s| s != entry.meta.source)
            {
                continue;
            }
            let key = entry.key();
            let snippet = Some((hit.snippet, hit.matches));
            match seen.get(&key) {
                Some(&at) => snippets.push((at, snippet)),
                None => {
                    seen.insert(key.clone(), usize::MAX);
                    content_hits.push(PaletteHit {
                        key,
                        snippet,
                        by_meaning: hit.found_by == FoundBy::Meaning,
                    });
                }
            }
        }
        let palette = self.palette.as_mut().expect("checked above");
        for (at, snippet) in snippets {
            if let Some(hit) = palette.hits.get_mut(at)
                && hit.snippet.is_none()
            {
                hit.snippet = snippet;
            }
        }
        palette.hits.extend(content_hits);
        palette.answered = query;
        true
    }

    pub fn pick_palette(&mut self, index: usize) -> Option<ConversationKey> {
        let palette = self.palette.take()?;
        let key = palette.hits.into_iter().nth(index)?.key;
        if self.filter.is_some_and(|s| s != key.source) {
            self.filter = None;
        }
        let entry = self.catalog.get(&key).cloned();
        if entry
            .as_ref()
            .is_some_and(|entry| !self.label_filter.keeps(&self.labels, entry))
        {
            self.label_filter.names.clear();
        }
        if let Some(entry) = entry {
            let group = DateGroup::of(entry.time_ms(self.recent_order), self.now_ms());
            self.collapsed.remove(&group.key());
            self.collapsed.remove("starred");
        }
        self.rebuild_items();
        self.select(key.clone());
        Some(key)
    }

    // ----- toasts -----

    pub fn toast(&mut self, title: &str, detail: Option<String>, failed: bool) {
        self.next_toast += 1;
        self.toasts.push(Toast {
            id: self.next_toast,
            title: title.to_string(),
            detail,
            failed,
            until: self.clock
                + if failed {
                    LONG_TOAST_SECONDS
                } else {
                    TOAST_SECONDS
                },
        });
    }

    // ----- stars -----

    pub fn is_starred(&self, key: &ConversationKey) -> bool {
        self.stars.contains(key)
    }

    pub fn toggle_star(&mut self, key: &ConversationKey) {
        let Some(stars) = self.archive().map(Archive::stars) else {
            return;
        };
        let starred = !self.is_starred(key);
        match stars.set(key.source, &key.id, starred) {
            Ok(()) => {
                if starred {
                    self.stars.insert(key.clone());
                } else {
                    self.stars.remove(key);
                }
                self.rebuild_items();
            }
            Err(error) => self.toast("Couldn't change the star", Some(error.to_string()), true),
        }
    }

    pub fn archive_labels(&self) -> Option<Labels> {
        self.archive().map(Archive::labels)
    }

    // ----- settings -----

    pub fn set_theme(&mut self, theme: Theme) {
        self.theme = theme;
        self.save_view_settings();
    }

    pub(crate) fn save_view_settings(&mut self) {
        let recent_order = self.recent_order.setting();
        let filter = self.filter.map(Source::dir_name).unwrap_or("all");
        let theme = self.theme.setting();
        let label_filter = self.label_filter.names.clone();
        let label_match = self.label_filter.matching.setting();
        let labels_open = self.labels_open;
        let result =
            self.settings
                .update_section(SETTINGS_SECTION, |section: &mut Map<String, Value>| {
                    section.insert("recent_order".into(), json!(recent_order));
                    section.insert("source_filter".into(), json!(filter));
                    section.insert("theme".into(), json!(theme));
                    section.insert("label_filter".into(), json!(label_filter));
                    section.insert("label_match".into(), json!(label_match));
                    section.insert("labels_open".into(), json!(labels_open));
                });
        if let Err(error) = result {
            self.toast("Couldn't save settings", Some(error.to_string()), true);
        }
    }

    pub fn open_settings(&mut self) {
        self.dialog = Some(Dialog::Settings(SettingsForm {
            labels: self.label_edits(),
            confirm_delete: None,
        }));
    }

    pub fn rebuild_index(&mut self) {
        self.index = IndexStatus::Starting;
        self.workers.rebuild_index();
    }

    /// The Archive's folder for display: under the home directory as `~/…`
    /// (and in the demo just its name, so snapshots don't show a temporary
    /// directory).
    pub fn display_archive_path(&self) -> String {
        let Some(path) = &self.archive_path else {
            return String::new();
        };
        if self.demo.is_some() {
            return path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        match dirs::home_dir().and_then(|home| path.strip_prefix(home).ok().map(Path::to_owned)) {
            Some(rest) => format!("~/{}", rest.display()),
            None => path.display().to_string(),
        }
    }

    /// A path inside the Archive, relative to it.
    pub fn relative_to_archive(&self, path: &Path) -> String {
        self.archive()
            .and_then(|archive| path.strip_prefix(archive.root()).ok())
            .unwrap_or(path)
            .display()
            .to_string()
    }
}
