//! The embedding model's files: where they live, how big they are, and how
//! they are fetched and checked.
//!
//! The model is multilingual-e5-small, int8-quantized ONNX, pinned to one
//! Hugging Face revision. Every file is checked against its SHA-256 before it
//! is used, so a changed upload can't slip in. When agent-history already
//! downloaded the same model, its files are copied (and checked) instead.

use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::{Error, IoContext, Result};

/// Names the model and its revision; stored with every vector so a model
/// change re-embeds everything.
pub const MODEL_ID: &str = "multilingual-e5-small-int8@761b726";
const REPOSITORY: &str = "Xenova/multilingual-e5-small";
const REVISION: &str = "761b726dd34fb83930e26aab4e9ac3899aa1fa78";
const DIRECTORY: &str = "multilingual-e5-small";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    remote_path: &'static str,
    pub bytes: u64,
    sha256: &'static str,
}

pub const FILES: [ModelFile; 5] = [
    ModelFile {
        name: "model_quantized.onnx",
        remote_path: "onnx/model_quantized.onnx",
        bytes: 118_308_185,
        sha256: "f80102d3f2a1229f387d3c81909990d8945513e347b0eab049f7de3c6f98c193",
    },
    ModelFile {
        name: "tokenizer.json",
        remote_path: "tokenizer.json",
        bytes: 17_082_730,
        sha256: "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39",
    },
    ModelFile {
        name: "config.json",
        remote_path: "config.json",
        bytes: 658,
        sha256: "cb99455288675345e1a4f411438d5d0adbba5fbd3a67ea4fb03c015433b996c1",
    },
    ModelFile {
        name: "special_tokens_map.json",
        remote_path: "special_tokens_map.json",
        bytes: 167,
        sha256: "d05497f1da52c5e09554c0cd874037a083e1dc1b9cfd48034d1c717f1afc07a7",
    },
    ModelFile {
        name: "tokenizer_config.json",
        remote_path: "tokenizer_config.json",
        bytes: 443,
        sha256: "a1d6bc8734a6f635dc158508bef000f8e2e5a759c7d92f984b2c86e5ff53425b",
    },
];

/// Bytes fetched by [`install`] when nothing can be copied.
pub fn download_bytes() -> u64 {
    FILES.iter().map(|file| file.bytes).sum()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DownloadProgress {
    pub done: u64,
    pub total: u64,
}

/// How [`install`] got the model's files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Installed {
    /// Files copied from agent-history's verified copy.
    pub copied: usize,
    pub downloaded: usize,
    /// Files that were already in place.
    pub present: usize,
}

/// The model's home on this computer, shared by every Archive:
/// `~/.local/share/chat-archive/models/multilingual-e5-small`.
pub fn default_dir() -> PathBuf {
    local_share().join("chat-archive/models").join(DIRECTORY)
}

/// Where agent-history keeps the same model, if the user has turned its
/// semantic search on.
pub fn agent_history_dir() -> PathBuf {
    local_share().join("agent-history/models").join(DIRECTORY)
}

fn local_share() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".local/share")
}

/// Whether every file is present at its expected size. Hashes are checked
/// when the files are installed, not on every start.
pub fn is_installed(dir: &Path) -> bool {
    FILES.iter().all(|file| has_file(dir, file))
}

fn has_file(dir: &Path, file: &ModelFile) -> bool {
    fs::metadata(dir.join(file.name)).is_ok_and(|metadata| metadata.len() == file.bytes)
}

/// Deletes the model directory, if there is one.
pub fn remove(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error).at(dir),
        _ => Ok(()),
    }
}

/// Puts every missing file into `dir`: copied from `copy_from` when it holds
/// a copy that passes the SHA-256 check, downloaded otherwise. Files land
/// under a temporary name and are renamed only once verified, so an
/// interrupted install never looks installed.
pub fn install(
    dir: &Path,
    copy_from: Option<&Path>,
    progress: impl FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<Installed> {
    install_files(dir, &FILES, copy_from, &download, progress, cancel)
}

type Fetch<'a> = &'a dyn Fn(&ModelFile) -> Result<Box<dyn Read>>;

fn download(file: &ModelFile) -> Result<Box<dyn Read>> {
    let url = format!(
        "https://huggingface.co/{REPOSITORY}/resolve/{REVISION}/{}",
        file.remote_path
    );
    let response = ureq::get(&url)
        .call()
        .map_err(|error| Error::Semantic(format!("couldn't download {}: {error}", file.name)))?;
    Ok(Box::new(response.into_reader()))
}

fn install_files(
    dir: &Path,
    files: &[ModelFile],
    copy_from: Option<&Path>,
    fetch: Fetch<'_>,
    mut progress: impl FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<Installed> {
    fs::create_dir_all(dir).at(dir)?;
    let total = files.iter().map(|file| file.bytes).sum();
    let mut done = 0;
    let mut installed = Installed::default();
    progress(DownloadProgress { done, total });
    for file in files {
        if has_file(dir, file) {
            installed.present += 1;
        } else {
            let copied = match copy_from.filter(|from| has_file(from, file)) {
                Some(from) => {
                    let path = from.join(file.name);
                    let reader = fs::File::open(&path).at(&path)?;
                    stage(dir, file, reader, done, total, &mut progress, cancel)?
                }
                None => false,
            };
            if copied {
                installed.copied += 1;
            } else if stage(dir, file, fetch(file)?, done, total, &mut progress, cancel)? {
                installed.downloaded += 1;
            } else {
                return Err(Error::Semantic(format!(
                    "{} didn't match its expected checksum; try again",
                    file.name
                )));
            }
        }
        done += file.bytes;
        progress(DownloadProgress { done, total });
    }
    Ok(installed)
}

/// Streams `reader` into `dir` as `file`, keeping it only when its size and
/// SHA-256 match. Returns whether it was kept.
fn stage(
    dir: &Path,
    file: &ModelFile,
    mut reader: impl Read,
    done: u64,
    total: u64,
    progress: &mut impl FnMut(DownloadProgress),
    cancel: &AtomicBool,
) -> Result<bool> {
    let staged = dir.join(format!("{}.part", file.name));
    let mut writer = fs::File::create(&staged).at(&staged)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 256 * 1024];
    let mut received = 0;
    loop {
        if cancel.load(Ordering::Relaxed) {
            drop(writer);
            let _ = fs::remove_file(&staged);
            return Err(Error::Cancelled);
        }
        let read = reader
            .read(&mut buffer)
            .map_err(|error| Error::Semantic(format!("couldn't read {}: {error}", file.name)))?;
        if read == 0 {
            break;
        }
        writer.write_all(&buffer[..read]).at(&staged)?;
        hasher.update(&buffer[..read]);
        received += read as u64;
        progress(DownloadProgress {
            done: done + received.min(file.bytes),
            total,
        });
    }
    writer.sync_all().at(&staged)?;
    drop(writer);
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if received != file.bytes || digest != file.sha256 {
        let _ = fs::remove_file(&staged);
        return Ok(false);
    }
    let target = dir.join(file.name);
    fs::rename(&staged, &target).at(&target)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn model_file(name: &'static str, content: &str) -> ModelFile {
        let sha256 = crate::fsutil::sha256_hex(content.as_bytes());
        ModelFile {
            name,
            remote_path: name,
            bytes: content.len() as u64,
            sha256: Box::leak(sha256.into_boxed_str()),
        }
    }

    fn no_network(file: &ModelFile) -> Result<Box<dyn Read>> {
        panic!("tried to download {}", file.name)
    }

    #[test]
    fn installed_means_every_file_at_its_expected_size() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!is_installed(dir.path()));

        for file in FILES {
            let handle = fs::File::create(dir.path().join(file.name)).unwrap();
            handle.set_len(file.bytes).unwrap();
        }
        assert!(is_installed(dir.path()));

        fs::File::create(dir.path().join("tokenizer.json"))
            .unwrap()
            .set_len(10)
            .unwrap();
        assert!(
            !is_installed(dir.path()),
            "a truncated file isn't installed"
        );
    }

    #[test]
    fn remove_deletes_the_directory_and_tolerates_absence() {
        let data = tempfile::tempdir().unwrap();
        let dir = data.path().join("models").join(DIRECTORY);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("config.json"), "{}").unwrap();

        remove(&dir).unwrap();
        assert!(!dir.exists());
        remove(&dir).unwrap();
    }

    #[test]
    fn the_download_is_about_135_megabytes() {
        assert_eq!(download_bytes() / 1_000_000, 135);
    }

    #[test]
    fn the_model_lives_beside_the_archives_and_agent_history_is_a_sibling() {
        assert!(default_dir().ends_with(".local/share/chat-archive/models/multilingual-e5-small"));
        assert!(
            agent_history_dir()
                .ends_with(".local/share/agent-history/models/multilingual-e5-small")
        );
    }

    #[test]
    fn a_verified_copy_is_copied_instead_of_downloaded() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join("agent-history"), temp.path().join("ours"));
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("config.json"), "{\"a\":1}").unwrap();
        fs::write(from.join("tokenizer.json"), "tokens").unwrap();
        let files = [
            model_file("config.json", "{\"a\":1}"),
            model_file("tokenizer.json", "tokens"),
        ];
        let mut last = DownloadProgress::default();

        let installed = install_files(
            &to,
            &files,
            Some(&from),
            &no_network,
            |progress| last = progress,
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(installed.copied, 2);
        assert_eq!(installed.downloaded, 0);
        assert_eq!(
            fs::read_to_string(to.join("tokenizer.json")).unwrap(),
            "tokens"
        );
        assert_eq!(last.done, last.total);
        assert!(
            from.join("tokenizer.json").exists(),
            "the source is left alone"
        );
    }

    #[test]
    fn a_copy_that_fails_its_checksum_is_downloaded_instead() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join("agent-history"), temp.path().join("ours"));
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("config.json"), "{\"b\":1}").unwrap();
        let files = [model_file("config.json", "{\"a\":1}")];
        let downloads = Cell::new(0);
        let fetch = |_: &ModelFile| -> Result<Box<dyn Read>> {
            downloads.set(downloads.get() + 1);
            Ok(Box::new(std::io::Cursor::new(b"{\"a\":1}".to_vec())))
        };

        let installed = install_files(
            &to,
            &files,
            Some(&from),
            &fetch,
            |_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(installed.downloaded, 1);
        assert_eq!(downloads.get(), 1);
        assert_eq!(
            fs::read_to_string(to.join("config.json")).unwrap(),
            "{\"a\":1}"
        );
        assert!(!to.join("config.json.part").exists());
    }

    #[test]
    fn a_download_that_fails_its_checksum_is_refused_and_not_kept() {
        let temp = tempfile::tempdir().unwrap();
        let files = [model_file("config.json", "{\"a\":1}")];
        let fetch = |_: &ModelFile| -> Result<Box<dyn Read>> {
            Ok(Box::new(std::io::Cursor::new(b"{\"x\":1}".to_vec())))
        };

        let result = install_files(
            temp.path(),
            &files,
            None,
            &fetch,
            |_| {},
            &AtomicBool::new(false),
        );

        assert!(matches!(result, Err(Error::Semantic(_))));
        assert!(!temp.path().join("config.json").exists());
        assert!(!temp.path().join("config.json.part").exists());
    }

    #[test]
    fn files_already_in_place_are_kept() {
        let temp = tempfile::tempdir().unwrap();
        fs::write(temp.path().join("config.json"), "{\"a\":1}").unwrap();
        let files = [model_file("config.json", "{\"a\":1}")];

        let installed = install_files(
            temp.path(),
            &files,
            None,
            &no_network,
            |_| {},
            &AtomicBool::new(false),
        )
        .unwrap();

        assert_eq!(installed.present, 1);
    }
}
