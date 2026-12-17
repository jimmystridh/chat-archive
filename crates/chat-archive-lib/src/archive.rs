use serde_json::json;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{Error, IoContext, Result};
use crate::fsutil::{child_dirs, pretty_json, read_json, sha256_hex, write_atomic};
use crate::labels::{LABELS_FILE, Labels};
use crate::meta::{FORMAT_VERSION, Incoming, Kind, Meta, Provenance, Source, is_newer};
use crate::naming;
use crate::stars::{STARS_FILE, Stars};

pub const MARKER_FILE: &str = "archive.json";
pub const RAW_FILE: &str = "conversation.json";
pub const META_FILE: &str = "meta.json";
pub const READABLE_FILE: &str = "conversation.md";
pub const EXPORTS_DIR: &str = "_exports";

/// A Conversation as stored in the Archive.
#[derive(Debug, Clone)]
pub struct Stored {
    pub dir: PathBuf,
    pub meta: Meta,
}

impl Stored {
    pub fn raw_path(&self) -> PathBuf {
        self.dir.join(RAW_FILE)
    }

    pub fn readable_path(&self) -> PathBuf {
        self.dir.join(READABLE_FILE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Added,
    Updated {
        renamed: bool,
    },
    Unchanged,
    /// The Archive already holds a newer version than the one offered.
    KeptNewer,
}

type Key = (Source, Kind, String);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replace {
    WhenNewer,
    WhenChanged,
}

pub struct Archive {
    root: PathBuf,
    index: HashMap<Key, PathBuf>,
}

impl Archive {
    /// Opens the Archive at `root`, creating an empty one if the folder has none.
    pub fn create(root: &Path) -> Result<Archive> {
        let marker = root.join(MARKER_FILE);
        if !marker.exists() {
            fs::create_dir_all(root).at(root)?;
            write_atomic(&marker, &pretty_json(&json!({ "format": FORMAT_VERSION }))?)?;
        }
        Archive::open(root)
    }

    pub fn open(root: &Path) -> Result<Archive> {
        let marker = root.join(MARKER_FILE);
        if !marker.exists() {
            return Err(Error::Invalid(format!(
                "{} is not an archive (it has no {MARKER_FILE})",
                root.display()
            )));
        }
        let header: serde_json::Value = read_json(&marker)?;
        let format = header.get("format").and_then(serde_json::Value::as_u64);
        if format != Some(u64::from(FORMAT_VERSION)) {
            return Err(Error::Invalid(format!(
                "{} uses archive format {format:?}; this version reads format {FORMAT_VERSION}",
                root.display()
            )));
        }
        let mut archive = Archive {
            root: root.to_path_buf(),
            index: HashMap::new(),
        };
        for stored in archive.conversations()? {
            let key = (stored.meta.source, stored.meta.kind, stored.meta.id.clone());
            archive.index.insert(key, stored.dir);
        }
        Ok(archive)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// This computer's folder for things rebuilt from the Archive (the
    /// search indexes), kept out of the Archive so it never syncs.
    pub fn local_data_dir(&self) -> PathBuf {
        let canonical = fs::canonicalize(&self.root).unwrap_or_else(|_| self.root.clone());
        let key = crate::fsutil::sha256_hex(canonical.to_string_lossy().as_bytes());
        dirs::home_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(".local/share/chat-archive")
            .join(&key[..16])
    }

    pub fn labels(&self) -> Labels {
        Labels::at(self.root.join(LABELS_FILE))
    }

    pub fn stars(&self) -> Stars {
        Stars::at(self.root.join(STARS_FILE))
    }

    pub fn source_dir(&self, source: Source) -> PathBuf {
        self.root.join(source.dir_name())
    }

    pub fn kind_dir(&self, source: Source, kind: Kind) -> PathBuf {
        self.source_dir(source).join(kind.dir_name())
    }

    pub fn exports_dir(&self, source: Source, label: &str) -> PathBuf {
        self.root
            .join(EXPORTS_DIR)
            .join(source.dir_name())
            .join(label)
    }

    /// The folder of a stored Conversation.
    pub fn dir_of(&self, source: Source, kind: Kind, id: &str) -> Option<PathBuf> {
        self.index.get(&(source, kind, id.to_string())).cloned()
    }

    /// Every Conversation in the Archive, found through its `meta.json`.
    pub fn conversations(&self) -> Result<Vec<Stored>> {
        let mut found = Vec::new();
        for source in Source::ALL {
            for kind in Kind::ALL {
                for year in child_dirs(&self.kind_dir(source, kind))? {
                    for month in child_dirs(&year)? {
                        for dir in child_dirs(&month)? {
                            let meta_path = dir.join(META_FILE);
                            if meta_path.is_file() {
                                found.push(Stored {
                                    meta: read_json(&meta_path)?,
                                    dir,
                                });
                            }
                        }
                    }
                }
            }
        }
        Ok(found)
    }

    /// Adds or updates one Conversation, following docs/FORMAT.md.
    pub fn store(
        &mut self,
        incoming: &Incoming,
        readable: &str,
        provenance: &Provenance,
    ) -> Result<Outcome> {
        self.write(incoming, readable, provenance, Replace::WhenNewer)
    }

    /// Adds or updates a Conversation that was joined with its stored copy,
    /// so holds everything that copy did.
    pub(crate) fn store_joined(
        &mut self,
        incoming: &Incoming,
        readable: &str,
        provenance: &Provenance,
    ) -> Result<Outcome> {
        self.write(incoming, readable, provenance, Replace::WhenChanged)
    }

    fn write(
        &mut self,
        incoming: &Incoming,
        readable: &str,
        provenance: &Provenance,
        replace: Replace,
    ) -> Result<Outcome> {
        let raw = pretty_json(&incoming.raw)?;
        let content_hash = sha256_hex(&raw);
        let key = (incoming.source, incoming.kind, incoming.id.clone());
        let wanted_dir = self
            .kind_dir(incoming.source, incoming.kind)
            .join(naming::dated_dir(
                incoming.created_at,
                &incoming.title,
                &incoming.id,
            ));
        let existing = self.index.get(&key).cloned();
        let outcome = match &existing {
            None => Outcome::Added,
            Some(dir) => {
                let meta: Meta = read_json(&dir.join(META_FILE))?;
                if meta.content_hash == content_hash {
                    return Ok(Outcome::Unchanged);
                }
                if replace == Replace::WhenNewer
                    && !is_newer(
                        (Some(incoming.updated_at), provenance.exported_at),
                        (Some(meta.updated_at), meta.exported_at),
                    )
                {
                    return Ok(Outcome::KeptNewer);
                }
                Outcome::Updated {
                    renamed: *dir != wanted_dir,
                }
            }
        };
        let dir = match existing {
            Some(dir) if dir != wanted_dir => {
                move_dir(&dir, &wanted_dir)?;
                wanted_dir
            }
            Some(dir) => dir,
            None => {
                if wanted_dir.join(META_FILE).exists() {
                    return Err(Error::Invalid(format!(
                        "{} already holds another conversation",
                        wanted_dir.display()
                    )));
                }
                wanted_dir
            }
        };
        let meta = Meta {
            format: FORMAT_VERSION,
            source: incoming.source,
            kind: incoming.kind,
            id: incoming.id.clone(),
            title: incoming.title.clone(),
            created_at: incoming.created_at,
            updated_at: incoming.updated_at,
            message_count: incoming.message_count,
            account: incoming.account.clone(),
            content_hash,
            exported_at: provenance.exported_at,
            imported_at: provenance.imported_at,
            imported_from: provenance.imported_from.clone(),
        };
        write_atomic(&dir.join(RAW_FILE), &raw)?;
        write_atomic(&dir.join(READABLE_FILE), readable.as_bytes())?;
        let meta_json = serde_json::to_value(&meta).expect("meta serialises");
        write_atomic(&dir.join(META_FILE), &pretty_json(&meta_json)?)?;
        self.index.insert(key, dir);
        Ok(outcome)
    }
}

/// Renames a directory, creating its new parent and removing emptied year/month folders.
pub(crate) fn move_dir(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(Error::Invalid(format!(
            "cannot rename {} because {} already exists",
            from.display(),
            to.display()
        )));
    }
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).at(parent)?;
    }
    fs::rename(from, to).at(from)?;
    let mut emptied = from.parent();
    for _ in 0..2 {
        match emptied {
            Some(dir) if fs::remove_dir(dir).is_ok() => emptied = dir.parent(),
            _ => break,
        }
    }
    Ok(())
}
