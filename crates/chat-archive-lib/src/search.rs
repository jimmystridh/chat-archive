//! Word search over every Conversation, backed by a SQLite FTS5 index with
//! the trigram tokenizer, so any substring of three or more characters
//! matches. The index lives outside the Archive (a synced SQLite file gets
//! corrupted) and is rebuilt from it; a Conversation is re-indexed only when
//! its raw data changes.
//!
//! It holds prose, thinking, image captions, attachment names and tool inputs,
//! but not tool output, which would drown the matches people look for.

use rusqlite::{Connection, TransactionBehavior, params};
use std::collections::HashMap;
use std::fs;
use std::ops::Range;
use std::path::Path;
use std::sync::Mutex;
use std::sync::mpsc;

use crate::archive::{Archive, Stored};
use crate::error::{Error, IoContext, Result};
use crate::meta::Source;
use crate::thread::{Part, Thread};

const SCHEMA_VERSION: i64 = 1;
const MAX_PIECE_BYTES: usize = 8 * 1024;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MATCH_START: char = '\u{E000}';
const MATCH_END: char = '\u{E001}';

pub struct SearchIndex {
    conn: Mutex<Connection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub source: Source,
    pub id: String,
    /// A short excerpt around the first match.
    pub snippet: String,
    /// Byte ranges of the matched text within `snippet`.
    pub matches: Vec<Range<usize>>,
    pub found_by: FoundBy,
}

/// Which search found a hit: its words, its meaning, or both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FoundBy {
    #[default]
    Words,
    Meaning,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IndexProgress {
    pub done: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncStats {
    pub indexed: usize,
    pub unchanged: usize,
    pub removed: usize,
}

fn sql(error: rusqlite::Error) -> Error {
    Error::Invalid(format!("search index: {error}"))
}

impl SearchIndex {
    /// Shortest search term the trigram index can answer.
    pub const MIN_TERM_CHARS: usize = 3;

    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).at(parent)?;
        }
        let conn = Connection::open(path).map_err(sql)?;
        conn.busy_timeout(std::time::Duration::from_secs(30))
            .map_err(sql)?;
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(sql)?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(sql)?;
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(sql)?;
        if version != SCHEMA_VERSION {
            conn.execute_batch(
                "DROP TABLE IF EXISTS conversations;
                 DROP TABLE IF EXISTS conversation_text;",
            )
            .map_err(sql)?;
        }
        conn.execute_batch(&format!(
            "CREATE TABLE IF NOT EXISTS conversations (
                 doc INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE,
                 source TEXT NOT NULL, id TEXT NOT NULL, stamp TEXT NOT NULL);
             CREATE VIRTUAL TABLE IF NOT EXISTS conversation_text
                 USING fts5(body, tokenize = 'trigram');
             PRAGMA user_version = {SCHEMA_VERSION};"
        ))
        .map_err(sql)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The index for `archive`, in this computer's data folder.
    pub fn open_for(archive: &Archive) -> Result<Self> {
        Self::open(&archive.local_data_dir().join("search.sqlite"))
    }

    /// Brings the index in line with `conversations`: indexes new and changed
    /// ones, drops ones no longer there. Reading runs on every core.
    pub fn sync(
        &self,
        conversations: &[Stored],
        mut progress: impl FnMut(IndexProgress),
    ) -> Result<SyncStats> {
        let known = self.stamps()?;
        let current: HashMap<String, &Stored> = conversations
            .iter()
            .map(|stored| (key(stored.meta.source, &stored.meta.id), stored))
            .collect();
        let stale: Vec<(&String, &Stored)> = current
            .iter()
            .filter(|(key, stored)| known.get(*key) != Some(&stored.meta.content_hash))
            .map(|(key, stored)| (key, *stored))
            .collect();
        let removed: Vec<&String> = known
            .keys()
            .filter(|key| !current.contains_key(*key))
            .collect();

        let total = stale.len();
        progress(IndexProgress { done: 0, total });
        let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
        let (sender, receiver) = mpsc::sync_channel::<(&String, &Stored, String)>(64);
        let next = std::sync::atomic::AtomicUsize::new(0);

        std::thread::scope(|scope| -> Result<()> {
            for _ in 0..workers {
                let sender = sender.clone();
                let (stale, next) = (&stale, &next);
                scope.spawn(move || {
                    loop {
                        let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some((key, stored)) = stale.get(index) else {
                            break;
                        };
                        let body = conversation_body(stored);
                        if sender.send((key, stored, body)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(sender);

            let mut conn = self.conn.lock().expect("search index");
            let mut tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(sql)?;
            for key in &removed {
                delete(&tx, key)?;
            }
            for (done, (key, stored, body)) in receiver.into_iter().enumerate() {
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
                tx.execute(
                    "INSERT INTO conversation_text (rowid, body) VALUES (?1, ?2)",
                    params![tx.last_insert_rowid(), body],
                )
                .map_err(sql)?;
                if (done + 1) % 200 == 0 {
                    tx.commit().map_err(sql)?;
                    tx = conn
                        .transaction_with_behavior(TransactionBehavior::Immediate)
                        .map_err(sql)?;
                }
                progress(IndexProgress {
                    done: done + 1,
                    total,
                });
            }
            tx.commit().map_err(sql)?;
            Ok(())
        })?;

        Ok(SyncStats {
            indexed: total,
            unchanged: current.len() - total,
            removed: removed.len(),
        })
    }

    /// Conversations containing every term of `query` (terms shorter than
    /// [`Self::MIN_TERM_CHARS`] are ignored), best matches first.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<SearchHit>> {
        let words: Vec<&str> = query
            .split_whitespace()
            .map(|term| term.trim_matches('"'))
            .filter(|term| term.chars().count() >= Self::MIN_TERM_CHARS)
            .collect();
        let terms: Vec<String> = words
            .iter()
            .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
            .collect();
        if terms.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn.lock().expect("search index");
        let mut stmt = conn
            .prepare(
                "SELECT c.source, c.id, snippet(conversation_text, 0, ?2, ?3, '…', 64)
                 FROM conversation_text JOIN conversations c ON c.doc = conversation_text.rowid
                 WHERE conversation_text MATCH ?1
                 ORDER BY rank
                 LIMIT ?4",
            )
            .map_err(sql)?;
        let rows = stmt
            .query_map(
                params![
                    terms.join(" "),
                    MATCH_START.to_string(),
                    MATCH_END.to_string(),
                    limit as i64
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )
            .map_err(sql)?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(sql)?;
        Ok(rows
            .into_iter()
            .filter_map(|(source, id, snippet)| {
                let (snippet, matches) = highlight(&snippet, &words);
                Some(SearchHit {
                    source: Source::ALL.into_iter().find(|s| s.dir_name() == source)?,
                    id,
                    snippet,
                    matches,
                    found_by: FoundBy::Words,
                })
            })
            .collect())
    }

    /// Forgets every indexed Conversation; the next `sync` indexes all of them again.
    pub fn clear(&self) -> Result<()> {
        let conn = self.conn.lock().expect("search index");
        conn.execute_batch("DELETE FROM conversation_text; DELETE FROM conversations;")
            .map_err(sql)
    }

    pub fn len(&self) -> Result<usize> {
        let conn = self.conn.lock().expect("search index");
        let count: i64 = conn
            .query_row("SELECT count(*) FROM conversations", [], |row| row.get(0))
            .map_err(sql)?;
        Ok(count as usize)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    fn stamps(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().expect("search index");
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
}

fn delete(conn: &Connection, key: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM conversation_text WHERE rowid = (SELECT doc FROM conversations WHERE key = ?1)",
        [key],
    )
    .map_err(sql)?;
    conn.execute("DELETE FROM conversations WHERE key = ?1", [key])
        .map_err(sql)?;
    Ok(())
}

pub fn key(source: Source, id: &str) -> String {
    format!("{}:{id}", source.dir_name())
}

fn conversation_body(stored: &Stored) -> String {
    let mut body = format!("{}\n", stored.meta.title);
    if let Ok((_, thread)) = crate::import::load_thread(stored) {
        for text in searchable_text(&thread) {
            if body.len() >= MAX_BODY_BYTES {
                break;
            }
            if !text.trim().is_empty() {
                body.push_str(prefix(text, MAX_PIECE_BYTES));
                body.push('\n');
            }
        }
    }
    body
}

/// What people search for in a Thread: everything but tool output.
pub fn searchable_text(thread: &Thread) -> impl Iterator<Item = &str> {
    thread
        .messages
        .iter()
        .flat_map(|m| m.parts.iter())
        .filter_map(|part| match part {
            Part::Text(text) | Part::Thinking(text) | Part::Notice(text) => Some(text.as_str()),
            Part::Tool(call) => Some(call.input.as_str()),
            Part::Image { caption, .. } => caption.as_deref(),
            Part::Attachment { name, .. } => Some(name.as_str()),
        })
}

fn prefix(text: &str, max_bytes: usize) -> &str {
    if text.len() <= max_bytes {
        return text;
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// Strips the index's match markers and highlights every case-insensitive
/// occurrence of the terms instead: trigram markers can stop a character
/// short of the matched text.
fn highlight(marked: &str, terms: &[&str]) -> (String, Vec<Range<usize>>) {
    let snippet: String = marked
        .chars()
        .filter(|ch| *ch != MATCH_START && *ch != MATCH_END)
        .collect();
    let mut matches: Vec<Range<usize>> = terms
        .iter()
        .flat_map(|term| find_case_insensitive(&snippet, term))
        .collect();
    matches.sort_by_key(|range| range.start);
    matches.dedup_by(|later, earlier| later.start < earlier.end);
    (snippet, matches)
}

fn find_case_insensitive(haystack: &str, needle: &str) -> Vec<Range<usize>> {
    let needle: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    let chars: Vec<(usize, char)> = haystack
        .char_indices()
        .flat_map(|(at, ch)| ch.to_lowercase().map(move |lower| (at, lower)))
        .collect();
    if needle.is_empty() || chars.len() < needle.len() {
        return Vec::new();
    }
    let mut found = Vec::new();
    let mut start = 0;
    while start + needle.len() <= chars.len() {
        let window = &chars[start..start + needle.len()];
        if window.iter().map(|(_, ch)| *ch).eq(needle.iter().copied()) {
            let (first, _) = window[0];
            let (last, last_char) = window[needle.len() - 1];
            let end = last
                + haystack[last..]
                    .chars()
                    .next()
                    .map_or(last_char.len_utf8(), char::len_utf8);
            found.push(first..end);
            start += needle.len();
        } else {
            start += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import;
    use chrono::{TimeZone, Utc};
    use serde_json::json;

    fn archive_with(
        conversations: Vec<serde_json::Value>,
    ) -> (tempfile::TempDir, Archive, SearchIndex) {
        let temp = tempfile::tempdir().unwrap();
        let export = temp.path().join("export");
        fs::create_dir_all(&export).unwrap();
        fs::write(
            export.join("conversations.json"),
            serde_json::Value::Array(conversations).to_string(),
        )
        .unwrap();
        let mut archive = Archive::create(&temp.path().join("archive")).unwrap();
        import(
            &mut archive,
            &[export],
            Utc.with_ymd_and_hms(2026, 12, 10, 0, 0, 0).unwrap(),
        )
        .unwrap();
        let index = SearchIndex::open(&temp.path().join("search.sqlite")).unwrap();
        (temp, archive, index)
    }

    fn chat(
        id: &str,
        title: &str,
        text: &str,
        query: &str,
        tool_output: &str,
    ) -> serde_json::Value {
        json!({
            "uuid": id, "name": title, "created_at": "2025-03-14T08:12:03Z", "updated_at": "2025-03-14T08:12:03Z",
            "chat_messages": [{
                "uuid": format!("{id}-m"), "parent_message_uuid": "00000000-0000-4000-8000-000000000000",
                "sender": "assistant", "created_at": "2025-03-14T08:12:03Z", "text": "",
                "content": [
                    {"type": "text", "text": text},
                    {"type": "tool_use", "name": "web_search", "input": {"query": query}},
                    {"type": "tool_result", "name": "web_search", "content": [{"type": "text", "text": tool_output}]}
                ],
                "attachments": [], "files": []
            }]
        })
    }

    #[test]
    fn finds_words_in_any_case_but_not_in_tool_output() {
        let (_temp, archive, index) = archive_with(vec![
            chat(
                "0198dba5-2091-733d-ae05-33a6f4c72adf",
                "Gotland",
                "Färjan går från NYNÄSHAMN.",
                "färjor",
                "Tidtabell Destination Gotland",
            ),
            chat(
                "0198dba5-2091-733d-ae05-33a6f4c7aaaa",
                "Recept",
                "Kanelbullar",
                "kardemumma",
                "nothing",
            ),
        ]);
        let stats = index
            .sync(&archive.conversations().unwrap(), |_| {})
            .unwrap();
        assert_eq!(stats.indexed, 2);

        let hits = index.search("nynäshamn", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(&hits[0].snippet[hits[0].matches[0].clone()], "NYNÄSHAMN");
        assert!(
            index.search("Tidtabell", 10).unwrap().is_empty(),
            "tool output is not indexed"
        );
        assert_eq!(
            index.search("färjor", 10).unwrap().len(),
            1,
            "tool input is"
        );
    }

    #[test]
    fn second_sync_only_reindexes_changes() {
        let (_temp, archive, index) = archive_with(vec![chat(
            "0198dba5-2091-733d-ae05-33a6f4c72adf",
            "Gotland",
            "Hej",
            "hej",
            "x",
        )]);
        let conversations = archive.conversations().unwrap();
        index.sync(&conversations, |_| {}).unwrap();

        let stats = index.sync(&conversations, |_| {}).unwrap();
        assert_eq!(stats.indexed, 0);
        assert_eq!(index.sync(&[], |_| {}).unwrap().removed, 1);
    }
}
