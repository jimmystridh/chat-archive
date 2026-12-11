//! Work that runs off the UI thread. Each worker sends its results to the
//! app's inbox and wakes the window; `App::drain` applies them in `poll`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use chat_archive_lib::{
    Archive, IndexProgress, LabelBook, SearchHit, SearchIndex, Stored, SyncStats, Thread,
};
use rune::Waker;

use crate::catalog::{self, ConversationKey, Entry};

/// The list is re-read when the Archive changes on disk, at most this often
/// while it keeps changing (an import writing thousands of folders).
const CATALOG_MIN_INTERVAL: Duration = Duration::from_secs(2);
/// Between reloads the worker rests at least this many times as long as the
/// last reload took, so a slow (synced) Archive never keeps a core busy.
const CATALOG_REST_FACTOR: u32 = 5;
/// And at least this often, in case a change was not reported.
const CATALOG_FALLBACK: Duration = Duration::from_secs(300);
/// Search hits asked of each index.
const SEARCH_HITS: usize = 50;
/// How often the semantic index embeds new and changed Conversations.
#[cfg(semantic)]
const SEMANTIC_INTERVAL: Duration = Duration::from_secs(300);
/// The word search index, in the Archive's local data folder (as `ca` keeps it).
const INDEX_FILE: &str = "search.sqlite";
/// The Archive's Stars and Labels files (docs/FORMAT.md).
const LABELS_FILE: &str = "labels.json";
const STARS_FILE: &str = "stars.json";

pub type Marks = (HashSet<ConversationKey>, LabelBook);

pub enum Message {
    Catalog {
        entries: Result<Vec<Entry>, String>,
        marks: Marks,
    },
    /// Stars or Labels changed on disk, and nothing else.
    Marks(Marks),
    Thread {
        generation: u64,
        thread: Result<Arc<Thread>, String>,
    },
    IndexProgress(IndexProgress),
    IndexReady(Result<SyncStats, String>),
    SearchResults {
        query: String,
        hits: Vec<SearchHit>,
    },
    /// Conversations closest in meaning to `key`.
    SimilarResults {
        key: ConversationKey,
        hits: Vec<SearchHit>,
    },
    #[cfg(semantic)]
    Semantic(chat_archive_lib::semantic::SemanticEvent),
}

pub struct SearchRequest {
    pub query: String,
    /// Asks for the Conversations closest in meaning to this one instead.
    pub similar_to: Option<ConversationKey>,
}

#[derive(Clone)]
pub struct Outbox {
    tx: Sender<Message>,
    waker: Arc<OnceLock<Waker>>,
}

impl Outbox {
    pub fn send(&self, message: Message) -> bool {
        let sent = self.tx.send(message).is_ok();
        if let Some(wake) = self.waker.get() {
            wake();
        }
        sent
    }
}

enum CatalogEvent {
    /// Conversations were added, changed or removed.
    Changed,
    /// Only `stars.json` or `labels.json` changed.
    Marks,
    Refresh,
}

enum IndexEvent {
    Conversations(Arc<Vec<Stored>>),
    Rebuild,
}

pub struct Workers {
    pub archive: Option<Arc<Archive>>,
    outbox: Outbox,
    pub inbox: Receiver<Message>,
    waker: Arc<OnceLock<Waker>>,
    catalog: Option<Sender<CatalogEvent>>,
    _watcher: Option<notify::RecommendedWatcher>,
    open_generation: u64,
    search: Option<Sender<SearchRequest>>,
    index_events: Option<Sender<IndexEvent>>,
    index: Arc<Mutex<Option<Arc<SearchIndex>>>>,
    #[cfg(semantic)]
    semantic: Option<Arc<chat_archive_lib::semantic::SemanticWorker>>,
}

impl Workers {
    /// Workers for no Archive: nothing to list or search.
    pub fn idle() -> Self {
        Self::with(None)
    }

    /// Workers for `archive`, keeping what they rebuild from it (the search
    /// indexes) in `data_dir`. Without `background`, nothing runs until asked.
    pub fn start(
        archive: Arc<Archive>,
        data_dir: PathBuf,
        background: bool,
        #[cfg(semantic)] semantic: Option<chat_archive_lib::semantic::SemanticSearch>,
    ) -> Self {
        let mut workers = Self::with(Some(archive.clone()));
        if background {
            let (catalog, catalog_events) = mpsc::channel();
            workers._watcher = watch(archive.root(), catalog.clone());
            workers.catalog = Some(catalog);
            let index_events = workers.spawn_index(data_dir);
            workers.spawn_catalog(archive.clone(), catalog_events, index_events);
            #[cfg(semantic)]
            if let Some(semantic) = semantic {
                workers.spawn_semantic(archive.root(), semantic);
            }
            workers.spawn_search();
        }
        workers
    }

    fn with(archive: Option<Arc<Archive>>) -> Self {
        let (tx, inbox) = mpsc::channel();
        let waker = Arc::new(OnceLock::new());
        let outbox = Outbox {
            tx,
            waker: waker.clone(),
        };
        Self {
            archive,
            outbox,
            inbox,
            waker,
            catalog: None,
            _watcher: None,
            open_generation: 0,
            search: None,
            index_events: None,
            index: Arc::new(Mutex::new(None)),
            #[cfg(semantic)]
            semantic: None,
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        let _ = self.waker.set(waker);
    }

    pub fn outbox(&self) -> Outbox {
        self.outbox.clone()
    }

    /// Re-reads the list now.
    pub fn refresh_catalog(&self) {
        if let Some(catalog) = &self.catalog {
            let _ = catalog.send(CatalogEvent::Refresh);
        }
    }

    fn spawn_catalog(
        &self,
        archive: Arc<Archive>,
        events: Receiver<CatalogEvent>,
        index: Sender<IndexEvent>,
    ) {
        let outbox = self.outbox();
        thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                let mut changed_since: Option<Instant> = None;
                loop {
                    let loaded_at = Instant::now();
                    let stored = archive.conversations().map_err(|e| e.to_string());
                    let entries = stored.as_ref().map_err(Clone::clone).map(|stored| {
                        stored
                            .iter()
                            .map(|s| Entry::from_stored(s.meta.clone(), s.dir.clone()))
                            .collect()
                    });
                    if let Ok(stored) = stored {
                        let _ = index.send(IndexEvent::Conversations(Arc::new(stored)));
                    }
                    let min_interval =
                        CATALOG_MIN_INTERVAL.max(loaded_at.elapsed() * CATALOG_REST_FACTOR);
                    let marks = read_marks(&archive);
                    if !outbox.send(Message::Catalog { entries, marks }) {
                        return;
                    }
                    changed_since = changed_since.filter(|at| *at > loaded_at);
                    loop {
                        let wait = match changed_since {
                            Some(_) => min_interval.saturating_sub(loaded_at.elapsed()),
                            None => CATALOG_FALLBACK,
                        };
                        match events.recv_timeout(wait) {
                            Ok(CatalogEvent::Refresh) => break,
                            Ok(CatalogEvent::Changed) => {
                                changed_since.get_or_insert_with(Instant::now);
                            }
                            Ok(CatalogEvent::Marks) => {
                                if !outbox.send(Message::Marks(read_marks(&archive))) {
                                    return;
                                }
                            }
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                }
            })
            .expect("spawn catalog worker");
    }

    /// Drops the search index and builds it again from the whole Archive.
    pub fn rebuild_index(&self) {
        if let Some(events) = &self.index_events {
            let _ = events.send(IndexEvent::Rebuild);
        }
    }

    fn spawn_index(&mut self, data_dir: PathBuf) -> Sender<IndexEvent> {
        let (events, inbox) = mpsc::channel::<IndexEvent>();
        self.index_events = Some(events.clone());
        let outbox = self.outbox();
        let shared = self.index.clone();
        thread::Builder::new()
            .name("search-index".into())
            .spawn(move || {
                let index = match SearchIndex::open(&data_dir.join(INDEX_FILE)) {
                    Ok(index) => Arc::new(index),
                    Err(error) => {
                        outbox.send(Message::IndexReady(Err(error.to_string())));
                        return;
                    }
                };
                *shared.lock().expect("index") = Some(index.clone());
                let mut conversations: Arc<Vec<Stored>> = Arc::default();
                while let Ok(event) = inbox.recv() {
                    let mut rebuild = false;
                    let mut pending = Some(event);
                    while let Some(event) = pending.take().or_else(|| inbox.try_recv().ok()) {
                        match event {
                            IndexEvent::Conversations(latest) => conversations = latest,
                            IndexEvent::Rebuild => rebuild = true,
                        }
                    }
                    if rebuild && let Err(error) = index.clear() {
                        outbox.send(Message::IndexReady(Err(error.to_string())));
                        continue;
                    }
                    let mut last_progress = Instant::now();
                    let result = index.sync(&conversations, |progress| {
                        if last_progress.elapsed() > Duration::from_millis(200) {
                            last_progress = Instant::now();
                            outbox.send(Message::IndexProgress(progress));
                        }
                    });
                    if !outbox.send(Message::IndexReady(result.map_err(|e| e.to_string()))) {
                        return;
                    }
                }
            })
            .expect("spawn index worker");
        events
    }

    #[cfg(semantic)]
    fn spawn_semantic(
        &mut self,
        root: &Path,
        semantic: chat_archive_lib::semantic::SemanticSearch,
    ) {
        let outbox = self.outbox();
        self.semantic = Some(Arc::new(chat_archive_lib::semantic::SemanticWorker::spawn(
            root.to_path_buf(),
            semantic,
            SEMANTIC_INTERVAL,
            move |event| {
                outbox.send(Message::Semantic(event));
            },
        )));
    }

    /// Turns semantic search on or off, or rebuilds its index; progress and
    /// results arrive as `Message::Semantic`.
    #[cfg(semantic)]
    pub fn semantic(&self, request: chat_archive_lib::semantic::SemanticRequest) {
        if let Some(worker) = &self.semantic {
            worker.request(request);
        }
    }

    pub(crate) fn spawn_search(&mut self) {
        let (tx, requests) = mpsc::channel::<SearchRequest>();
        self.search = Some(tx);
        let outbox = self.outbox();
        let shared = self.index.clone();
        #[cfg(semantic)]
        let semantic = self.semantic.clone();
        thread::Builder::new()
            .name("search".into())
            .spawn(move || {
                while let Ok(mut request) = requests.recv() {
                    while let Ok(newer) = requests.try_recv() {
                        request = newer;
                    }
                    if let Some(key) = request.similar_to {
                        #[cfg(semantic)]
                        let hits = semantic_similar(semantic.as_deref(), &key);
                        #[cfg(not(semantic))]
                        let hits = Vec::new();
                        if !outbox.send(Message::SimilarResults { key, hits }) {
                            return;
                        }
                        continue;
                    }
                    let index = shared.lock().expect("index").clone();
                    let hits = match index {
                        #[cfg(semantic)]
                        Some(index) => semantic_search(&index, semantic.as_deref(), &request.query),
                        #[cfg(not(semantic))]
                        Some(index) => index
                            .search(&request.query, SEARCH_HITS)
                            .unwrap_or_default(),
                        None => Vec::new(),
                    };
                    let query = request.query;
                    if !outbox.send(Message::SearchResults { query, hits }) {
                        return;
                    }
                }
            })
            .expect("spawn search worker");
    }

    pub fn search(&self, request: SearchRequest) {
        if let Some(search) = &self.search {
            let _ = search.send(request);
        }
    }

    /// Reads `stored`'s Thread. Returns the generation its message carries,
    /// so a slow read never replaces a Conversation opened after it.
    pub fn open(&mut self, stored: Stored) -> u64 {
        self.open_generation += 1;
        let generation = self.open_generation;
        let outbox = self.outbox();
        thread::Builder::new()
            .name("thread".into())
            .spawn(move || {
                let thread = chat_archive_lib::load_thread(&stored)
                    .map(|(_, thread)| Arc::new(thread))
                    .map_err(|error| error.to_string());
                outbox.send(Message::Thread { generation, thread });
            })
            .expect("spawn thread reader");
        generation
    }
}

#[cfg(semantic)]
fn semantic_similar(
    worker: Option<&chat_archive_lib::semantic::SemanticWorker>,
    key: &ConversationKey,
) -> Vec<SearchHit> {
    use chat_archive_lib::semantic::hybrid;
    worker
        .and_then(|worker| worker.handles())
        .and_then(|handles| handles.index.similar(key.source, &key.id, SEARCH_HITS).ok())
        .map(hybrid::meaning_hits)
        .unwrap_or_default()
}

#[cfg(semantic)]
fn semantic_search(
    index: &SearchIndex,
    worker: Option<&chat_archive_lib::semantic::SemanticWorker>,
    query: &str,
) -> Vec<SearchHit> {
    use chat_archive_lib::semantic::{Meaning, SearchMode, hybrid};
    let handles = worker.and_then(|worker| worker.handles());
    let mut embedder = handles.as_ref().map(|h| h.embedder.clone());
    let meaning = handles
        .as_ref()
        .zip(embedder.as_mut())
        .map(|(handles, embedder)| Meaning {
            index: &handles.index,
            embedder,
        });
    hybrid::search(index, meaning, query, SearchMode::Both, SEARCH_HITS, None).unwrap_or_default()
}

pub fn read_marks(archive: &Archive) -> Marks {
    let stars = archive
        .stars()
        .read()
        .into_iter()
        .map(|(source, id)| ConversationKey { source, id })
        .collect();
    (stars, archive.labels().read())
}

/// Lists the Archive on this thread, for demo snapshots and tests.
pub fn load_now(archive: &Archive) -> (Result<Vec<Entry>, String>, Marks) {
    (catalog::load(archive), read_marks(archive))
}

/// What a change under the Archive means for the list.
fn classify(root: &Path, path: &Path) -> Option<CatalogEvent> {
    let relative = path.strip_prefix(root).ok()?;
    let name = path.file_name()?.to_string_lossy();
    if name.starts_with('.') {
        return None;
    }
    if relative.components().count() == 1 {
        return match name.as_ref() {
            LABELS_FILE | STARS_FILE => Some(CatalogEvent::Marks),
            _ => None,
        };
    }
    let ignored = relative.components().any(|part| {
        let part = part.as_os_str();
        part == "_exports" || part == "files"
    });
    let derived = matches!(name.as_ref(), "conversation.md" | "conversation.json");
    (!ignored && !derived).then_some(CatalogEvent::Changed)
}

/// Reports changes under the Archive to the catalog worker.
fn watch(root: &Path, catalog: Sender<CatalogEvent>) -> Option<notify::RecommendedWatcher> {
    use notify::{RecursiveMode, Watcher};
    let watched = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let base = watched.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if event.kind.is_access() {
            return;
        }
        let mut changed = false;
        let mut marks = false;
        for path in &event.paths {
            match classify(&base, path) {
                Some(CatalogEvent::Changed) => changed = true,
                Some(CatalogEvent::Marks) => marks = true,
                _ => {}
            }
        }
        if changed {
            let _ = catalog.send(CatalogEvent::Changed);
        } else if marks {
            let _ = catalog.send(CatalogEvent::Marks);
        }
    })
    .ok()?;
    watcher.watch(&watched, RecursiveMode::Recursive).ok()?;
    Some(watcher)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_conversation_metadata_and_marks_matter() {
        let root = Path::new("/a");
        let kind = |path: &str| match classify(root, Path::new(path)) {
            Some(CatalogEvent::Changed) => "changed",
            Some(CatalogEvent::Marks) => "marks",
            _ => "-",
        };
        assert_eq!(kind("/a/stars.json"), "marks");
        assert_eq!(kind("/a/labels.json"), "marks");
        assert_eq!(kind("/a/.labels.json.partial"), "-");
        assert_eq!(
            kind("/a/claude/conversations/2025/03/x · 1/meta.json"),
            "changed"
        );
        assert_eq!(kind("/a/claude/conversations/2025/03/x · 1"), "changed");
        assert_eq!(
            kind("/a/claude/conversations/2025/03/x · 1/conversation.md"),
            "-"
        );
        assert_eq!(
            kind("/a/chatgpt/conversations/2025/03/x · 1/files/f/a.png"),
            "-"
        );
        assert_eq!(
            kind("/a/_exports/claude/2026-12-10/conversations.json"),
            "-"
        );
    }
}
