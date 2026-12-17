mod corpus;
mod output;
mod select;

use anyhow::{Context, Result, bail};
use chat_archive_lib::{
    Archive, Counts, FoundBy, IndexProgress, Kind, Role, SearchHit, SearchIndex, Source, Stored,
    import, label_name, load_thread, rerender, short_id,
};
use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use output::{DateKind, Format, print_json};
use select::{Filter, Marks, Resolver};

#[derive(Parser)]
#[command(
    name = "ca",
    version,
    about = "Keep an archive of your AI chat conversations",
    after_help = "Conversations are named by the short id that starts each line of `ca list`, \
                  `ca search` and `ca themes`, by full id, or by folder. Commands that take \
                  several accept `-` to read them from stdin, so listings can be piped in."
)]
struct Cli {
    /// The Archive folder.
    /// Defaults to $CHAT_ARCHIVE, then the folder chosen in the desktop app.
    #[arg(long, short, global = true, env = "CHAT_ARCHIVE")]
    archive: Option<PathBuf>,
    /// Lines for people, or JSON for scripts and agents.
    #[arg(long, short = 'f', global = true, value_enum, default_value_t = Format::Text)]
    format: Format,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Import an Export: a folder of zips, a zip, a conversations.json, or a Google Takeout of Gemini activity. Creates the Archive if needed.
    Import {
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Give every Conversation in the Export this Label (repeatable).
        #[arg(long = "label", short = 'l')]
        labels: Vec<String>,
    },
    /// List Conversations, most recent first.
    List {
        #[command(flatten)]
        filter: Filter,
        /// Which date to sort by and show.
        #[arg(long, value_enum, default_value_t = DateKind::Updated)]
        by: DateKind,
        /// Oldest first.
        #[arg(long)]
        reverse: bool,
        /// At most this many; 0 lists all.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Print a Conversation: its Readable copy, or its messages as JSON.
    Show {
        conversation: String,
        /// Only the user's own messages.
        #[arg(long)]
        user_only: bool,
    },
    /// Star Conversations.
    Star {
        #[arg(required = true)]
        conversations: Vec<String>,
    },
    /// Remove the star from Conversations.
    Unstar {
        #[arg(required = true)]
        conversations: Vec<String>,
    },
    /// Give Conversations a Label, creating the Label if needed.
    Label {
        label: String,
        #[arg(required = true)]
        conversations: Vec<String>,
    },
    /// Take a Label away from Conversations.
    Unlabel {
        label: String,
        #[arg(required = true)]
        conversations: Vec<String>,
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
        #[command(flatten)]
        filter: Filter,
    },
    /// Conversations closest in meaning to one (needs `ca semantic on`).
    Similar {
        conversation: String,
        #[arg(long, default_value_t = 10)]
        limit: usize,
    },
    /// Group Conversations into Themes by meaning, largest first (needs `ca semantic on`).
    /// The same Conversations and --count give the same Themes.
    Themes {
        #[command(flatten)]
        filter: Filter,
        /// How many Themes; by default about one per hundred Conversations.
        #[arg(long)]
        count: Option<usize>,
        /// Conversations shown per Theme, closest to its centre first; 0 shows all.
        #[arg(long, default_value_t = 8)]
        examples: usize,
        /// Only this Theme, with every Conversation in it.
        #[arg(long)]
        theme: Option<usize>,
    },
    /// Write Conversations, oldest first, as plain-text batches sized for one
    /// agent each, plus an index.json; for analysing a whole history.
    Corpus {
        /// Only these Conversations (`-` reads them from stdin); otherwise every one the filters let through.
        conversations: Vec<String>,
        #[command(flatten)]
        filter: Filter,
        /// The folder to write into; an earlier corpus there is replaced.
        #[arg(long, short = 'o')]
        out: PathBuf,
        /// Only the user's own messages: what they asked and thought, at a fraction of the size.
        #[arg(long)]
        user_only: bool,
        /// Characters per batch (about four per token).
        #[arg(long, default_value_t = 150_000)]
        batch_chars: usize,
        /// Longer messages are cut to this many characters.
        #[arg(long, default_value_t = 2_000)]
        message_chars: usize,
    },
    /// Semantic search: show its state, or turn it on, off, or rebuild it.
    Semantic {
        #[command(subcommand)]
        change: Option<SemanticChange>,
    },
    /// Show what the Archive holds.
    Stats {
        /// Count Conversations per month or year instead.
        #[arg(long, value_enum)]
        by: Option<Period>,
    },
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Period {
    Month,
    Year,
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

/// Accepts the Conversations a command may return, by Source and id.
type Keep<'a> = &'a dyn Fn(Source, &str) -> bool;

/// A Conversation in a result, with how well it matched.
type Scored = (Source, String, f32);

fn main() -> Result<()> {
    let cli = Cli::parse();
    let root = cli.archive.or_else(configured_archive).context(
        "no archive given: pass --archive <folder>, set CHAT_ARCHIVE, or choose one in the desktop app",
    )?;
    let format = cli.format;
    match cli.command {
        Command::Import { paths, labels } => import_export(&root, &paths, &labels),
        Command::List {
            filter,
            by,
            reverse,
            limit,
        } => list(&root, format, &filter, by, reverse, limit),
        Command::Show {
            conversation,
            user_only,
        } => show(&root, format, &conversation, user_only),
        Command::Star { conversations } => star(&root, &conversations, true),
        Command::Unstar { conversations } => star(&root, &conversations, false),
        Command::Label {
            label,
            conversations,
        } => set_label(&root, &label, &conversations, true),
        Command::Unlabel {
            label,
            conversations,
        } => set_label(&root, &label, &conversations, false),
        Command::Labels => labels(&root, format),
        Command::Search {
            query,
            exact,
            meaning,
            limit,
            filter,
        } => {
            let mode = match (exact, meaning) {
                (true, _) => Mode::Words,
                (_, true) => Mode::Meaning,
                _ => Mode::Both,
            };
            search(&root, format, &query.join(" "), mode, limit, &filter)
        }
        Command::Similar {
            conversation,
            limit,
        } => similar(&root, format, &conversation, limit),
        Command::Themes {
            filter,
            count,
            examples,
            theme,
        } => print_themes(&root, format, &filter, count, examples, theme),
        Command::Corpus {
            conversations,
            filter,
            out,
            user_only,
            batch_chars,
            message_chars,
        } => write_corpus(
            &root,
            format,
            &conversations,
            &filter,
            &out,
            corpus::Shape {
                user_only,
                batch_chars,
                message_chars,
            },
        ),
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
            Ok(())
        }
        Command::Stats { by } => stats(&root, format, by),
        Command::Render => {
            let archive = Archive::open(&root)?;
            println!("Regenerated {} readable copies.", rerender(&archive)?);
            Ok(())
        }
    }
}

/// The Archive with its Conversations, Stars and Labels, read once.
struct Opened {
    archive: Archive,
    conversations: Vec<Stored>,
    marks: Marks,
}

impl Opened {
    fn new(root: &Path) -> Result<Self> {
        let archive = Archive::open(root)?;
        let conversations = archive.conversations()?;
        let marks = Marks::read(&archive);
        Ok(Opened {
            archive,
            conversations,
            marks,
        })
    }

    fn by_key(&self) -> HashMap<(Source, &str), &Stored> {
        self.conversations
            .iter()
            .map(|stored| ((stored.meta.source, stored.meta.id.as_str()), stored))
            .collect()
    }

    /// The Conversations `filter` lets through, as keys.
    fn accepted(&self, filter: &Filter) -> Result<HashSet<(Source, String)>> {
        filter.check_labels(&self.marks)?;
        Ok(self
            .conversations
            .iter()
            .filter(|stored| filter.accepts(stored, &self.marks))
            .map(|stored| (stored.meta.source, stored.meta.id.clone()))
            .collect())
    }
}

fn import_export(root: &Path, paths: &[PathBuf], labels: &[String]) -> Result<()> {
    let mut archive = Archive::create(root)?;
    let report = import(&mut archive, paths, chrono::Utc::now())?;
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
    for label in labels {
        let added = archive
            .labels()
            .add_to_all(&report.conversation_ids, label)?;
        println!("  Labelled {added} conversations “{label}”.");
    }
    Ok(())
}

fn list(
    root: &Path,
    format: Format,
    filter: &Filter,
    by: DateKind,
    reverse: bool,
    limit: usize,
) -> Result<()> {
    let opened = Opened::new(root)?;
    filter.check_labels(&opened.marks)?;
    let mut chosen: Vec<&Stored> = opened
        .conversations
        .iter()
        .filter(|stored| filter.accepts(stored, &opened.marks))
        .collect();
    chosen.sort_by_key(|stored| {
        std::cmp::Reverse(match by {
            DateKind::Created => stored.meta.created_at,
            DateKind::Updated => stored.meta.updated_at,
        })
    });
    if reverse {
        chosen.reverse();
    }
    let total = chosen.len();
    if limit > 0 {
        chosen.truncate(limit);
    }
    match format {
        Format::Json => print_json(&Value::Array(
            chosen
                .iter()
                .map(|stored| output::conversation(stored, &opened.marks))
                .collect(),
        )),
        Format::Text => {
            for stored in &chosen {
                println!("{}", output::line(stored, &opened.marks, by));
            }
            if total == 0 {
                eprintln!("No conversations match.");
            } else if chosen.len() < total {
                eprintln!("Showing {} of {total}; --limit 0 lists all.", chosen.len());
            }
        }
    }
    Ok(())
}

fn show(root: &Path, format: Format, reference: &str, user_only: bool) -> Result<()> {
    let opened = Opened::new(root)?;
    let stored = Resolver::new(&opened.conversations).resolve(reference)?;
    if format == Format::Text && !user_only {
        let readable = stored.readable_path();
        print!(
            "{}",
            std::fs::read_to_string(&readable)
                .with_context(|| format!("reading {}", readable.display()))?
        );
        return Ok(());
    }
    let (_, thread) = load_thread(stored)?;
    let messages = thread.messages.iter().filter(|message| {
        (!user_only || message.role == Role::User) && !message.text().trim().is_empty()
    });
    match format {
        Format::Text => {
            println!("# {}\n", stored.meta.title);
            for message in messages {
                let at = message
                    .at
                    .map(|at| format!(" · {}", at.format("%Y-%m-%d %H:%M")))
                    .unwrap_or_default();
                println!(
                    "## {}{at}\n\n{}\n",
                    message.role.speaker(stored.meta.source),
                    message.text().trim()
                );
            }
        }
        Format::Json => {
            let mut value = output::conversation(stored, &opened.marks);
            value["summary"] = json!(thread.summary);
            value["messages"] = messages
                .map(|message| {
                    json!({
                        "role": match message.role {
                            Role::User => "user",
                            Role::Assistant => "assistant",
                        },
                        "at": message.at,
                        "model": message.model,
                        "text": message.text().trim(),
                    })
                })
                .collect();
            print_json(&value);
        }
    }
    Ok(())
}

fn star(root: &Path, references: &[String], starred: bool) -> Result<()> {
    let opened = Opened::new(root)?;
    let chosen = Resolver::new(&opened.conversations).resolve_all(references)?;
    let stars = opened.archive.stars();
    let mut changed = 0;
    for stored in &chosen {
        if opened.marks.is_starred(stored) != starred {
            stars.set(stored.meta.source, &stored.meta.id, starred)?;
            changed += 1;
        }
    }
    let verb = if starred { "Starred" } else { "Unstarred" };
    println!(
        "{verb} {changed} conversation{}{}.",
        plural(changed),
        unchanged_note(chosen.len() - changed)
    );
    Ok(())
}

fn set_label(root: &Path, label: &str, references: &[String], labelled: bool) -> Result<()> {
    let name = label_name(label).context("a label needs a name")?;
    let opened = Opened::new(root)?;
    let chosen = Resolver::new(&opened.conversations).resolve_all(references)?;
    let labels = opened.archive.labels();
    let changed = if labelled {
        let keys: Vec<(Source, String)> = chosen
            .iter()
            .map(|stored| (stored.meta.source, stored.meta.id.clone()))
            .collect();
        labels.add_to_all(&keys, &name)?
    } else {
        let mut removed = 0;
        for stored in &chosen {
            if opened
                .marks
                .labels
                .has(stored.meta.source, &stored.meta.id, &name)
            {
                labels.set(stored.meta.source, &stored.meta.id, &name, false)?;
                removed += 1;
            }
        }
        removed
    };
    let verb = if labelled {
        "Labelled"
    } else {
        "Took the label from"
    };
    println!(
        "{verb} {changed} conversation{} “{name}”{}.",
        plural(changed),
        unchanged_note(chosen.len() - changed)
    );
    Ok(())
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn unchanged_note(unchanged: usize) -> String {
    if unchanged == 0 {
        String::new()
    } else {
        format!(" ({unchanged} already were)")
    }
}

fn labels(root: &Path, format: Format) -> Result<()> {
    let archive = Archive::open(root)?;
    let book = archive.labels().read();
    match format {
        Format::Json => print_json(&Value::Array(
            book.labels()
                .iter()
                .map(|label| {
                    json!({
                        "name": label.name,
                        "color": label.color.name(),
                        "conversations": book.count(&label.name),
                    })
                })
                .collect(),
        )),
        Format::Text => {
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
    }
    Ok(())
}

fn search(
    root: &Path,
    format: Format,
    query: &str,
    mode: Mode,
    limit: usize,
    filter: &Filter,
) -> Result<()> {
    let opened = Opened::new(root)?;
    let accepted = (!filter.is_empty())
        .then(|| opened.accepted(filter))
        .transpose()?;
    let keep_accepted = |source: Source, id: &str| {
        accepted
            .as_ref()
            .is_some_and(|keys| keys.contains(&(source, id.to_string())))
    };
    let keep: Option<Keep<'_>> = accepted.is_some().then_some(&keep_accepted as Keep<'_>);
    let index = SearchIndex::open_for(&opened.archive)?;
    let line = ProgressLine::default();
    index.sync(&opened.conversations, |progress| {
        line.show("Indexing", progress)
    })?;
    let found = meaning::search(
        &opened.archive,
        &opened.conversations,
        &index,
        query,
        mode,
        limit,
        keep,
        &|progress| line.show("Embedding conversations", progress),
    )?;
    line.finish();
    print_hits(&opened, format, &found.hits);
    if let Some(hint) = found.hint {
        eprintln!("{hint}");
    }
    Ok(())
}

fn print_hits(opened: &Opened, format: Format, hits: &[SearchHit]) {
    let by_key = opened.by_key();
    let found: Vec<(&Stored, &SearchHit)> = hits
        .iter()
        .filter_map(|hit| {
            by_key
                .get(&(hit.source, hit.id.as_str()))
                .map(|stored| (*stored, hit))
        })
        .collect();
    let found_by = |hit: &SearchHit| match hit.found_by {
        FoundBy::Words => "words",
        FoundBy::Meaning => "meaning",
        FoundBy::Both => "both",
    };
    match format {
        Format::Json => print_json(&Value::Array(
            found
                .iter()
                .map(|(stored, hit)| {
                    let mut value = output::conversation(stored, &opened.marks);
                    value["found_by"] = json!(found_by(hit));
                    value["snippet"] = json!(hit.snippet);
                    value
                })
                .collect(),
        )),
        Format::Text => {
            if found.is_empty() {
                eprintln!("No matches.");
            }
            for (stored, hit) in found {
                let suffix = match hit.found_by {
                    FoundBy::Words => "",
                    FoundBy::Meaning => "  · by meaning",
                    FoundBy::Both => "  · words and meaning",
                };
                println!(
                    "{}{suffix}",
                    output::line(stored, &opened.marks, DateKind::Created)
                );
                println!("    {}", hit.snippet.replace('\n', " "));
            }
        }
    }
}

fn similar(root: &Path, format: Format, reference: &str, limit: usize) -> Result<()> {
    let opened = Opened::new(root)?;
    let target = Resolver::new(&opened.conversations).resolve(reference)?;
    let line = ProgressLine::default();
    let found = meaning::similar(
        &opened.archive,
        &opened.conversations,
        target,
        limit,
        &|progress| line.show("Embedding conversations", progress),
    )?;
    line.finish();
    print_scored(&opened, format, &found);
    Ok(())
}

fn print_scored(opened: &Opened, format: Format, scored: &[Scored]) {
    let by_key = opened.by_key();
    let found = scored.iter().filter_map(|(source, id, closeness)| {
        by_key
            .get(&(*source, id.as_str()))
            .map(|stored| (*stored, *closeness))
    });
    match format {
        Format::Json => print_json(&Value::Array(
            found
                .map(|(stored, closeness)| {
                    let mut value = output::conversation(stored, &opened.marks);
                    value["closeness"] = json!(rounded(closeness));
                    value
                })
                .collect(),
        )),
        Format::Text => {
            for (stored, closeness) in found {
                println!(
                    "{}  · {:.2}",
                    output::line(stored, &opened.marks, DateKind::Created),
                    closeness
                );
            }
        }
    }
}

fn rounded(value: f32) -> f64 {
    (value as f64 * 1000.0).round() / 1000.0
}

fn print_themes(
    root: &Path,
    format: Format,
    filter: &Filter,
    count: Option<usize>,
    examples: usize,
    only: Option<usize>,
) -> Result<()> {
    let opened = Opened::new(root)?;
    let accepted = opened.accepted(filter)?;
    let line = ProgressLine::default();
    let found = meaning::themes(
        &opened.archive,
        &opened.conversations,
        &|source, id| accepted.contains(&(source, id.to_string())),
        count,
        &|progress| line.show("Embedding conversations", progress),
    )?;
    line.finish();
    if let Some(only) = only
        && (only == 0 || only > found.len())
    {
        bail!(
            "there are {} themes; --theme takes 1 to {}",
            found.len(),
            found.len()
        );
    }
    let by_key = opened.by_key();
    let total: usize = found.iter().map(Vec::len).sum();
    let mut json_themes = Vec::new();
    for (at, theme) in found.iter().enumerate() {
        let number = at + 1;
        if only.is_some_and(|only| only != number) {
            continue;
        }
        let members: Vec<(&Stored, f32)> = theme
            .iter()
            .filter_map(|(source, id, closeness)| {
                by_key
                    .get(&(*source, id.as_str()))
                    .map(|stored| (*stored, *closeness))
            })
            .collect();
        if members.is_empty() {
            continue;
        }
        let first = members
            .iter()
            .map(|(s, _)| s.meta.created_at)
            .min()
            .expect("members");
        let last = members
            .iter()
            .map(|(s, _)| s.meta.created_at)
            .max()
            .expect("members");
        let mut sources: BTreeMap<Source, usize> = BTreeMap::new();
        for (stored, _) in &members {
            *sources.entry(stored.meta.source).or_default() += 1;
        }
        let shown = if only.is_some() || examples == 0 {
            members.len()
        } else {
            examples.min(members.len())
        };
        match format {
            Format::Json => json_themes.push(json!({
                "theme": number,
                "size": members.len(),
                "first": first,
                "last": last,
                "sources": sources.iter().map(|(source, n)| (source.dir_name(), n)).collect::<BTreeMap<_, _>>(),
                "conversations": members.iter().take(shown).map(|(stored, closeness)| json!({
                    "id": stored.meta.id,
                    "short_id": short_id(&stored.meta.id),
                    "source": stored.meta.source,
                    "title": stored.meta.title,
                    "created_at": stored.meta.created_at,
                    "closeness": rounded(*closeness),
                })).collect::<Vec<_>>(),
            })),
            Format::Text => {
                let sources: Vec<String> = sources
                    .iter()
                    .map(|(source, n)| format!("{source} {n}"))
                    .collect();
                println!(
                    "# Theme {number} · {} conversations · {} – {} · {}",
                    members.len(),
                    first.format("%Y-%m"),
                    last.format("%Y-%m"),
                    sources.join(", ")
                );
                for (stored, _) in members.iter().take(shown) {
                    println!(
                        "{}",
                        output::line(stored, &opened.marks, DateKind::Created)
                    );
                }
                if shown < members.len() {
                    println!(
                        "# … {} more: ca themes --theme {number}",
                        members.len() - shown
                    );
                }
                println!();
            }
        }
    }
    if format == Format::Json {
        print_json(&json!({
            "conversations": total,
            "themes": found.len(),
            "shown": json_themes,
        }));
    } else if found.is_empty() {
        eprintln!("No embedded conversations match.");
    }
    Ok(())
}

fn write_corpus(
    root: &Path,
    format: Format,
    references: &[String],
    filter: &Filter,
    out: &Path,
    shape: corpus::Shape,
) -> Result<()> {
    let opened = Opened::new(root)?;
    filter.check_labels(&opened.marks)?;
    let candidates: Vec<&Stored> = if references.is_empty() {
        opened.conversations.iter().collect()
    } else {
        Resolver::new(&opened.conversations).resolve_all(references)?
    };
    let chosen: Vec<&Stored> = candidates
        .into_iter()
        .filter(|stored| filter.accepts(stored, &opened.marks))
        .collect();
    if chosen.is_empty() {
        bail!("no conversations match");
    }
    let line = ProgressLine::default();
    let written = corpus::write(out, &chosen, &opened.marks, shape, &|done, total| {
        line.show("Writing", IndexProgress { done, total })
    })?;
    line.finish();
    let tokens = written.chars / 4;
    match format {
        Format::Json => print_json(&json!({
            "out": out,
            "index": out.join(corpus::INDEX_FILE),
            "batches": written.batches,
            "conversations": written.conversations,
            "chars": written.chars,
            "approx_tokens": tokens,
        })),
        Format::Text => println!(
            "Wrote {} conversations in {} batches ({} characters, about {} tokens) to {}; {} lists them.",
            written.conversations,
            written.batches,
            written.chars,
            tokens,
            out.display(),
            corpus::INDEX_FILE
        ),
    }
    Ok(())
}

fn stats(root: &Path, format: Format, by: Option<Period>) -> Result<()> {
    let archive = Archive::open(root)?;
    let conversations = archive.conversations()?;
    if let Some(period) = by {
        let mut counts: BTreeMap<String, BTreeMap<Source, usize>> = BTreeMap::new();
        for stored in &conversations {
            let key = match period {
                Period::Month => stored.meta.created_at.format("%Y-%m"),
                Period::Year => stored.meta.created_at.format("%Y"),
            }
            .to_string();
            *counts
                .entry(key)
                .or_default()
                .entry(stored.meta.source)
                .or_default() += 1;
        }
        match format {
            Format::Json => print_json(&Value::Array(
                counts
                    .iter()
                    .map(|(period, by_source)| {
                        json!({
                            "period": period,
                            "total": by_source.values().sum::<usize>(),
                            "sources": by_source.iter().map(|(s, n)| (s.dir_name(), n)).collect::<BTreeMap<_, _>>(),
                        })
                    })
                    .collect(),
            )),
            Format::Text => {
                for (period, by_source) in &counts {
                    let parts: Vec<String> = by_source
                        .iter()
                        .map(|(source, n)| format!("{source} {n}"))
                        .collect();
                    println!(
                        "{period}  {:>4}  {}",
                        by_source.values().sum::<usize>(),
                        parts.join(" · ")
                    );
                }
            }
        }
        return Ok(());
    }
    let mut groups: BTreeMap<(Source, Kind), Vec<&chat_archive_lib::Meta>> = BTreeMap::new();
    for stored in &conversations {
        groups
            .entry((stored.meta.source, stored.meta.kind))
            .or_default()
            .push(&stored.meta);
    }
    let summaries: Vec<Value> = groups
        .iter()
        .map(|((source, kind), metas)| {
            json!({
                "source": source,
                "kind": kind,
                "conversations": metas.len(),
                "messages": metas.iter().map(|m| m.message_count).sum::<usize>(),
                "first": metas.iter().map(|m| m.created_at).min(),
                "last": metas.iter().map(|m| m.updated_at).max(),
            })
        })
        .collect();
    match format {
        Format::Json => print_json(&Value::Array(summaries)),
        Format::Text => {
            if groups.is_empty() {
                println!("The archive is empty.");
            }
            for ((source, kind), metas) in &groups {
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
    use chat_archive_lib::semantic::{hybrid, model, themes as grouping};
    use chat_archive_lib::{
        Archive, IndexProgress, Installed, Meaning, SearchIndex, SearchMode, SemanticIndex,
        SemanticSearch, SemanticStatus, Stored,
    };
    use std::sync::atomic::AtomicBool;

    use super::{Found, Keep, Mode, Scored, SemanticChange, megabytes};

    const TURN_ON: &str = "Semantic search is off; turn it on with `ca semantic on`";

    #[allow(clippy::too_many_arguments)]
    pub fn search(
        archive: &Archive,
        conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        keep: Option<Keep<'_>>,
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<Found> {
        search_with(
            &SemanticSearch::for_archive(archive),
            conversations,
            words,
            query,
            mode,
            limit,
            keep,
            embedding,
        )
    }

    /// The Conversations closest in meaning to `target`, best first.
    pub fn similar(
        archive: &Archive,
        conversations: &[Stored],
        target: &Stored,
        limit: usize,
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<Vec<Scored>> {
        let index = synced(
            &SemanticSearch::for_archive(archive),
            conversations,
            embedding,
        )?;
        Ok(index
            .similar(target.meta.source, &target.meta.id, limit)?
            .into_iter()
            .map(|hit| (hit.source, hit.id, hit.score))
            .collect())
    }

    /// The Conversations `keep` accepts, grouped into Themes, largest first;
    /// each Theme's Conversations closest to its centre first.
    pub fn themes(
        archive: &Archive,
        conversations: &[Stored],
        keep: Keep<'_>,
        count: Option<usize>,
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<Vec<Vec<Scored>>> {
        let index = synced(
            &SemanticSearch::for_archive(archive),
            conversations,
            embedding,
        )?;
        let vectors: Vec<_> = index
            .conversation_vectors()?
            .into_iter()
            .filter(|vector| keep(vector.source, &vector.id))
            .collect();
        let count = count.unwrap_or_else(|| grouping::suggested_count(vectors.len()));
        Ok(grouping::themes(&vectors, count)
            .into_iter()
            .map(|theme| {
                theme
                    .members
                    .iter()
                    .map(|member| {
                        let vector = &vectors[member.index];
                        (vector.source, vector.id.clone(), member.closeness)
                    })
                    .collect()
            })
            .collect())
    }

    /// The semantic index with every Conversation embedded in its current state.
    fn synced(
        semantic: &SemanticSearch,
        conversations: &[Stored],
        embedding: &dyn Fn(IndexProgress),
    ) -> Result<SemanticIndex> {
        if !semantic.is_on() {
            bail!(TURN_ON);
        }
        let index = semantic.open_index()?;
        let done = index.sync(
            conversations,
            semantic.load_embedder()?.as_mut(),
            embedding,
            &AtomicBool::new(false),
        )?;
        if done.is_none() {
            eprintln!(
                "The desktop app is embedding conversations right now; results cover those embedded so far."
            );
        }
        Ok(index)
    }

    /// Searches the word index and, when semantic search is on, the semantic
    /// index too, embedding new and changed Conversations first.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn search_with(
        semantic: &SemanticSearch,
        conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        keep: Option<Keep<'_>>,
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
            hits: hybrid::search(words, meaning, query, mode, limit, keep)?,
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

    use super::{Found, Keep, Mode, Scored, SemanticChange};

    /// Word hits looked at when a filter narrows them afterwards.
    const FILTERED_WORD_HITS: usize = 10_000;

    const UNAVAILABLE: &str = "Semantic search isn't available in this build of chat-archive";

    #[allow(clippy::too_many_arguments)]
    pub fn search(
        _archive: &Archive,
        _conversations: &[Stored],
        words: &SearchIndex,
        query: &str,
        mode: Mode,
        limit: usize,
        keep: Option<Keep<'_>>,
        _embedding: &dyn Fn(IndexProgress),
    ) -> Result<Found> {
        if mode == Mode::Meaning {
            bail!(UNAVAILABLE);
        }
        let mut hits = words.search(query, keep.map_or(limit, |_| FILTERED_WORD_HITS))?;
        if let Some(keep) = keep {
            hits.retain(|hit| keep(hit.source, &hit.id));
        }
        hits.truncate(limit);
        Ok(Found { hits, hint: None })
    }

    pub fn similar(
        _archive: &Archive,
        _conversations: &[Stored],
        _target: &Stored,
        _limit: usize,
        _embedding: &dyn Fn(IndexProgress),
    ) -> Result<Vec<Scored>> {
        bail!(UNAVAILABLE)
    }

    pub fn themes(
        _archive: &Archive,
        _conversations: &[Stored],
        _keep: Keep<'_>,
        _count: Option<usize>,
        _embedding: &dyn Fn(IndexProgress),
    ) -> Result<Vec<Vec<Scored>>> {
        bail!(UNAVAILABLE)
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
                None,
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
