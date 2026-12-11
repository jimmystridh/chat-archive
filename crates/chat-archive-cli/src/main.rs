use anyhow::{Context, Result};
use chat_archive_lib::{
    Archive, Counts, FoundBy, IndexProgress, Kind, SearchHit, SearchIndex, Source, Stored, import,
    rerender,
};
use clap::{Parser, Subcommand};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "ca", about = "Keep an archive of your AI chat conversations")]
struct Cli {
    /// The Archive folder.
    /// Defaults to $CHAT_ARCHIVE, then the folder chosen in the desktop app.
    #[arg(long, short, global = true, env = "CHAT_ARCHIVE")]
    archive: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import an Export: a folder of zips, a zip, or a conversations.json. Creates the Archive if needed.
    Import {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Give every Conversation in the Export this Label (repeatable).
        #[arg(long = "label", short = 'l')]
        labels: Vec<String>,
    },
    /// List the Labels and how many Conversations have each.
    Labels,
    /// Find Conversations containing words and, with semantic search on, about
    /// them (indexes new ones first). Wrap the query in double quotes for its
    /// exact words only.
    Search {
        #[arg(required = true)]
        query: Vec<String>,
        /// Only Conversations containing the words, even with semantic search on.
        #[arg(short = 'e', long, conflicts_with = "meaning")]
        exact: bool,
        /// Only Conversations about the query, found by meaning (needs `ca semantic on`).
        #[arg(short = 'm', long)]
        meaning: bool,
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Semantic search: show its state, or turn it on, off, or rebuild it.
    Semantic {
        #[command(subcommand)]
        change: Option<SemanticChange>,
    },
    /// Show what the Archive holds.
    Stats,
    /// Regenerate every Readable copy from its raw data.
    Render,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Subcommand)]
enum SemanticChange {
    /// Install the model (a 135 MB download once, or a copy of agent-history's)
    /// and embed every Conversation on this computer; nothing is sent anywhere.
    On,
    /// Turn semantic search off: delete the model and the semantic index.
    Off,
    /// Forget every embedded Conversation and embed them all again.
    Rebuild,
}

/// Which searches `ca search` runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Words, merged with meaning when semantic search is on.
    Both,
    Words,
    Meaning,
}

/// What a search found, and a tip for when semantic search could have helped.
struct Found {
    hits: Vec<SearchHit>,
    hint: Option<String>,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.archive.or_else(configured_archive).context(
        "no archive given: pass --archive <folder>, set CHAT_ARCHIVE, or choose one in the desktop app",
    )?;
    match cli.command {
        Command::Import { paths, labels } => {
            let mut archive = Archive::create(&root)?;
            let report = import(&mut archive, &paths, chrono::Utc::now())?;
            println!(
                "Imported a {} export; original files kept in {} ({} new).",
                report.source,
                report.exports_dir.display(),
                report.originals_copied
            );
            print_counts("Conversations", &report.conversations);
            print_counts("Design chats", &report.design_chats);
            print_counts("Claude projects", &report.projects);
            print_counts("Memories", &report.memories);
            if report.attachments_copied > 0 {
                println!(
                    "  Images and attachments copied: {}",
                    report.attachments_copied
                );
            }
            for label in &labels {
                let added = archive
                    .labels()
                    .add_to_all(&report.conversation_ids, label)?;
                println!("  Labelled {added} conversations “{label}”.");
            }
        }
        Command::Stats => {
            let archive = Archive::open(&root)?;
            let mut groups: BTreeMap<(Source, Kind), Vec<chat_archive_lib::Meta>> = BTreeMap::new();
            for stored in archive.conversations()? {
                groups
                    .entry((stored.meta.source, stored.meta.kind))
                    .or_default()
                    .push(stored.meta);
            }
            if groups.is_empty() {
                println!("The archive is empty.");
            }
            for ((source, kind), metas) in groups {
                let first = metas.iter().map(|m| m.created_at).min().expect("non-empty");
                let last = metas.iter().map(|m| m.updated_at).max().expect("non-empty");
                let messages: usize = metas.iter().map(|m| m.message_count).sum();
                println!(
                    "{source} {}: {} ({messages} messages), {} – {}",
                    kind.dir_name().replace('-', " "),
                    metas.len(),
                    first.format("%Y-%m-%d"),
                    last.format("%Y-%m-%d")
                );
            }
        }
        Command::Labels => {
            let archive = Archive::open(&root)?;
            let book = archive.labels().read();
            if book.labels().is_empty() {
                println!("No labels yet.");
            }
            for label in book.labels() {
                println!(
                    "{} ({}): {}",
                    label.name,
                    label.color.name(),
                    book.count(&label.name)
                );
            }
        }
        Command::Search {
            query,
            exact,
            meaning,
            limit,
        } => {
            let archive = Archive::open(&root)?;
            let conversations = archive.conversations()?;
            let index = SearchIndex::open_for(&archive)?;
            let line = ProgressLine::default();
            index.sync(&conversations, |progress| line.show("Indexing", progress))?;
            let mode = match (exact, meaning) {
                (true, _) => Mode::Words,
                (_, true) => Mode::Meaning,
                _ => Mode::Both,
            };
            let found = meaning::search(
                &archive,
                &conversations,
                &index,
                &query.join(" "),
                mode,
                limit,
                &|progress| line.show("Embedding conversations", progress),
            )?;
            line.finish();
            print_hits(&conversations, &found.hits);
            if let Some(hint) = found.hint {
                eprintln!("{hint}");
            }
        }
        Command::Semantic { change } => {
            let archive = Archive::open(&root)?;
            let conversations = archive.conversations()?;
            let line = ProgressLine::default();
            let report = meaning::semantic(
                &archive,
                &conversations,
                change,
                &|done, total| {
                    eprint!(
                        "\r\x1b[2KInstalling the semantic search model: {} of {}",
                        megabytes(done),
                        megabytes(total)
                    );
                    line.shown.set(true);
                },
                &|progress| line.show("Embedding conversations", progress),
            )?;
            line.finish();
            println!("{report}");
        }
        Command::Render => {
            let archive = Archive::open(&root)?;
            println!("Regenerated {} readable copies.", rerender(&archive)?);
        }
    }
    Ok(())
}

/// A progress line on stderr, rewritten in place.
#[derive(Default)]
struct ProgressLine {
    shown: Cell<bool>,
}

impl ProgressLine {
    fn show(&self, what: &str, progress: IndexProgress) {
        if progress.total > 0 && (progress.done % 50 == 0 || progress.done == progress.total) {
            eprint!("\r\x1b[2K{what} {}/{}", progress.done, progress.total);
            self.shown.set(true);
        }
    }

    fn finish(&self) {
        if self.shown.get() {
            eprintln!();
        }
    }
}

fn print_hits(conversations: &[Stored], hits: &[SearchHit]) {
    let titles: std::collections::HashMap<(Source, &str), (&str, chrono::DateTime<chrono::Utc>)> =
        conversations
            .iter()
            .map(|s| {
                (
                    (s.meta.source, s.meta.id.as_str()),
                    (s.meta.title.as_str(), s.meta.created_at),
                )
            })
            .collect();
    if hits.is_empty() {
        println!("No matches.");
    }
    for hit in hits {
        let (title, created) = titles
            .get(&(hit.source, hit.id.as_str()))
            .copied()
            .unwrap_or(("?", chrono::Utc::now()));
        let found_by = match hit.found_by {
            FoundBy::Words => "",
            FoundBy::Meaning => " · by meaning",
            FoundBy::Both => " · words and meaning",
        };
        println!(
            "{} · {} · {title}{found_by}",
            created.format("%Y-%m-%d"),
            hit.source
        );
        println!("    {}", hit.snippet.replace('\n', " "));
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{} MB", (bytes + 500_000) / 1_000_000)
}

/// Semantic search, on the targets with a prebuilt ONNX Runtime (ADR 0003).
/// Keep this cfg in step with the target-specific dependency in Cargo.toml.
#[cfg(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
mod meaning {
    use anyhow::{Result, bail};
    use chat_archive_lib::semantic::{hybrid, model};
    use chat_archive_lib::{
        Archive, IndexProgress, Installed, Meaning, SearchIndex, SearchMode, SemanticSearch,
        SemanticStatus, Stored,
    };
    use std::sync::atomic::AtomicBool;

    use super::{Found, Mode, SemanticChange, megabytes};

    const TURN_ON: &str = "Semantic search is off; turn it on with `ca semantic on`";

    pub fn search(
        archive: &Archive,
        conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<Found> {
        search_with(
            &SemanticSearch::for_archive(archive),
            conversations,
            words,
            query,
            mode,
            limit,
            embedding,
        )
    }

    /// Searches the word index and, when semantic search is on, the semantic
    /// index too, embedding new and changed Conversations first.
    pub(super) fn search_with(
        semantic: &SemanticSearch,
        conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<Found> {
        let meaning_on = semantic.is_on();
        if mode == Mode::Meaning && !meaning_on {
            bail!(TURN_ON);
        }
        let mode = match mode {
            Mode::Both => SearchMode::Both,
            Mode::Words => SearchMode::Words,
            Mode::Meaning => SearchMode::Meaning,
        };
        let uses_meaning =
            meaning_on && mode != SearchMode::Words && !hybrid::wants_exact_words(query);
        let mut loaded = if uses_meaning {
            let index = semantic.open_index()?;
            let mut embedder = semantic.load_embedder()?;
            index.sync(
                conversations,
                embedder.as_mut(),
                embedding,
                &AtomicBool::new(false),
            )?;
            Some((index, embedder))
        } else {
            None
        };
        let meaning = loaded.as_mut().map(|(index, embedder)| Meaning {
            index,
            embedder: embedder.as_mut(),
        });
        Ok(Found {
            hits: hybrid::search(words, meaning, query, mode, limit, None)?,
            hint: (mode != SearchMode::Words && !meaning_on).then(|| {
                "Tip: `ca semantic on` also finds conversations by meaning, in Swedish and English."
                    .to_string()
            }),
        })
    }

    pub fn semantic(
        archive: &Archive,
        conversations: &[Stored],
        change: Option<SemanticChange>,
        installing: &dyn Fn(u64, u64),
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<String> {
        semantic_with(
            &SemanticSearch::for_archive(archive),
            conversations,
            change,
            installing,
            embedding,
        )
    }

    /// Turns semantic search on, off, or rebuilds its index, then reports
    /// its state.
    pub(super) fn semantic_with(
        semantic: &SemanticSearch,
        conversations: &[Stored],
        change: Option<SemanticChange>,
        installing: &dyn Fn(u64, u64),
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<String> {
        let change = match change {
            None => None,
            Some(SemanticChange::On) => {
                let installed = semantic.install(
                    |progress| installing(progress.done, progress.total),
                    &AtomicBool::new(false),
                )?;
                let embedded = embed(semantic, conversations, embedding)?;
                Some(format!(
                    "Semantic search is on{}. {embedded}",
                    origin(installed)
                ))
            }
            Some(SemanticChange::Off) => {
                let freed = semantic.disk_bytes();
                semantic.remove()?;
                Some(format!(
                    "Semantic search is off; freed {}.",
                    megabytes(freed)
                ))
            }
            Some(SemanticChange::Rebuild) => {
                if !semantic.is_on() {
                    bail!(TURN_ON);
                }
                semantic.open_index()?.clear()?;
                Some(format!(
                    "Rebuilt. {}",
                    embed(semantic, conversations, embedding)?
                ))
            }
        };
        let mut lines: Vec<String> = change.into_iter().collect();
        lines.extend(state(semantic)?);
        Ok(lines.join("\n"))
    }

    fn origin(installed: Installed) -> &'static str {
        if installed.copied > 0 && installed.downloaded == 0 {
            " (model copied from agent-history)"
        } else {
            ""
        }
    }

    fn embed(
        semantic: &SemanticSearch,
        conversations: &[Stored],
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<String> {
        let index = semantic.open_index()?;
        let synced = index.sync(
            conversations,
            semantic.load_embedder()?.as_mut(),
            embedding,
            &AtomicBool::new(false),
        )?;
        Ok(match synced {
            Some(_) => format!("Embedded {} conversations.", index.stats()?.conversations),
            None => "Another chat-archive window is embedding conversations; they become \
                     searchable as it goes."
                .to_string(),
        })
    }

    fn state(semantic: &SemanticSearch) -> Result<Vec<String>> {
        Ok(match semantic.status() {
            SemanticStatus::On => {
                let stats = if semantic.index_path().exists() {
                    semantic.open_index()?.stats()?
                } else {
                    Default::default()
                };
                vec![
                    format!(
                        "State: on ({}, {} on disk)",
                        model::MODEL_ID,
                        megabytes(semantic.disk_bytes())
                    ),
                    format!(
                        "Embedded: {} conversations, {} passages",
                        stats.conversations, stats.passages
                    ),
                ]
            }
            SemanticStatus::Off if semantic.model_copy_available() => vec![
                "State: off".to_string(),
                "`ca semantic on` copies agent-history's model (no download) and embeds every \
                 conversation on this computer; nothing is sent anywhere."
                    .to_string(),
            ],
            SemanticStatus::Off => vec![
                "State: off".to_string(),
                format!(
                    "`ca semantic on` downloads the model ({}, once) and embeds every \
                     conversation on this computer; nothing is sent anywhere.",
                    megabytes(SemanticSearch::download_bytes())
                ),
            ],
        })
    }
}

/// Semantic search where this build has no embedding runtime: word search
/// only.
#[cfg(not(any(
    all(target_os = "macos", target_arch = "aarch64"),
    all(
        target_os = "linux",
        target_env = "gnu",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
mod meaning {
    use anyhow::{Result, bail};
    use chat_archive_lib::{Archive, IndexProgress, SearchIndex, Stored};

    use super::{Found, Mode, SemanticChange};

    const UNAVAILABLE: &str = "Semantic search isn't available in this build of chat-archive";

    pub fn search(
        _archive: &Archive,
        _conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        _embedding: &dyn Fn(IndexProgress),
    ) -> Result<Found> {
        if mode == Mode::Meaning {
            bail!(UNAVAILABLE);
        }
        Ok(Found {
            hits: words.search(query, limit)?,
            hint: None,
        })
    }

    pub fn semantic(
        _archive: &Archive,
        _conversations: &[Stored],
        change: Option<SemanticChange>,
        _installing: &dyn Fn(u64, u64),
        _embedding: &dyn Fn(IndexProgress),
    ) -> Result<String> {
        match change {
            None => Ok(format!("{UNAVAILABLE}.")),
            Some(_) => bail!(UNAVAILABLE),
        }
    }
}

/// The Archive folder chosen in the desktop app (`~/.config/chat-archive/config.json`).
fn configured_archive() -> Option<PathBuf> {
    let file = dirs::home_dir()?.join(".config/chat-archive/config.json");
    let config: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    config.get("archive")?.as_str().map(PathBuf::from)
}

fn print_counts(label: &str, counts: &Counts) {
    if counts.total() == 0 {
        return;
    }
    let mut parts = vec![format!("{} added", counts.added)];
    if counts.updated > 0 {
        parts.push(format!(
            "{} updated ({} renamed)",
            counts.updated, counts.renamed
        ));
    }
    if counts.unchanged > 0 {
        parts.push(format!("{} unchanged", counts.unchanged));
    }
    if counts.kept_newer > 0 {
        parts.push(format!(
            "{} older than the archived copy, kept as is",
            counts.kept_newer
        ));
    }
    println!("  {label}: {}", parts.join(", "));
}

#[cfg(all(
    test,
    any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(
            target_os = "linux",
            target_env = "gnu",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )
))]
mod tests {
    use chat_archive_lib::SemanticSearch;
    use std::fs;

    use super::meaning::{search_with, semantic_with};
    use super::*;

    const CONVERSATIONS: &str = r#"[
      {"uuid": "0198dba5-2091-733d-ae05-33a6f4c70001", "name": "Gotland trip",
       "created_at": "2025-03-14T08:12:03Z", "updated_at": "2025-03-14T08:12:03Z",
       "chat_messages": [
         {"uuid": "a1", "sender": "human", "created_at": "2025-03-14T08:12:03Z", "text": "",
          "content": [{"type": "text", "text": "Which ferry goes from Nynäshamn to Visby?"}],
          "attachments": [], "files": []},
         {"uuid": "a2", "sender": "assistant", "created_at": "2025-03-14T08:12:04Z", "text": "",
          "content": [{"type": "text", "text": "Destination Gotland runs the ferry from Nynäshamn to Visby."}],
          "attachments": [], "files": []}]},
      {"uuid": "0198dba5-2091-733d-ae05-33a6f4c70002", "name": "Kanelbullar",
       "created_at": "2025-03-13T08:12:03Z", "updated_at": "2025-03-13T08:12:03Z",
       "chat_messages": [
         {"uuid": "b1", "sender": "human", "created_at": "2025-03-13T08:12:03Z", "text": "",
          "content": [{"type": "text", "text": "How do I bake cinnamon buns with cardamom for the ferry?"}],
          "attachments": [], "files": []},
         {"uuid": "b2", "sender": "assistant", "created_at": "2025-03-13T08:12:04Z", "text": "",
          "content": [{"type": "text", "text": "Knead butter, sugar and cardamom into the dough and bake at 225 degrees."}],
          "attachments": [], "files": []}]},
      {"uuid": "0198dba5-2091-733d-ae05-33a6f4c70003", "name": "Tomatoes",
       "created_at": "2025-03-12T08:12:03Z", "updated_at": "2025-03-12T08:12:03Z",
       "chat_messages": [
         {"uuid": "c1", "sender": "human", "created_at": "2025-03-12T08:12:03Z", "text": "",
          "content": [{"type": "text", "text": "When should I plant tomatoes in Stockholm?"}],
          "attachments": [], "files": []}]}
    ]"#;

    struct Fixture {
        temp: tempfile::TempDir,
        conversations: Vec<Stored>,
        words: SearchIndex,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let export = temp.path().join("export");
        fs::create_dir_all(&export).unwrap();
        fs::write(export.join("conversations.json"), CONVERSATIONS).unwrap();
        let mut archive = Archive::create(&temp.path().join("archive")).unwrap();
        import(&mut archive, &[export], chrono::Utc::now()).unwrap();
        let conversations = archive.conversations().unwrap();
        let words = SearchIndex::open(&temp.path().join("search.sqlite")).unwrap();
        words.sync(&conversations, |_| {}).unwrap();
        Fixture {
            temp,
            conversations,
            words,
        }
    }

    impl Fixture {
        fn on(&self) -> SemanticSearch {
            SemanticSearch::with_stand_in_model(&self.temp.path().join("local"))
        }

        fn off(&self) -> SemanticSearch {
            SemanticSearch::new(
                &self.temp.path().join("local"),
                &self.temp.path().join("model"),
            )
        }

        fn search(&self, semantic: &SemanticSearch, query: &str, mode: Mode) -> Result<Found> {
            search_with(
                semantic,
                &self.conversations,
                &self.words,
                query,
                mode,
                20,
                &|_| {},
            )
        }

        fn change(&self, semantic: &SemanticSearch, change: Option<SemanticChange>) -> String {
            semantic_with(semantic, &self.conversations, change, &|_, _| {}, &|_| {}).unwrap()
        }
    }

    fn found_by(found: &Found) -> Vec<FoundBy> {
        found.hits.iter().map(|hit| hit.found_by).collect()
    }

    #[test]
    fn with_semantic_search_on_results_merge_words_and_meaning() {
        let fixture = fixture();
        let semantic = fixture.on();

        let both = fixture
            .search(&semantic, "Nynäshamn ferry", Mode::Both)
            .unwrap();
        assert_eq!(both.hits[0].found_by, FoundBy::Both, "{:?}", both.hits);
        assert!(both.hint.is_none());
        assert!(semantic.index_path().exists());

        let exact = fixture.search(&semantic, "ferry", Mode::Words).unwrap();
        assert!(!exact.hits.is_empty());
        assert!(found_by(&exact).iter().all(|by| *by == FoundBy::Words));

        let quoted = fixture.search(&semantic, "\"ferry\"", Mode::Both).unwrap();
        assert_eq!(found_by(&quoted), found_by(&exact));

        let by_meaning = fixture.search(&semantic, "ferry", Mode::Meaning).unwrap();
        assert!(!by_meaning.hits.is_empty());
        assert!(
            found_by(&by_meaning)
                .iter()
                .all(|by| *by == FoundBy::Meaning)
        );
    }

    #[test]
    fn meaning_search_needs_semantic_search_on_and_the_off_state_hints_at_it() {
        let fixture = fixture();
        let semantic = fixture.off();

        let refused = fixture.search(&semantic, "ferry", Mode::Meaning);
        assert!(
            refused
                .err()
                .unwrap()
                .to_string()
                .contains("ca semantic on")
        );

        let words = fixture.search(&semantic, "ferry", Mode::Both).unwrap();
        assert_eq!(words.hits.len(), 2);
        assert!(found_by(&words).iter().all(|by| *by == FoundBy::Words));
        assert!(words.hint.unwrap().contains("ca semantic on"));
        assert!(!semantic.index_path().exists());
    }

    #[test]
    fn on_embeds_every_conversation_and_off_deletes_the_index() {
        let fixture = fixture();
        let semantic = fixture.on();

        let on = fixture.change(&semantic, Some(SemanticChange::On));
        assert!(
            on.starts_with("Semantic search is on. Embedded 3 conversations."),
            "{on}"
        );
        assert!(on.contains("State: on"));

        let rebuilt = fixture.change(&semantic, Some(SemanticChange::Rebuild));
        assert!(
            rebuilt.starts_with("Rebuilt. Embedded 3 conversations."),
            "{rebuilt}"
        );

        let off = fixture.change(&semantic, Some(SemanticChange::Off));
        assert!(off.starts_with("Semantic search is off; freed"), "{off}");
        assert!(!semantic.index_path().exists());
    }

    #[test]
    fn bare_semantic_reports_off_and_the_download_size() {
        let fixture = fixture();
        let semantic = fixture.off();

        let state = fixture.change(&semantic, None);

        assert!(state.starts_with("State: off"), "{state}");
        assert!(state.contains("135 MB"), "{state}");
        assert!(
            semantic_with(
                &semantic,
                &fixture.conversations,
                Some(SemanticChange::Rebuild),
                &|_, _| {},
                &|_| {}
            )
            .is_err()
        );
    }
}
