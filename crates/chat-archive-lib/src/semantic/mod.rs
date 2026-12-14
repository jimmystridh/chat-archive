//! Semantic search: finds Conversations by meaning rather than exact words,
//! with a local embedding model the user opts into (ADR 0003).
//!
//! Nothing leaves the machine: the model is downloaded once (or copied from
//! agent-history, which uses the same one), and every Passage is embedded
//! in-process. Whether semantic search is on is simply whether the model is
//! installed, so every frontend agrees without a setting.

pub mod embedder;
pub mod hybrid;
pub mod index;
pub mod model;
pub mod passages;
pub mod themes;
pub mod worker;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

pub use embedder::{E5Embedder, Embedder, WordHashEmbedder};
pub use hybrid::{Meaning, SearchMode};
pub use index::{SemanticHit, SemanticIndex, SemanticStats};
pub use model::{DownloadProgress, Installed};
pub use themes::{ConversationVector, Member, Theme};
pub use worker::{SemanticEvent, SemanticHandles, SemanticRequest, SemanticWorker, SharedEmbedder};

use crate::archive::Archive;
use crate::error::{Error, IoContext, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SemanticStatus {
    /// The model isn't installed.
    Off,
    On,
}

/// Where semantic search keeps its model and index, and how it is turned on
/// and off.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemanticSearch {
    data_dir: PathBuf,
    model_dir: PathBuf,
    copy_from: Option<PathBuf>,
    stand_in: bool,
}

impl SemanticSearch {
    /// Semantic search for `archive`: its index in the Archive's local data
    /// folder, the model in `~/.local/share/chat-archive/models`, copied from
    /// agent-history's when that is installed.
    pub fn for_archive(archive: &Archive) -> Self {
        Self {
            data_dir: archive.local_data_dir(),
            model_dir: model::default_dir(),
            copy_from: Some(model::agent_history_dir()),
            stand_in: false,
        }
    }

    /// Semantic search with its index in `data_dir` and the model in
    /// `model_dir`, never copying the model from elsewhere.
    pub fn new(data_dir: &Path, model_dir: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            model_dir: model_dir.to_path_buf(),
            copy_from: None,
            stand_in: false,
        }
    }

    /// Semantic search that is always on and uses [`WordHashEmbedder`] for the
    /// model, for tests and demo data. It never downloads anything.
    pub fn with_stand_in_model(data_dir: &Path) -> Self {
        Self {
            model_dir: data_dir.join("models").join("stand-in"),
            stand_in: true,
            ..Self::new(data_dir, data_dir)
        }
    }

    pub fn status(&self) -> SemanticStatus {
        if self.stand_in || model::is_installed(&self.model_dir) {
            SemanticStatus::On
        } else {
            SemanticStatus::Off
        }
    }

    pub fn is_on(&self) -> bool {
        self.status() == SemanticStatus::On
    }

    /// Bytes the model download takes.
    pub fn download_bytes() -> u64 {
        model::download_bytes()
    }

    /// Whether turning on can copy agent-history's model instead of
    /// downloading it (each file is still checked when copied).
    pub fn model_copy_available(&self) -> bool {
        self.copy_from
            .as_deref()
            .is_some_and(|dir| dir != self.model_dir && model::is_installed(dir))
    }

    pub fn model_dir(&self) -> &Path {
        &self.model_dir
    }

    pub fn index_path(&self) -> PathBuf {
        SemanticIndex::path_for(&self.data_dir)
    }

    /// Turns semantic search on by installing the model. Conversations are
    /// embedded afterwards, by whichever frontend syncs next.
    pub fn install(
        &self,
        progress: impl FnMut(DownloadProgress),
        cancel: &AtomicBool,
    ) -> Result<Installed> {
        if self.stand_in {
            return Ok(Installed::default());
        }
        model::install(&self.model_dir, self.copy_from.as_deref(), progress, cancel)
    }

    /// Turns semantic search off and frees its disk space: deletes the model
    /// and this Archive's semantic index. Close any open [`SemanticIndex`]
    /// first.
    pub fn remove(&self) -> Result<()> {
        model::remove(&self.model_dir)?;
        for path in self.index_files() {
            match fs::remove_file(&path) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    return Err(error).at(&path);
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Disk space the model and index take.
    pub fn disk_bytes(&self) -> u64 {
        let model: u64 = fs::read_dir(&self.model_dir)
            .map(|entries| {
                entries
                    .flatten()
                    .filter_map(|entry| entry.metadata().ok())
                    .map(|metadata| metadata.len())
                    .sum()
            })
            .unwrap_or(0);
        let index: u64 = self
            .index_files()
            .iter()
            .filter_map(|path| fs::metadata(path).ok())
            .map(|metadata| metadata.len())
            .sum();
        model + index
    }

    pub fn open_index(&self) -> Result<SemanticIndex> {
        SemanticIndex::open(&self.index_path())
    }

    /// Loads the model, which takes a second or two.
    pub fn load_embedder(&self) -> Result<Box<dyn Embedder>> {
        if self.stand_in {
            return Ok(Box::new(WordHashEmbedder));
        }
        if !self.is_on() {
            return Err(Error::Semantic("semantic search is off".into()));
        }
        Ok(Box::new(E5Embedder::load(
            &self.model_dir,
            embedding_threads(),
        )?))
    }

    fn index_files(&self) -> Vec<PathBuf> {
        let index = self.index_path();
        ["", "-wal", "-shm", ".sync-lock"]
            .iter()
            .map(|suffix| PathBuf::from(format!("{}{suffix}", index.display())))
            .collect()
    }
}

/// Cores the model may use: half of them, which is nearly as fast as all
/// and leaves the machine responsive during a first build.
fn embedding_threads() -> usize {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1))
}

/// A small Archive of Claude.ai Conversations on distinct topics.
#[cfg(test)]
pub(crate) mod test_archive {
    use chrono::{TimeZone, Utc};
    use serde_json::{Value, json};
    use std::fs;

    use crate::archive::Archive;
    use crate::import::import;

    pub const FERRY_ID: &str = "0198dba5-2091-733d-ae05-33a6f4c70001";

    fn conversation(id: &str, title: &str, day: u32, messages: Vec<Value>) -> Value {
        let at = format!("2025-03-{day:02}T08:12:03Z");
        json!({
            "uuid": id, "name": title, "created_at": at, "updated_at": at,
            "chat_messages": messages
        })
    }

    fn message(sender: &str, content: Vec<Value>) -> Value {
        json!({
            "uuid": format!("{sender}-{}", content.len()), "sender": sender,
            "created_at": "2025-03-01T08:12:03Z", "text": "",
            "content": content, "attachments": [], "files": []
        })
    }

    fn text(text: &str) -> Value {
        json!({"type": "text", "text": text})
    }

    fn exchange(prompt: &str, reply: &str) -> Vec<Value> {
        vec![
            message("human", vec![text(prompt)]),
            message("assistant", vec![text(reply)]),
        ]
    }

    pub fn archive() -> (tempfile::TempDir, Archive) {
        let temp = tempfile::tempdir().unwrap();
        let mut ferry = vec![message(
            "human",
            vec![text("Which ferry goes from Nynäshamn to Visby?")],
        )];
        ferry.push(message(
            "assistant",
            vec![
                json!({"type": "thinking", "thinking": "Check the timetable first."}),
                json!({"type": "tool_use", "name": "web_search", "input": {"query": "färjor"}}),
                json!({"type": "tool_result", "name": "web_search",
                       "content": [{"type": "text", "text": "Tidtabell Destination Gotland"}]}),
                text("Destination Gotland runs the ferry from Nynäshamn to Visby; it takes about three hours."),
            ],
        ));
        let conversations = vec![
            conversation(FERRY_ID, "Gotland trip", 14, ferry),
            conversation(
                "0198dba5-2091-733d-ae05-33a6f4c70002",
                "Kanelbullar",
                13,
                exchange(
                    "How do I bake cinnamon buns with cardamom?",
                    "Knead butter, sugar and cardamom into the dough, then bake the bread at 225 degrees.",
                ),
            ),
            conversation(
                "0198dba5-2091-733d-ae05-33a6f4c70003",
                "Borrow checker",
                12,
                exchange(
                    "Why does the borrow checker reject my iterator?",
                    "The iterator borrows the vector while you push to it.",
                ),
            ),
            conversation(
                "0198dba5-2091-733d-ae05-33a6f4c70004",
                "Tomatoes",
                11,
                exchange(
                    "When should I plant tomatoes in Stockholm?",
                    "Plant tomatoes outdoors after the last frost, usually early June.",
                ),
            ),
        ];
        let export = temp.path().join("export");
        fs::create_dir_all(&export).unwrap();
        fs::write(
            export.join("conversations.json"),
            Value::Array(conversations).to_string(),
        )
        .unwrap();
        let mut archive = Archive::create(&temp.path().join("archive")).unwrap();
        import(
            &mut archive,
            &[export],
            Utc.with_ymd_and_hms(2026, 12, 10, 0, 0, 0).unwrap(),
        )
        .unwrap();
        (temp, archive)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_deletes_the_model_and_the_index_files() {
        let data = tempfile::tempdir().unwrap();
        let semantic = SemanticSearch::new(data.path(), &data.path().join("model"));
        fs::create_dir_all(semantic.model_dir()).unwrap();
        fs::write(semantic.model_dir().join("config.json"), "{}").unwrap();
        drop(semantic.open_index().unwrap());
        assert!(semantic.disk_bytes() > 0);

        semantic.remove().unwrap();

        assert!(!semantic.model_dir().exists());
        assert!(!semantic.index_path().exists());
        assert_eq!(semantic.disk_bytes(), 0);
        assert_eq!(semantic.status(), SemanticStatus::Off);
    }

    #[test]
    fn the_stand_in_is_always_on_and_never_downloads() {
        let data = tempfile::tempdir().unwrap();
        let semantic = SemanticSearch::with_stand_in_model(data.path());

        assert_eq!(semantic.status(), SemanticStatus::On);
        semantic.install(|_| {}, &AtomicBool::new(false)).unwrap();
        assert!(!semantic.model_dir().exists());
        assert_eq!(
            semantic.load_embedder().unwrap().model_id(),
            WordHashEmbedder::MODEL_ID
        );
    }

    #[test]
    fn off_refuses_to_load_the_model() {
        let data = tempfile::tempdir().unwrap();
        let semantic = SemanticSearch::new(data.path(), &data.path().join("model"));

        assert!(!semantic.model_copy_available());
        assert!(matches!(semantic.load_embedder(), Err(Error::Semantic(_))));
    }

    #[test]
    fn an_archive_keeps_its_index_in_its_local_data_folder() {
        let (_temp, archive) = test_archive::archive();

        let semantic = SemanticSearch::for_archive(&archive);

        assert_eq!(
            semantic.index_path(),
            archive.local_data_dir().join("semantic.sqlite")
        );
        assert_eq!(semantic.model_dir(), model::default_dir());
    }
}
