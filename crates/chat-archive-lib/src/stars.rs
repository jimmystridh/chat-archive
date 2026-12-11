//! Stars: the user's own marks on Conversations, kept by the Archive for every
//! Source in `<Archive>/stars.json` and never written into a Source's
//! storage. A Star belongs to a Conversation's Source and id, so it outlives
//! renames, moves and archiving; entries for Conversations that are gone stay and
//! simply match nothing, so a Conversation that comes back keeps its Star.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::error::Result;
use crate::json_store;
use crate::meta::Source;

pub const STARS_FILE: &str = "stars.json";

pub struct Stars {
    file: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StarsFile {
    #[serde(default)]
    stars: Vec<Starred>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Starred {
    source: Source,
    id: String,
    starred_at_ms: i64,
}

impl Stars {
    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// The starred Conversations; an unreadable file reads as none.
    pub fn read(&self) -> HashSet<(Source, String)> {
        self.load()
            .stars
            .into_iter()
            .map(|star| (star.source, star.id))
            .collect()
    }

    pub fn is_starred(&self, source: Source, id: &str) -> bool {
        self.load()
            .stars
            .iter()
            .any(|star| star.source == source && star.id == id)
    }

    /// Stars or unstars a Conversation. Re-reads the file under a lock first, so
    /// Stars set meanwhile by another frontend are kept.
    pub fn set(&self, source: Source, id: &str, starred: bool) -> Result<()> {
        json_store::update(&self.file, |file: &mut StarsFile| {
            let present = file
                .stars
                .iter()
                .any(|star| star.source == source && star.id == id);
            match (starred, present) {
                (true, false) => file.stars.push(Starred {
                    source,
                    id: id.to_string(),
                    starred_at_ms: Utc::now().timestamp_millis(),
                }),
                (false, true) => file
                    .stars
                    .retain(|star| !(star.source == source && star.id == id)),
                _ => return Ok((false, ())),
            }
            Ok((true, ()))
        })
    }

    fn load(&self) -> StarsFile {
        json_store::read(&self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn stars(dir: &TempDir) -> Stars {
        Stars::at(dir.path().join("data").join(STARS_FILE))
    }

    #[test]
    fn starring_and_unstarring_round_trips() {
        let dir = TempDir::new().unwrap();
        let stars = stars(&dir);
        assert!(stars.read().is_empty(), "no file reads as no Stars");

        stars.set(Source::ChatGpt, "a", true).unwrap();
        stars.set(Source::Claude, "a", true).unwrap();
        stars.set(Source::ChatGpt, "a", true).unwrap();
        assert_eq!(stars.read().len(), 2, "Source and id together name a Star");
        assert!(stars.is_starred(Source::ChatGpt, "a"));

        stars.set(Source::ChatGpt, "a", false).unwrap();
        assert!(!stars.is_starred(Source::ChatGpt, "a"));
        assert!(stars.is_starred(Source::Claude, "a"), "others untouched");
    }

    #[test]
    fn keeps_stars_another_frontend_wrote_meanwhile() {
        let dir = TempDir::new().unwrap();
        let desktop = stars(&dir);
        let tui = stars(&dir);
        desktop.set(Source::ChatGpt, "from-desktop", true).unwrap();
        tui.set(Source::ChatGpt, "from-tui", true).unwrap();
        assert_eq!(
            desktop.read(),
            HashSet::from([
                (Source::ChatGpt, "from-desktop".to_string()),
                (Source::ChatGpt, "from-tui".to_string()),
            ])
        );
    }

    #[test]
    fn unreadable_file_reads_as_none_and_is_replaced_on_write() {
        let dir = TempDir::new().unwrap();
        let stars = stars(&dir);
        fs::create_dir_all(stars.file().parent().unwrap()).unwrap();
        fs::write(stars.file(), "not json").unwrap();
        assert!(stars.read().is_empty());
        stars.set(Source::ChatGpt, "x", true).unwrap();
        assert!(stars.is_starred(Source::ChatGpt, "x"));
    }
}
