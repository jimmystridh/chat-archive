//! Choosing Conversations: by reference (full id, short id or folder) and by
//! filters shared between commands.

use anyhow::{Result, bail};
use chat_archive_lib::{Archive, LabelBook, Source, Stored, label_name, short_id};
use chrono::NaiveDate;
use clap::{Args, ValueEnum};
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SourceArg {
    Claude,
    #[value(name = "chatgpt")]
    ChatGpt,
    Gemini,
}

impl From<SourceArg> for Source {
    fn from(source: SourceArg) -> Self {
        match source {
            SourceArg::Claude => Source::Claude,
            SourceArg::ChatGpt => Source::ChatGpt,
            SourceArg::Gemini => Source::Gemini,
        }
    }
}

#[derive(Debug, Clone, Default, Args)]
pub struct Filter {
    /// Only this Source.
    #[arg(long, value_enum)]
    pub source: Option<SourceArg>,
    /// Only Conversations with this Label (repeat to require several).
    #[arg(long = "label", short = 'l')]
    pub labels: Vec<String>,
    /// Only starred Conversations.
    #[arg(long)]
    pub starred: bool,
    /// Only Conversations started on or after this date (YYYY-MM-DD).
    #[arg(long)]
    pub since: Option<NaiveDate>,
    /// Only Conversations started on or before this date (YYYY-MM-DD).
    #[arg(long)]
    pub until: Option<NaiveDate>,
    /// Only Conversations whose title contains this text, in any case.
    #[arg(long)]
    pub title: Option<String>,
}

/// Stars and Labels as read once, for filtering and showing.
pub struct Marks {
    pub starred: HashSet<(Source, String)>,
    pub labels: LabelBook,
}

impl Marks {
    pub fn read(archive: &Archive) -> Self {
        Marks {
            starred: archive.stars().read(),
            labels: archive.labels().read(),
        }
    }

    pub fn is_starred(&self, stored: &Stored) -> bool {
        self.starred
            .contains(&(stored.meta.source, stored.meta.id.clone()))
    }

    pub fn label_names(&self, stored: &Stored) -> Vec<String> {
        self.labels
            .of(stored.meta.source, &stored.meta.id)
            .into_iter()
            .map(|label| label.name.clone())
            .collect()
    }
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.source.is_none()
            && self.labels.is_empty()
            && !self.starred
            && self.since.is_none()
            && self.until.is_none()
            && self.title.is_none()
    }

    pub fn accepts(&self, stored: &Stored, marks: &Marks) -> bool {
        let meta = &stored.meta;
        let date = meta.created_at.date_naive();
        let title = self.title.as_deref().map(str::to_lowercase);
        self.source
            .is_none_or(|source| meta.source == source.into())
            && (!self.starred || marks.is_starred(stored))
            && self.since.is_none_or(|since| date >= since)
            && self.until.is_none_or(|until| date <= until)
            && title.is_none_or(|title| meta.title.to_lowercase().contains(&title))
            && self.labels.iter().all(|label| {
                label_name(label).is_some_and(|name| marks.labels.has(meta.source, &meta.id, &name))
            })
    }

    /// Fails on a Label nobody has, which is almost always a typo.
    pub fn check_labels(&self, marks: &Marks) -> Result<()> {
        for label in &self.labels {
            let known = label_name(label).and_then(|name| marks.labels.label(&name).cloned());
            if known.is_none() {
                let names: Vec<&str> = marks
                    .labels
                    .labels()
                    .iter()
                    .map(|l| l.name.as_str())
                    .collect();
                bail!(
                    "no label “{label}”; the labels are: {}",
                    if names.is_empty() {
                        "(none yet)".to_string()
                    } else {
                        names.join(", ")
                    }
                );
            }
        }
        Ok(())
    }
}

/// Finds Conversations by full id, short id (the 8 characters after `·` in
/// folder names and at the start of `ca list` lines) or folder path.
pub struct Resolver<'a> {
    conversations: &'a [Stored],
    by_id: HashMap<&'a str, Vec<usize>>,
    by_short: HashMap<String, Vec<usize>>,
}

impl<'a> Resolver<'a> {
    pub fn new(conversations: &'a [Stored]) -> Self {
        let mut by_id: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_short: HashMap<String, Vec<usize>> = HashMap::new();
        for (at, stored) in conversations.iter().enumerate() {
            by_id.entry(stored.meta.id.as_str()).or_default().push(at);
            by_short
                .entry(short_id(&stored.meta.id))
                .or_default()
                .push(at);
        }
        Resolver {
            conversations,
            by_id,
            by_short,
        }
    }

    pub fn resolve(&self, reference: &str) -> Result<&'a Stored> {
        let reference = reference.trim();
        let found: Vec<usize> = if let Some(at) = self.folder(reference) {
            vec![at]
        } else if let Some(found) = self.by_id.get(reference) {
            found.clone()
        } else {
            self.by_short
                .get(&reference.to_ascii_lowercase())
                .cloned()
                .unwrap_or_default()
        };
        match found.as_slice() {
            [at] => Ok(&self.conversations[*at]),
            [] => bail!(
                "no conversation “{reference}”: give an id, a short id from `ca list`, or a folder"
            ),
            several => {
                let candidates: Vec<String> = several
                    .iter()
                    .map(|at| {
                        let meta = &self.conversations[*at].meta;
                        format!("  {} ({}) {}", meta.id, meta.source, meta.title)
                    })
                    .collect();
                bail!(
                    "“{reference}” matches several conversations; use the full id:\n{}",
                    candidates.join("\n")
                )
            }
        }
    }

    /// Every reference given, in order and without repeats; `-` reads more
    /// from stdin, one per line, using each line's first word, so the output
    /// of `ca list`, `ca search` and `ca themes` can be piped in.
    pub fn resolve_all(&self, references: &[String]) -> Result<Vec<&'a Stored>> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for reference in expand_stdin(references)? {
            let stored = self.resolve(&reference)?;
            if seen.insert((stored.meta.source, stored.meta.id.as_str())) {
                found.push(stored);
            }
        }
        Ok(found)
    }

    fn folder(&self, reference: &str) -> Option<usize> {
        let path = Path::new(reference);
        if !path.exists() {
            return None;
        }
        let path = std::fs::canonicalize(path).ok()?;
        let dir = if path.is_file() {
            path.parent()?
        } else {
            &path
        };
        self.conversations.iter().position(|stored| {
            std::fs::canonicalize(&stored.dir).is_ok_and(|stored_dir| stored_dir == dir)
        })
    }
}

fn expand_stdin(references: &[String]) -> Result<Vec<String>> {
    let mut expanded = Vec::new();
    for reference in references {
        if reference == "-" {
            expanded.extend(first_words(std::io::stdin().lock())?);
        } else {
            expanded.push(reference.clone());
        }
    }
    Ok(expanded)
}

/// The first word of each line that starts with one; indented lines
/// (snippets) and `#` lines (headings) carry no reference.
fn first_words(reader: impl BufRead) -> Result<Vec<String>> {
    let mut words = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if line.starts_with(char::is_whitespace) || line.starts_with('#') {
            continue;
        }
        if let Some(first) = line.split_whitespace().next() {
            words.push(first.to_string());
        }
    }
    Ok(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn piped_lines_give_their_first_word_unless_indented_or_a_heading() {
        let piped = "# Theme 1 · 2 conversations\n1a2b3c4d  2025-03-05  ChatGPT  Gotland\n    a snippet\n\n9f8e7d6c  2024-01-01  Claude.ai  Bread\n";

        let words = first_words(piped.as_bytes()).unwrap();

        assert_eq!(words, ["1a2b3c4d", "9f8e7d6c"]);
    }
}
