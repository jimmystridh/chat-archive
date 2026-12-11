//! The Archive's own small JSON files (Stars, Labels). Each change re-reads
//! the file under a lock and replaces it atomically, so what another process
//! wrote meanwhile is kept. The lock lives in the temp folder, not next to the
//! file, so it never shows up in a synced Archive.

use fs2::FileExt;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use crate::error::{IoContext, Result};
use crate::fsutil::{sha256_hex, write_atomic};

/// The file's contents; a missing or unreadable file reads as the default.
pub(crate) fn read<T: DeserializeOwned + Default>(file: &Path) -> T {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Applies `change` to the current contents and writes them back when it
/// returns `true`.
pub(crate) fn update<T, R>(
    file: &Path,
    change: impl FnOnce(&mut T) -> Result<(bool, R)>,
) -> Result<R>
where
    T: DeserializeOwned + Serialize + Default,
{
    let lock_path = lock_file(file);
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .at(&lock_path)?;
    lock.lock_exclusive().at(&lock_path)?;
    let mut contents: T = read(file);
    let (changed, result) = change(&mut contents)?;
    if changed {
        let mut bytes = serde_json::to_vec_pretty(&contents).expect("store serialises");
        bytes.push(b'\n');
        write_atomic(file, &bytes)?;
    }
    Ok(result)
}

fn lock_file(file: &Path) -> PathBuf {
    let absolute = fs::canonicalize(file.parent().unwrap_or(Path::new(".")))
        .unwrap_or_else(|_| file.to_path_buf())
        .join(file.file_name().unwrap_or_default());
    let key = sha256_hex(absolute.to_string_lossy().as_bytes());
    std::env::temp_dir().join(format!("chat-archive-{}.lock", &key[..16]))
}
