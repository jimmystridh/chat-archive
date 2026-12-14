//! The semantic index: one vector per Passage, in `semantic.sqlite` next to
//! the word index, outside the Archive. Vectors are stored as int8 with a
//! per-vector scale and searched by brute force in memory, which takes
//! milliseconds at the size of a personal Archive.

use fs2::FileExt;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::embedder::Embedder;
use super::passages::passages;
use crate::archive::Stored;
use crate::error::{Error, IoContext, Result};
use crate::import::load_thread;
use crate::meta::Source;
use crate::search::{IndexProgress, SyncStats, key};

const SCHEMA_VERSION: i64 = 1;
/// Longest excerpt of the best Passage shown with a hit.
const SNIPPET_CHARS: usize = 240;
/// Written work is committed at least this often, so an interrupted first
/// build keeps what it finished.
const COMMIT_EVERY: Duration = Duration::from_secs(2);

pub struct SemanticIndex {
    path: PathBuf,
    conn: Mutex<Connection>,
    /// The loaded vectors, and SQLite's `data_version` when they were read:
    /// it changes when another connection (another frontend) commits.
    vectors: Mutex<Option<(i64, Arc<Vectors>)>>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SemanticHit {
    pub source: Source,
    pub id: String,
    /// The start of the Passage that matched best.
    pub passage: String,
    /// Cosine similarity of that Passage, from -1 to 1.
    pub score: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SemanticStats {
    pub conversations: usize,
    pub passages: usize,
}

/// Every stored vector, flattened for scanning.
struct Vectors {
    dimensions: usize,
    rows: Vec<VectorRow>,
    values: Vec<i8>,
}

struct VectorRow {
    doc: i64,
    ord: i64,
    scale: f32,
}

type Pending = (usize, Vec<String>, Vec<Vec<f32>>);

fn sql(error: rusqlite::Error) -> Error {
    Error::Semantic(format!("semantic index: {error}"))
}

fn source_named(name: &str) -> Option<Source> {
    Source::ALL
        .into_iter()
        .find(|source| source.dir_name() == name)
}

impl SemanticIndex {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).at(parent)?;
        }
        let conn = Connection::open(path).map_err(sql)?;
        conn.busy_timeout(Duration::from_secs(30)).map_err(sql)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(sql)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sql)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(sql)?;
        if version != SCHEMA_VERSION {
            conn.execute_batch(
                "DROP TABLE IF EXISTS info;
                 DROP TABLE IF EXISTS conversations;
                 DROP TABLE IF EXISTS passages;",
            )
            .map_err(sql)?;
        }
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS info (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS conversations (
                 doc INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE,
                 source TEXT NOT NULL, id TEXT NOT NULL, stamp TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS passages (
                 doc INTEGER NOT NULL, ord INTEGER NOT NULL, text TEXT NOT NULL,
                 scale REAL NOT NULL, vector BLOB NOT NULL, PRIMARY KEY (doc, ord));
             PRAGMA user_version = {SCHEMA_VERSION};"
        ))
        .map_err(sql)?;
        Ok(Self {
            path: path.to_path_buf(),
            conn: Mutex::new(conn),
            vectors: Mutex::new(None),
        })
    }

    /// The index file in an Archive's local data folder.
    pub fn path_for(data_dir: &Path) -> PathBuf {
        data_dir.join("semantic.sqlite")
    }

    /// Embeds new and changed Conversations (by `meta.content_hash`) and drops
    /// ones no longer there, newest first. Returns `None` without doing
    /// anything when another frontend is already syncing. Stops between
    /// Conversations once `cancel` is set, keeping what it finished, and
    /// returns [`Error::Cancelled`].
    pub fn sync(
        &self,
        conversations: &[Stored],
        embedder: &mut dyn Embedder,
        mut progress: impl FnMut(IndexProgress),
        cancel: &AtomicBool,
    ) -> Result<Option<SyncStats>> {
        let lock_path = self.path.with_extension("sqlite.sync-lock");
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
            .at(&lock_path)?;
        if lock.try_lock_exclusive().is_err() {
            return Ok(None);
        }

        self.use_model(embedder.model_id())?;
        let known = self.stamps()?;
        let mut current: Vec<(String, &Stored)> = conversations
            .iter()
            .map(|stored| (key(stored.meta.source, &stored.meta.id), stored))
            .collect();
        current.sort_by_key(|(_, stored)| std::cmp::Reverse(stored.meta.updated_at));
        let removed: Vec<&String> = {
            let current_keys: HashSet<&String> = current.iter().map(|(key, _)| key).collect();
            known
                .keys()
                .filter(|key| !current_keys.contains(key))
                .collect()
        };
        let stale: Vec<&(String, &Stored)> = current
            .iter()
            .filter(|(key, stored)| known.get(key) != Some(&stored.meta.content_hash))
            .collect();

        {
            let mut conn = self.conn.lock().expect("semantic index");
            let tx = conn.transaction().map_err(sql)?;
            for key in &removed {
                delete(&tx, key)?;
            }
            tx.commit().map_err(sql)?;
        }
        if !removed.is_empty() {
            self.forget_vectors();
        }

        let total = stale.len();
        progress(IndexProgress { done: 0, total });
        let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(4));
        let next = AtomicUsize::new(0);
        let (sender, receiver) = mpsc::sync_channel::<(usize, Vec<String>)>(workers * 2);
        let result = std::thread::scope(|scope| -> Result<usize> {
            for _ in 0..workers {
                let sender = sender.clone();
                let (stale, next) = (&stale, &next);
                scope.spawn(move || {
                    loop {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let at = next.fetch_add(1, Ordering::Relaxed);
                        let Some((_, stored)) = stale.get(at) else {
                            break;
                        };
                        let texts = load_thread(stored)
                            .map(|(_, thread)| passages(Some(&stored.meta.title), &thread))
                            .unwrap_or_default();
                        if sender.send((at, texts)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);

            let mut pending: Vec<Pending> = Vec::new();
            let mut last_commit = Instant::now();
            let mut done = 0;
            for (at, texts) in receiver.iter() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let vectors = embedder.embed_passages(&texts)?;
                pending.push((at, texts, vectors));
                done += 1;
                if last_commit.elapsed() >= COMMIT_EVERY {
                    self.write(&stale, pending.drain(..))?;
                    last_commit = Instant::now();
                }
                progress(IndexProgress { done, total });
            }
            self.write(&stale, pending.drain(..))?;
            Ok(done)
        });
        let done = result?;
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        Ok(Some(SyncStats {
            indexed: done,
            unchanged: current.len() - total,
            removed: removed.len(),
        }))
    }

    /// Conversations whose Passages are closest in meaning to `query`, best
    /// first, one hit per Conversation.
    pub fn search(
        &self,
        embedder: &mut dyn Embedder,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SemanticHit>> {
        self.search_where(embedder, query, limit, &|_, _| true)
    }

    /// [`Self::search`] among the Conversations `keep` accepts.
    pub fn search_where(
        &self,
        embedder: &mut dyn Embedder,
        query: &str,
        limit: usize,
        keep: &dyn Fn(Source, &str) -> bool,
    ) -> Result<Vec<SemanticHit>> {
        if query.trim().is_empty() || self.model()?.as_deref() != Some(embedder.model_id()) {
            return Ok(Vec::new());
        }
        let floor = embedder.relevance_floor();
        let query = embedder.embed_query(query)?;
        let mut hits = self.nearest(&query, None, limit, keep)?;
        hits.retain(|hit| hit.score >= floor);
        Ok(hits)
    }

    /// Conversations closest in meaning to the given one, best first.
    pub fn similar(&self, source: Source, id: &str, limit: usize) -> Result<Vec<SemanticHit>> {
        let Some(doc) = self.doc(source, id)? else {
            return Ok(Vec::new());
        };
        let vectors = self.vectors()?;
        let mut centroid = vec![0.0; vectors.dimensions];
        for (at, row) in vectors.rows.iter().enumerate() {
            if row.doc == doc {
                for (sum, value) in centroid.iter_mut().zip(vectors.row(at)) {
                    *sum += *value as f32 * row.scale;
                }
            }
        }
        if centroid.iter().all(|value| *value == 0.0) {
            return Ok(Vec::new());
        }
        let centroid = super::embedder::normalize(centroid);
        self.nearest(&centroid, Some(doc), limit, &|_, _| true)
    }

    /// Where each embedded Conversation sits in meaning: the mean of its
    /// Passage vectors, normalised, in a stable order.
    pub fn conversation_vectors(&self) -> Result<Vec<super::ConversationVector>> {
        let vectors = self.vectors()?;
        let mut sums: HashMap<i64, Vec<f32>> = HashMap::new();
        for (at, row) in vectors.rows.iter().enumerate() {
            let sum = sums
                .entry(row.doc)
                .or_insert_with(|| vec![0.0; vectors.dimensions]);
            for (total, value) in sum.iter_mut().zip(vectors.row(at)) {
                *total += *value as f32 * row.scale;
            }
        }
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn
            .prepare("SELECT doc, source, id FROM conversations ORDER BY source, id")
            .map_err(sql)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(sql)?;
        let mut found = Vec::new();
        for row in rows {
            let (doc, source, id) = row.map_err(sql)?;
            let (Some(source), Some(sum)) = (source_named(&source), sums.remove(&doc)) else {
                continue;
            };
            if sum.iter().all(|value| *value == 0.0) {
                continue;
            }
            found.push(super::ConversationVector {
                source,
                id,
                vector: super::embedder::normalize(sum),
            });
        }
        Ok(found)
    }

    /// Whether the Conversation has been embedded in its current state.
    pub fn contains(&self, source: Source, id: &str) -> Result<bool> {
        Ok(self.doc(source, id)?.is_some())
    }

    pub fn stats(&self) -> Result<SemanticStats> {
        let conn = self.conn.lock().expect("semantic index");
        let count = |table: &str| -> Result<usize> {
            let count: i64 = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .map_err(sql)?;
            Ok(count as usize)
        };
        Ok(SemanticStats {
            conversations: count("conversations")?,
            passages: count("passages")?,
        })
    }

    /// Forgets every vector; the next `sync` embeds everything again.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().expect("semantic index");
        conn.execute_batch("DELETE FROM passages; DELETE FROM conversations;")
            .map_err(sql)?;
        drop(conn);
        self.forget_vectors();
        Ok(())
    }

    fn nearest(
        &self,
        query: &[f32],
        skip: Option<i64>,
        limit: usize,
        keep: &dyn Fn(Source, &str) -> bool,
    ) -> Result<Vec<SemanticHit>> {
        let vectors = self.vectors()?;
        if vectors.dimensions != query.len() {
            return Ok(Vec::new());
        }
        let kept = self.kept_docs(keep)?;
        let mut best: HashMap<i64, (f32, i64)> = HashMap::new();
        for (at, row) in vectors.rows.iter().enumerate() {
            if Some(row.doc) == skip || !kept.contains(&row.doc) {
                continue;
            }
            let dot: f32 = vectors
                .row(at)
                .iter()
                .zip(query)
                .map(|(value, weight)| *value as f32 * weight)
                .sum();
            let score = dot * row.scale;
            let entry = best.entry(row.doc).or_insert((f32::MIN, row.ord));
            if score > entry.0 {
                *entry = (score, row.ord);
            }
        }
        let mut ranked: Vec<(i64, f32, i64)> = best
            .into_iter()
            .map(|(doc, (score, ord))| (doc, score, ord))
            .collect();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        ranked.truncate(limit);

        let conn = self.conn.lock().expect("semantic index");
        let mut hits = Vec::with_capacity(ranked.len());
        for (doc, score, ord) in ranked {
            let found = conn
                .query_row(
                    "SELECT c.source, c.id, p.text FROM conversations c
                     JOIN passages p ON p.doc = c.doc AND p.ord = ?2
                     WHERE c.doc = ?1",
                    params![doc, ord],
                    |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()
                .map_err(sql)?;
            if let Some((source, id, text)) = found
                && let Some(source) = source_named(&source)
            {
                hits.push(SemanticHit {
                    source,
                    id,
                    passage: excerpt(&text),
                    score,
                });
            }
        }
        Ok(hits)
    }

    fn write(
        &self,
        stale: &[&(String, &Stored)],
        done: impl Iterator<Item = Pending>,
    ) -> Result<()> {
        let mut conn = self.conn.lock().expect("semantic index");
        let tx = conn.transaction().map_err(sql)?;
        let mut wrote = false;
        for (at, texts, vectors) in done {
            let (key, stored) = stale[at];
            delete(&tx, key)?;
            tx.execute(
                "INSERT INTO conversations (key, source, id, stamp) VALUES (?1, ?2, ?3, ?4)",
                params![
                    key,
                    stored.meta.source.dir_name(),
                    stored.meta.id,
                    stored.meta.content_hash
                ],
            )
            .map_err(sql)?;
            let doc = tx.last_insert_rowid();
            for (ord, (text, vector)) in texts.iter().zip(&vectors).enumerate() {
                let (scale, values) = quantize(vector);
                tx.execute(
                    "INSERT INTO passages (doc, ord, text, scale, vector) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![doc, ord as i64, text, scale as f64, values],
                )
                .map_err(sql)?;
            }
            wrote = true;
        }
        tx.commit().map_err(sql)?;
        drop(conn);
        if wrote {
            self.forget_vectors();
        }
        Ok(())
    }

    /// Records the model in use, dropping every vector made by another one.
    fn use_model(&self, model: &str) -> Result<()> {
        if self.model()?.as_deref() == Some(model) {
            return Ok(());
        }
        self.clear()?;
        let conn = self.conn.lock().expect("semantic index");
        conn.execute(
            "INSERT OR REPLACE INTO info (key, value) VALUES ('model', ?1)",
            [model],
        )
        .map_err(sql)?;
        Ok(())
    }

    fn model(&self) -> Result<Option<String>> {
        let conn = self.conn.lock().expect("semantic index");
        conn.query_row("SELECT value FROM info WHERE key = 'model'", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(sql)
    }

    fn kept_docs(&self, keep: &dyn Fn(Source, &str) -> bool) -> Result<HashSet<i64>> {
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn
            .prepare("SELECT doc, source, id FROM conversations")
            .map_err(sql)?;
        let docs = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(sql)?
            .filter_map(|row| row.ok())
            .filter(|(_, source, id)| source_named(source).is_some_and(|s| keep(s, id)))
            .map(|(doc, ..)| doc)
            .collect();
        Ok(docs)
    }

    fn doc(&self, source: Source, id: &str) -> Result<Option<i64>> {
        let conn = self.conn.lock().expect("semantic index");
        conn.query_row(
            "SELECT doc FROM conversations WHERE key = ?1",
            [key(source, id)],
            |row| row.get(0),
        )
        .optional()
        .map_err(sql)
    }

    fn stamps(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().expect("semantic index");
        let mut stmt = conn
            .prepare("SELECT key, stamp FROM conversations")
            .map_err(sql)?;
        let stamps = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(sql)?
            .collect::<std::result::Result<_, _>>()
            .map_err(sql)?;
        Ok(stamps)
    }

    fn forget_vectors(&self) {
        *self.vectors.lock().expect("semantic vectors") = None;
    }

    fn vectors(&self) -> Result<Arc<Vectors>> {
        let mut cached = self.vectors.lock().expect("semantic vectors");
        let conn = self.conn.lock().expect("semantic index");
        let version: i64 = conn
            .query_row("PRAGMA data_version", [], |row| row.get(0))
            .map_err(sql)?;
        if let Some((read_at, vectors)) = cached.as_ref()
            && *read_at == version
        {
            return Ok(vectors.clone());
        }
        let mut stmt = conn
            .prepare("SELECT doc, ord, scale, vector FROM passages")
            .map_err(sql)?;
        let mut vectors = Vectors {
            dimensions: 0,
            rows: Vec::new(),
            values: Vec::new(),
        };
        let mut rows = stmt.query([]).map_err(sql)?;
        while let Some(row) = rows.next().map_err(sql)? {
            let bytes: Vec<u8> = row.get(3).map_err(sql)?;
            if vectors.dimensions == 0 {
                vectors.dimensions = bytes.len();
            }
            if bytes.len() != vectors.dimensions {
                continue;
            }
            vectors.rows.push(VectorRow {
                doc: row.get(0).map_err(sql)?,
                ord: row.get(1).map_err(sql)?,
                scale: row.get::<_, f64>(2).map_err(sql)? as f32,
            });
            vectors
                .values
                .extend(bytes.into_iter().map(|byte| byte as i8));
        }
        let vectors = Arc::new(vectors);
        *cached = Some((version, vectors.clone()));
        Ok(vectors)
    }
}

impl Vectors {
    fn row(&self, at: usize) -> &[i8] {
        &self.values[at * self.dimensions..(at + 1) * self.dimensions]
    }
}

fn delete(conn: &Connection, key: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM passages WHERE doc = (SELECT doc FROM conversations WHERE key = ?1)",
        [key],
    )
    .map_err(sql)?;
    conn.execute("DELETE FROM conversations WHERE key = ?1", [key])
        .map_err(sql)?;
    Ok(())
}

/// int8 values and the scale that turns them back into the vector:
/// `vector[i] ≈ values[i] * scale`.
fn quantize(vector: &[f32]) -> (f32, Vec<u8>) {
    let largest = vector
        .iter()
        .fold(0.0_f32, |max, value| max.max(value.abs()));
    if largest == 0.0 {
        return (0.0, vec![0; vector.len()]);
    }
    let scale = largest / 127.0;
    let values = vector
        .iter()
        .map(|value| (value / scale).round().clamp(-127.0, 127.0) as i8 as u8)
        .collect();
    (scale, values)
}

fn excerpt(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= SNIPPET_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(SNIPPET_CHARS).collect();
    if let Some(space) = cut.rfind(' ') {
        cut.truncate(space);
    }
    cut.push('…');
    cut
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Archive;
    use crate::semantic::WordHashEmbedder;
    use crate::semantic::test_archive::{self, FERRY_ID};

    fn fixture() -> (tempfile::TempDir, Archive, SemanticIndex) {
        let (temp, archive) = test_archive::archive();
        let index = SemanticIndex::open(&temp.path().join("semantic.sqlite")).unwrap();
        (temp, archive, index)
    }

    fn sync(archive: &Archive, index: &SemanticIndex) -> SyncStats {
        index
            .sync(
                &archive.conversations().unwrap(),
                &mut WordHashEmbedder,
                |_| {},
                &AtomicBool::new(false),
            )
            .unwrap()
            .expect("no other sync running")
    }

    #[test]
    fn quantized_vectors_keep_their_direction() {
        let vector = super::super::embedder::normalize(vec![0.3, -0.7, 0.05, 0.6]);
        let (scale, values) = quantize(&vector);
        let restored: Vec<f32> = values.iter().map(|v| *v as i8 as f32 * scale).collect();
        let cosine: f32 = vector.iter().zip(&restored).map(|(a, b)| a * b).sum();
        assert!(cosine > 0.999, "cosine {cosine}");
    }

    #[test]
    fn finds_the_conversation_whose_passages_share_the_query_words() {
        let (_temp, archive, index) = fixture();
        let stats = sync(&archive, &index);
        assert_eq!(stats.indexed, archive.conversations().unwrap().len());

        let hits = index
            .search(
                &mut WordHashEmbedder,
                "Which ferry goes from Nynäshamn to Visby?",
                3,
            )
            .unwrap();

        assert_eq!(hits[0].id, FERRY_ID, "{hits:?}");
        assert_eq!(hits[0].source, Source::Claude);
        assert!(hits[0].score > 0.5, "score {}", hits[0].score);
        assert!(hits[0].passage.contains("Nynäshamn"));
    }

    #[test]
    fn tool_output_and_thinking_are_not_embedded() {
        let (_temp, archive, index) = fixture();
        sync(&archive, &index);

        let hits = index
            .search(&mut WordHashEmbedder, "Tidtabell Destination Gotland", 3)
            .unwrap();

        assert!(hits.iter().all(|hit| !hit.passage.contains("Tidtabell")));
    }

    #[test]
    fn second_sync_embeds_nothing_and_a_new_model_starts_over() {
        let (_temp, archive, index) = fixture();
        let first = sync(&archive, &index);
        let second = sync(&archive, &index);
        assert_eq!(second.indexed, 0);
        assert_eq!(second.unchanged, first.indexed + first.unchanged);

        index.use_model("another-model").unwrap();
        assert_eq!(index.stats().unwrap().conversations, 0);
        assert!(
            index
                .search(&mut WordHashEmbedder, "anything", 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn conversations_no_longer_in_the_archive_are_dropped() {
        let (_temp, archive, index) = fixture();
        sync(&archive, &index);

        let stats = index
            .sync(&[], &mut WordHashEmbedder, |_| {}, &AtomicBool::new(false))
            .unwrap()
            .unwrap();

        assert_eq!(stats.removed, archive.conversations().unwrap().len());
        assert_eq!(index.stats().unwrap(), SemanticStats::default());
    }

    #[test]
    fn similar_conversations_exclude_the_conversation_itself() {
        let (_temp, archive, index) = fixture();
        sync(&archive, &index);

        let similar = index.similar(Source::Claude, FERRY_ID, 50).unwrap();

        assert!(!similar.is_empty());
        assert!(similar.iter().all(|hit| hit.id != FERRY_ID));
        assert!(index.contains(Source::Claude, FERRY_ID).unwrap());
    }

    #[test]
    fn a_cancelled_sync_keeps_what_it_finished_and_stops() {
        let (_temp, archive, index) = fixture();
        let conversations = archive.conversations().unwrap();
        let cancel = AtomicBool::new(false);
        let result = index.sync(
            &conversations,
            &mut WordHashEmbedder,
            |progress| {
                if progress.done == 1 {
                    cancel.store(true, Ordering::Relaxed);
                }
            },
            &cancel,
        );

        assert!(matches!(result, Err(Error::Cancelled)));
        let kept = index.stats().unwrap().conversations;
        assert!(kept >= 1 && kept < conversations.len(), "kept {kept}");
    }

    #[test]
    fn a_search_sees_vectors_another_connection_wrote() {
        let (temp, archive, reader) = fixture();
        assert!(
            reader
                .similar(Source::Claude, FERRY_ID, 5)
                .unwrap()
                .is_empty()
        );

        let writer = SemanticIndex::open(&temp.path().join("semantic.sqlite")).unwrap();
        sync(&archive, &writer);

        assert!(
            !reader
                .similar(Source::Claude, FERRY_ID, 5)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn a_second_frontend_skips_syncing_while_one_is_running() {
        let (temp, archive, index) = fixture();
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(temp.path().join("semantic.sqlite.sync-lock"))
            .unwrap();
        lock.lock_exclusive().unwrap();

        let result = index
            .sync(
                &archive.conversations().unwrap(),
                &mut WordHashEmbedder,
                |_| {},
                &AtomicBool::new(false),
            )
            .unwrap();

        assert!(result.is_none());
    }
}
