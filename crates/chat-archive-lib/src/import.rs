use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::archive::{
    Archive, EXPORTS_DIR, META_FILE, Outcome, RAW_FILE, READABLE_FILE, Stored, move_dir,
};
use crate::chatgpt;
use crate::claude::{self, Project};
use crate::error::{IoContext, Result};
use crate::export::{Export, Original};
use crate::files::saved_in;
use crate::fsutil::{child_dirs, pretty_json, read_json, sha256_hex, write_atomic};
use crate::gemini;
use crate::meta::{Incoming, Kind, Provenance, Source, is_newer};
use crate::naming;
use crate::thread::Thread;

const PROJECTS_DIR: &str = "projects";
const PROJECT_FILE: &str = "project.json";
const MEMORIES_DIR: &str = "memories";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub added: usize,
    pub updated: usize,
    pub renamed: usize,
    pub unchanged: usize,
    pub kept_newer: usize,
}

impl Counts {
    fn record(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Added => self.added += 1,
            Outcome::Updated { renamed } => {
                self.updated += 1;
                self.renamed += usize::from(renamed);
            }
            Outcome::Unchanged => self.unchanged += 1,
            Outcome::KeptNewer => self.kept_newer += 1,
        }
    }

    pub fn total(&self) -> usize {
        self.added + self.updated + self.unchanged + self.kept_newer
    }
}

#[derive(Debug)]
pub struct ImportReport {
    pub source: Source,
    /// Where the Export's original files are kept, relative to the Archive.
    pub exports_dir: PathBuf,
    pub originals_copied: usize,
    pub conversations: Counts,
    pub design_chats: Counts,
    pub projects: Counts,
    pub memories: Counts,
    /// Images and other attachments newly copied into Conversation folders.
    pub attachments_copied: usize,
    /// Every Conversation the Export held, whatever happened to it.
    pub conversation_ids: Vec<(Source, String)>,
}

/// The Readable copy of a Conversation, from its raw data; `files` maps
/// attachment ids to paths inside the Conversation's folder.
pub fn readable_copy(incoming: &Incoming, files: &HashMap<String, String>) -> String {
    match incoming.source {
        Source::Claude => claude::render(incoming),
        Source::ChatGpt => chatgpt::render(incoming, files),
        Source::Gemini => gemini::render(incoming, files),
    }
}

pub fn parse(source: Source, kind: Kind, raw: Value) -> Result<Incoming> {
    match source {
        Source::Claude => claude::parse(raw, kind),
        Source::ChatGpt => chatgpt::parse(raw),
        Source::Gemini => gemini::parse(raw),
    }
}

/// The attachments a Conversation shows; `available` names the files that
/// could be them, for Sources that refer to files by name.
fn attachment_ids(incoming: &Incoming, available: &BTreeSet<String>) -> BTreeSet<String> {
    match incoming.source {
        Source::Claude => BTreeSet::new(),
        Source::ChatGpt => chatgpt::asset_ids(&incoming.raw),
        Source::Gemini => gemini::file_ids(&incoming.raw, available),
    }
}

/// Gemini's Exports only hold recent activity, so a Gemini Conversation
/// already in the Archive is joined with the incoming copy rather than
/// replaced by it; the joined copy then holds everything either had.
fn joined_with_stored(
    incoming: Incoming,
    stored_dir: &Path,
    provenance: &Provenance,
) -> Result<(Incoming, Provenance)> {
    let meta: crate::Meta = read_json(&stored_dir.join(META_FILE))?;
    let stored: Value = read_json(&stored_dir.join(RAW_FILE))?;
    let incoming_is_later = provenance.exported_at >= meta.exported_at;
    let (joined, provenance) = if incoming_is_later {
        (gemini::merge(&stored, &incoming.raw), provenance.clone())
    } else {
        let kept = Provenance {
            exported_at: meta.exported_at,
            imported_from: meta.imported_from,
            imported_at: provenance.imported_at,
        };
        (gemini::merge(&incoming.raw, &stored), kept)
    };
    Ok((gemini::parse(joined)?, provenance))
}

pub fn import(
    archive: &mut Archive,
    paths: &[PathBuf],
    now: DateTime<Utc>,
) -> Result<ImportReport> {
    let export = Export::read(paths)?;
    let source = export.source()?;
    let mut incoming = Vec::new();
    for (kind, items) in [
        (Kind::Conversation, &export.conversations),
        (Kind::DesignChat, &export.design_chats),
    ] {
        for raw in items {
            incoming.push(parse(source, kind, raw.clone())?);
        }
    }
    let exported_at = export
        .created_at
        .or_else(|| incoming.iter().map(|i| i.updated_at).max())
        .unwrap_or(now);
    let label = exported_at.format("%Y-%m-%d").to_string();
    let exports_dir = Path::new(EXPORTS_DIR).join(source.dir_name()).join(&label);
    let originals_copied = keep_originals(
        archive,
        &export.originals,
        &archive.exports_dir(source, &label),
    )?;
    let provenance = Provenance {
        exported_at,
        imported_from: exports_dir.to_string_lossy().replace('\\', "/"),
        imported_at: now,
    };

    let mut report = ImportReport {
        source,
        exports_dir,
        originals_copied,
        conversations: Counts::default(),
        design_chats: Counts::default(),
        projects: Counts::default(),
        memories: Counts::default(),
        attachments_copied: 0,
        conversation_ids: Vec::new(),
    };
    let named_files: BTreeSet<String> = match source {
        Source::Gemini => export.files.names().cloned().collect(),
        Source::Claude | Source::ChatGpt => BTreeSet::new(),
    };
    let mut used_files = BTreeSet::new();
    for conversation in incoming {
        let existing = archive.dir_of(conversation.source, conversation.kind, &conversation.id);
        let (conversation, provenance) = match &existing {
            Some(dir) if source == Source::Gemini => {
                joined_with_stored(conversation, dir, &provenance)?
            }
            _ => (conversation, provenance.clone()),
        };
        let mut files = existing.map(|dir| saved_in(&dir)).unwrap_or_default();
        let mut available = named_files.clone();
        available.extend(files.keys().cloned());
        let attachments = attachment_ids(&conversation, &available);
        files.extend(export.files.planned(&attachments));
        let readable = readable_copy(&conversation, &files);
        let outcome = if source == Source::Gemini {
            archive.store_joined(&conversation, &readable, &provenance)?
        } else {
            archive.store(&conversation, &readable, &provenance)?
        };
        let dir = archive
            .dir_of(conversation.source, conversation.kind, &conversation.id)
            .expect("a stored conversation has a folder");
        let copied = export.files.copy_into(&attachments, &dir)?;
        report.attachments_copied += copied;
        used_files.extend(attachments);
        if copied > 0 && matches!(outcome, Outcome::Unchanged | Outcome::KeptNewer) {
            rerender_one(&dir, conversation.source, conversation.kind)?;
        }
        match conversation.kind {
            Kind::Conversation => report.conversations.record(outcome),
            Kind::DesignChat => report.design_chats.record(outcome),
        }
        report
            .conversation_ids
            .push((conversation.source, conversation.id.clone()));
    }
    if source == Source::Gemini {
        report.originals_copied += keep_unused_files(archive, &export.loose, &used_files, &label)?;
    }
    let project_names =
        store_projects(archive, &export.projects, &provenance, &mut report.projects)?;
    store_memories(
        archive,
        &export.memories,
        &project_names,
        &provenance,
        &mut report.memories,
    )?;
    Ok(report)
}

/// A stored Conversation's Thread; image paths are relative to its folder.
pub fn load_thread(stored: &Stored) -> Result<(Incoming, Thread)> {
    let raw: Value = read_json(&stored.raw_path())?;
    let incoming = parse(stored.meta.source, stored.meta.kind, raw)?;
    let thread = match incoming.source {
        Source::Claude => claude::thread(&incoming),
        Source::ChatGpt => chatgpt::thread(&incoming, &saved_in(&stored.dir)),
        Source::Gemini => gemini::thread(&incoming, &saved_in(&stored.dir)),
    };
    Ok((incoming, thread))
}

/// Regenerates every Readable copy from its raw data; returns how many changed.
pub fn rerender(archive: &Archive) -> Result<usize> {
    let mut changed = 0;
    for stored in archive.conversations()? {
        if rerender_one(&stored.dir, stored.meta.source, stored.meta.kind)? {
            changed += 1;
        }
    }
    Ok(changed)
}

fn rerender_one(dir: &Path, source: Source, kind: Kind) -> Result<bool> {
    let raw: Value = read_json(&dir.join(RAW_FILE))?;
    let incoming = parse(source, kind, raw)?;
    let readable = readable_copy(&incoming, &saved_in(dir));
    let path = dir.join(READABLE_FILE);
    if fs::read_to_string(&path).ok().as_deref() == Some(readable.as_str()) {
        return Ok(false);
    }
    write_atomic(&path, readable.as_bytes())?;
    Ok(true)
}

/// Copies the Export's data files into the Archive byte for byte, keeping
/// their layout and skipping ones already there.
fn keep_originals(archive: &Archive, originals: &[Original], target: &Path) -> Result<usize> {
    let archive_root = fs::canonicalize(archive.root()).at(archive.root())?;
    let mut copied = 0;
    for original in originals {
        if original.path.starts_with(&archive_root) {
            continue;
        }
        let bytes = fs::read(&original.path).at(&original.path)?;
        let hash = sha256_hex(&bytes);
        let name = original
            .relative
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("export")
            .to_string();
        let dir = target.join(original.relative.parent().unwrap_or(Path::new("")));
        let mut destination = dir.join(&name);
        let mut attempt = 1;
        loop {
            match fs::read(&destination) {
                Ok(existing) if sha256_hex(&existing) == hash => break,
                Ok(_) => {
                    attempt += 1;
                    destination = dir.join(numbered(&name, attempt));
                }
                Err(_) => {
                    write_atomic(&destination, &bytes)?;
                    copied += 1;
                    break;
                }
            }
        }
    }
    Ok(copied)
}

/// Gemini's Takeout names neither the chat nor the entry that some of its
/// files (mostly generated images) belong to. Those given loose are kept with
/// the Export, so that nothing it held is lost; a zip is kept whole anyway.
fn keep_unused_files(
    archive: &Archive,
    loose: &[Original],
    used: &BTreeSet<String>,
    label: &str,
) -> Result<usize> {
    let unused: Vec<Original> = loose
        .iter()
        .filter(|file| {
            file.relative
                .file_name()
                .is_some_and(|name| !used.contains(&*name.to_string_lossy()))
        })
        .cloned()
        .collect();
    keep_originals(
        archive,
        &unused,
        &archive.exports_dir(Source::Gemini, label),
    )
}

fn numbered(name: &str, attempt: usize) -> String {
    match name.rsplit_once('.') {
        Some((stem, extension)) => format!("{stem} ({attempt}).{extension}"),
        None => format!("{name} ({attempt})"),
    }
}

/// Stores Claude projects; returns their names by id, for the memories page.
fn store_projects(
    archive: &Archive,
    projects: &[Value],
    provenance: &Provenance,
    counts: &mut Counts,
) -> Result<HashMap<String, String>> {
    let projects_dir = archive.source_dir(Source::Claude).join(PROJECTS_DIR);
    let mut existing: HashMap<String, PathBuf> = HashMap::new();
    for dir in child_dirs(&projects_dir)? {
        if let Ok(raw) = read_json::<Value>(&dir.join(PROJECT_FILE))
            && let Some(id) = raw.get("uuid").and_then(Value::as_str)
        {
            existing.insert(id.to_string(), dir);
        }
    }
    let mut names = HashMap::new();
    for raw in projects {
        let project = Project::parse(raw)?;
        names.insert(project.id.clone(), project.name.clone());
        let bytes = pretty_json(raw)?;
        let wanted = projects_dir.join(naming::named_dir(&project.name, &project.id));
        let outcome = match existing.get(&project.id) {
            None => Outcome::Added,
            Some(dir) => {
                let stored: Value = read_json(&dir.join(PROJECT_FILE))?;
                if pretty_json(&stored)? == bytes {
                    counts.record(Outcome::Unchanged);
                    continue;
                }
                let stored_version = (
                    Project::parse(&stored)?.updated_at,
                    Sidecar::read(&dir.join(META_FILE)),
                );
                if !is_newer((project.updated_at, provenance.exported_at), stored_version) {
                    counts.record(Outcome::KeptNewer);
                    continue;
                }
                if *dir != wanted {
                    move_dir(dir, &wanted)?;
                }
                Outcome::Updated {
                    renamed: *dir != wanted,
                }
            }
        };
        write_project(&wanted, &project, &bytes)?;
        Sidecar::write(&wanted.join(META_FILE), provenance)?;
        existing.insert(project.id.clone(), wanted);
        counts.record(outcome);
    }
    Ok(names)
}

fn write_project(dir: &Path, project: &Project, bytes: &[u8]) -> Result<()> {
    write_atomic(&dir.join(PROJECT_FILE), bytes)?;
    let instructions = dir.join("instructions.md");
    match project.instructions() {
        Some(text) => write_atomic(&instructions, format!("{}\n", text.trim_end()).as_bytes())?,
        None if instructions.exists() => fs::remove_file(&instructions).at(&instructions)?,
        None => {}
    }
    let docs_dir = dir.join("docs");
    if docs_dir.exists() {
        fs::remove_dir_all(&docs_dir).at(&docs_dir)?;
    }
    let mut used = HashMap::<String, usize>::new();
    for (name, content) in project.docs() {
        let base = naming::safe_file_name(name);
        let seen = used.entry(base.clone()).or_insert(0);
        *seen += 1;
        let file = if *seen == 1 {
            base
        } else {
            numbered(&base, *seen)
        };
        write_atomic(&docs_dir.join(file), content.as_bytes())?;
    }
    Ok(())
}

/// Stores each account's memories as `memories-<account id8>`, since one
/// Archive can hold Exports from several Claude accounts.
fn store_memories(
    archive: &Archive,
    memories: &[Value],
    project_names: &HashMap<String, String>,
    provenance: &Provenance,
    counts: &mut Counts,
) -> Result<()> {
    let dir = archive.source_dir(Source::Claude).join(MEMORIES_DIR);
    for raw in memories {
        let account = raw
            .get("account_uuid")
            .and_then(Value::as_str)
            .unwrap_or("account");
        let stem = format!("memories-{}", naming::short_id(account));
        let json_path = dir.join(format!("{stem}.json"));
        let sidecar_path = dir.join(format!("{stem}.meta.json"));
        let bytes = pretty_json(raw)?;
        let outcome = match read_json::<Value>(&json_path) {
            Err(_) => Outcome::Added,
            Ok(stored) if pretty_json(&stored)? == bytes => Outcome::Unchanged,
            Ok(stored)
                if !is_newer(
                    (claude::memories_updated_at(raw), provenance.exported_at),
                    (
                        claude::memories_updated_at(&stored),
                        Sidecar::read(&sidecar_path),
                    ),
                ) =>
            {
                Outcome::KeptNewer
            }
            Ok(_) => Outcome::Updated { renamed: false },
        };
        if matches!(outcome, Outcome::Added | Outcome::Updated { .. }) {
            write_atomic(&json_path, &bytes)?;
            let readable = claude::render_memories(raw, project_names);
            write_atomic(&dir.join(format!("{stem}.md")), readable.as_bytes())?;
            Sidecar::write(&sidecar_path, provenance)?;
        }
        counts.record(outcome);
    }
    Ok(())
}

/// Provenance stored beside things that have no `meta.json` of their own format.
#[derive(serde::Serialize, serde::Deserialize)]
struct Sidecar {
    exported_at: DateTime<Utc>,
    imported_from: String,
    imported_at: DateTime<Utc>,
}

impl Sidecar {
    /// When the stored copy was exported; the distant past when unknown.
    fn read(path: &Path) -> DateTime<Utc> {
        read_json::<Sidecar>(path).map_or(DateTime::<Utc>::MIN_UTC, |s| s.exported_at)
    }

    fn write(path: &Path, provenance: &Provenance) -> Result<()> {
        let sidecar = Sidecar {
            exported_at: provenance.exported_at,
            imported_from: provenance.imported_from.clone(),
            imported_at: provenance.imported_at,
        };
        let value = serde_json::to_value(&sidecar).expect("sidecar serialises");
        write_atomic(path, &pretty_json(&value)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 10, 22, 0, 0).unwrap()
    }

    fn conversation(name: &str, updated: &str, text: &str) -> Value {
        json!({
            "uuid": "0198dba5-2091-733d-ae05-33a6f4c72adf",
            "name": name,
            "created_at": "2025-03-14T08:12:03Z",
            "updated_at": updated,
            "chat_messages": [{
                "uuid": "m1", "parent_message_uuid": "00000000-0000-4000-8000-000000000000",
                "sender": "human", "created_at": "2025-03-14T08:12:03Z", "text": text,
                "content": [{"type": "text", "text": text}], "attachments": [], "files": []
            }]
        })
    }

    fn export_file(dir: &Path, name: &str, conversations: Vec<Value>) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(
            path.join("conversations.json"),
            Value::Array(conversations).to_string(),
        )
        .unwrap();
        path
    }

    #[test]
    fn importing_twice_changes_nothing() {
        let inputs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let export = export_file(
            inputs.path(),
            "e1",
            vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Hej")],
        );
        let mut archive = Archive::create(root.path()).unwrap();

        let first = import(&mut archive, std::slice::from_ref(&export), now()).unwrap();
        let second = import(&mut archive, &[export], now()).unwrap();

        assert_eq!(first.conversations.added, 1);
        assert_eq!(second.conversations.unchanged, 1);
        assert_eq!(second.originals_copied, 0, "the export was already kept");
        let stored = archive.conversations().unwrap();
        assert_eq!(stored.len(), 1);
        assert!(
            stored[0]
                .dir
                .ends_with("claude/conversations/2025/03/2025-03-14 Gotland · f4c72adf")
        );
        assert!(
            root.path()
                .join("_exports/claude/2025-03-14/e1/conversations.json")
                .is_file()
        );
    }

    #[test]
    fn a_newer_export_updates_and_renames_in_place() {
        let inputs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let old = export_file(
            inputs.path(),
            "old",
            vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Hej")],
        );
        let new = export_file(
            inputs.path(),
            "new",
            vec![conversation(
                "Gotland i juli",
                "2025-07-01T09:00:00Z",
                "Hej igen",
            )],
        );
        let mut archive = Archive::create(root.path()).unwrap();

        import(&mut archive, &[old], now()).unwrap();
        let report = import(&mut archive, &[new], now()).unwrap();

        assert_eq!(report.conversations.updated, 1);
        assert_eq!(report.conversations.renamed, 1);
        let stored = archive.conversations().unwrap();
        assert_eq!(stored.len(), 1);
        assert!(
            stored[0]
                .dir
                .ends_with("2025-03-14 Gotland i juli · f4c72adf")
        );
        assert!(
            fs::read_to_string(stored[0].readable_path())
                .unwrap()
                .contains("Hej igen")
        );
    }

    #[test]
    fn an_older_export_never_overwrites_newer_data() {
        let inputs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let new = export_file(
            inputs.path(),
            "new",
            vec![conversation("Gotland", "2025-07-01T09:00:00Z", "Senaste")],
        );
        let old = export_file(
            inputs.path(),
            "old",
            vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Gammal")],
        );
        let mut archive = Archive::create(root.path()).unwrap();

        import(&mut archive, &[new], now()).unwrap();
        let report = import(&mut archive, &[old], now()).unwrap();

        assert_eq!(report.conversations.kept_newer, 1);
        let stored = &archive.conversations().unwrap()[0];
        assert!(
            fs::read_to_string(stored.readable_path())
                .unwrap()
                .contains("Senaste")
        );
    }

    #[test]
    fn on_equal_timestamps_the_later_export_wins_whatever_the_order() {
        let inputs = tempfile::tempdir().unwrap();
        let thin = export_file(
            inputs.path(),
            "thin",
            vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Tunn")],
        );
        let rich = inputs.path().join("rich");
        fs::create_dir_all(&rich).unwrap();
        fs::write(
            rich.join("conversations.json"),
            Value::Array(vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Rik")]).to_string(),
        )
        .unwrap();
        fs::write(
            rich.join("manifest.json"),
            json!({"created_at": "2026-12-10T00:00:00Z"}).to_string(),
        )
        .unwrap();

        for order in [[&thin, &rich], [&rich, &thin]] {
            let root = tempfile::tempdir().unwrap();
            let mut archive = Archive::create(root.path()).unwrap();
            for export in order {
                import(&mut archive, std::slice::from_ref(export), now()).unwrap();
            }
            let stored = &archive.conversations().unwrap()[0];
            assert!(
                fs::read_to_string(stored.readable_path())
                    .unwrap()
                    .contains("Rik")
            );
        }
    }

    #[test]
    fn claude_projects_keep_instructions_and_documents() {
        let inputs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let export = inputs.path().join("export");
        fs::create_dir_all(export.join("projects")).unwrap();
        fs::write(
            export.join("projects/p.json"),
            json!({
                "uuid": "0198dba5-2091-733d-ae05-33a6f4c72adf", "name": "Resor",
                "prompt_template": "Svara på svenska.", "updated_at": "2025-01-01T00:00:00Z",
                "docs": [{"filename": "packlista.md", "content": "- tandborste"},
                         {"filename": "packlista.md", "content": "- pass"}]
            })
            .to_string(),
        )
        .unwrap();
        let mut archive = Archive::create(root.path()).unwrap();

        let report = import(&mut archive, &[export], now()).unwrap();

        assert_eq!(report.projects.added, 1);
        let dir = root.path().join("claude/projects/Resor · f4c72adf");
        assert_eq!(
            fs::read_to_string(dir.join("instructions.md")).unwrap(),
            "Svara på svenska.\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("docs/packlista.md")).unwrap(),
            "- tandborste"
        );
        assert_eq!(
            fs::read_to_string(dir.join("docs/packlista (2).md")).unwrap(),
            "- pass"
        );
    }

    #[test]
    fn gemini_imports_join_so_activity_google_deleted_stays_whatever_the_order() {
        use crate::gemini::tests::{entry, page};
        let chat = Some("3b9e6c2f0a5d8e41");
        let first = entry(
            "Prompted\u{a0}plan a trip<br>14 Mar 2025, 09:12:03 CET<br><p>Day 1</p>",
            chat,
        );
        let second = entry(
            "Prompted\u{a0}and back?<br>20 Mar 2025, 10:00:00 CET<br><p>Evening ferry</p>",
            chat,
        );
        let inputs = tempfile::tempdir().unwrap();
        let takeout = |name: &str, entries: &[String]| {
            let folder = inputs.path().join(name).join("Gemini Apps");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("My Activity.html"), page(entries)).unwrap();
            inputs.path().join(name)
        };
        let older = takeout("older", std::slice::from_ref(&first));
        let newer = takeout("newer", std::slice::from_ref(&second));

        for order in [[&older, &newer], [&newer, &older]] {
            let root = tempfile::tempdir().unwrap();
            let mut archive = Archive::create(root.path()).unwrap();
            for export in order {
                import(&mut archive, std::slice::from_ref(export), now()).unwrap();
            }
            let again = import(&mut archive, std::slice::from_ref(order[1]), now()).unwrap();

            assert_eq!(again.conversations.unchanged, 1);
            let stored = archive.conversations().unwrap();
            assert_eq!(stored.len(), 1);
            assert_eq!(stored[0].meta.title, "plan a trip");
            let readable = fs::read_to_string(stored[0].readable_path()).unwrap();
            assert!(readable.contains("Day 1") && readable.contains("Evening ferry"));
        }
    }

    #[test]
    fn rerender_rewrites_only_stale_copies() {
        let inputs = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let export = export_file(
            inputs.path(),
            "e1",
            vec![conversation("Gotland", "2025-03-14T09:00:00Z", "Hej")],
        );
        let mut archive = Archive::create(root.path()).unwrap();
        import(&mut archive, &[export], now()).unwrap();
        let stored = &archive.conversations().unwrap()[0];
        fs::write(stored.readable_path(), "edited by hand").unwrap();

        assert_eq!(rerender(&archive).unwrap(), 1);
        assert_eq!(rerender(&archive).unwrap(), 0);
    }
}
