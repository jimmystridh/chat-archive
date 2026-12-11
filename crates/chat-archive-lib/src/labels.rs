//! Labels: names the user gives Conversations to find them again, any number per
//! Conversation, kept by the Archive for every Source in
//! `<Archive>/labels.json` and never written into a Source's storage. Like
//! a Star, a Label belongs to a Conversation's Source and id, so it outlives
//! renames, moves and archiving.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::json_store;
use crate::meta::Source;

pub const LABELS_FILE: &str = "labels.json";

const MAX_NAME_CHARS: usize = 40;

/// The colours a Label can have; new Labels take the next one in turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelColor {
    Orange,
    Blue,
    Green,
    Purple,
    Teal,
    Pink,
    Gray,
}

impl LabelColor {
    pub const ALL: [LabelColor; 7] = [
        LabelColor::Orange,
        LabelColor::Blue,
        LabelColor::Green,
        LabelColor::Purple,
        LabelColor::Teal,
        LabelColor::Pink,
        LabelColor::Gray,
    ];

    pub fn name(self) -> &'static str {
        match self {
            LabelColor::Orange => "orange",
            LabelColor::Blue => "blue",
            LabelColor::Green => "green",
            LabelColor::Purple => "purple",
            LabelColor::Teal => "teal",
            LabelColor::Pink => "pink",
            LabelColor::Gray => "gray",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|color| color.name() == name)
    }

    fn for_new(existing: usize) -> Self {
        Self::ALL[existing % Self::ALL.len()]
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Label {
    pub name: String,
    pub color: LabelColor,
}

/// The canonical form of a Label name: trimmed, lower case, words joined by
/// `-`; `None` when nothing is left.
pub fn label_name(text: &str) -> Option<String> {
    let name = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-")
        .to_lowercase()
        .chars()
        .take(MAX_NAME_CHARS)
        .collect::<String>();
    (!name.is_empty()).then_some(name)
}

/// Every Label and which Conversations have it, as read at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelBook {
    labels: Vec<Label>,
    conversations: HashMap<(Source, String), Vec<String>>,
}

impl LabelBook {
    /// The Labels in the order they were created.
    pub fn labels(&self) -> &[Label] {
        &self.labels
    }

    pub fn label(&self, name: &str) -> Option<&Label> {
        self.labels.iter().find(|label| label.name == name)
    }

    /// The Conversation's Labels, in the order of [`Self::labels`].
    pub fn of(&self, source: Source, id: &str) -> Vec<&Label> {
        let Some(names) = self.conversations.get(&(source, id.to_string())) else {
            return Vec::new();
        };
        self.labels
            .iter()
            .filter(|label| names.contains(&label.name))
            .collect()
    }

    pub fn has(&self, source: Source, id: &str, name: &str) -> bool {
        self.conversations
            .get(&(source, id.to_string()))
            .is_some_and(|names| names.iter().any(|n| n == name))
    }

    /// How many Conversations have the Label, archived and vanished ones included.
    pub fn count(&self, name: &str) -> usize {
        self.conversations
            .values()
            .filter(|names| names.iter().any(|n| n == name))
            .count()
    }

    /// The Conversations that have the Label.
    pub fn conversations_with<'a>(
        &'a self,
        name: &'a str,
    ) -> impl Iterator<Item = (Source, &'a str)> {
        self.conversations
            .iter()
            .filter(move |(_, names)| names.iter().any(|n| n == name))
            .map(|((source, id), _)| (*source, id.as_str()))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LabelsFile {
    #[serde(default)]
    labels: Vec<Label>,
    #[serde(default)]
    conversations: Vec<Labelled>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Labelled {
    source: Source,
    id: String,
    labels: Vec<String>,
}

impl LabelsFile {
    fn ensure(&mut self, name: &str) -> (bool, Label) {
        if let Some(label) = self.labels.iter().find(|label| label.name == name) {
            return (false, label.clone());
        }
        let label = Label {
            name: name.to_string(),
            color: LabelColor::for_new(self.labels.len()),
        };
        self.labels.push(label.clone());
        (true, label)
    }

    fn conversation(&mut self, source: Source, id: &str) -> &mut Labelled {
        let at = match self
            .conversations
            .iter()
            .position(|entry| entry.source == source && entry.id == id)
        {
            Some(at) => at,
            None => {
                self.conversations.push(Labelled {
                    source,
                    id: id.to_string(),
                    labels: Vec::new(),
                });
                self.conversations.len() - 1
            }
        };
        &mut self.conversations[at]
    }

    fn drop_unlabelled(&mut self) {
        self.conversations.retain(|entry| !entry.labels.is_empty());
    }
}

pub struct Labels {
    file: PathBuf,
}

impl Labels {
    pub fn at(file: PathBuf) -> Self {
        Self { file }
    }

    pub fn file(&self) -> &Path {
        &self.file
    }

    /// Every Label and its Conversations; an unreadable file reads as none.
    pub fn read(&self) -> LabelBook {
        let file: LabelsFile = json_store::read(&self.file);
        let names: Vec<&str> = file
            .labels
            .iter()
            .map(|label| label.name.as_str())
            .collect();
        let conversations = file
            .conversations
            .iter()
            .map(|entry| {
                let labels = entry
                    .labels
                    .iter()
                    .filter(|name| names.contains(&name.as_str()))
                    .cloned()
                    .collect();
                ((entry.source, entry.id.clone()), labels)
            })
            .collect();
        LabelBook {
            labels: file.labels,
            conversations,
        }
    }

    /// Creates the Label (or finds it, if it exists) without giving it to any
    /// Conversation.
    pub fn create(&self, name: &str) -> Result<Label> {
        let name = valid(name)?;
        json_store::update(&self.file, |file: &mut LabelsFile| Ok(file.ensure(&name)))
    }

    /// Gives the Conversation the Label, creating the Label if needed, or takes
    /// it away.
    pub fn set(&self, source: Source, id: &str, name: &str, labelled: bool) -> Result<()> {
        let name = valid(name)?;
        json_store::update(&self.file, |file: &mut LabelsFile| {
            if !labelled {
                let Some(entry) = file
                    .conversations
                    .iter_mut()
                    .find(|entry| entry.source == source && entry.id == id)
                else {
                    return Ok((false, ()));
                };
                let before = entry.labels.len();
                entry.labels.retain(|n| *n != name);
                let changed = entry.labels.len() != before;
                file.drop_unlabelled();
                return Ok((changed, ()));
            }
            let (created, _) = file.ensure(&name);
            let entry = file.conversation(source, id);
            if entry.labels.contains(&name) {
                return Ok((created, ()));
            }
            entry.labels.push(name);
            Ok((true, ()))
        })
    }

    /// Gives every listed Conversation the Label in one write, creating the
    /// Label if needed; returns how many did not have it yet.
    pub fn add_to_all(&self, conversations: &[(Source, String)], name: &str) -> Result<usize> {
        let name = valid(name)?;
        json_store::update(&self.file, |file: &mut LabelsFile| {
            let (created, _) = file.ensure(&name);
            let mut added = 0;
            for (source, id) in conversations {
                let entry = file.conversation(*source, id);
                if !entry.labels.contains(&name) {
                    entry.labels.push(name.clone());
                    added += 1;
                }
            }
            Ok((created || added > 0, added))
        })
    }

    /// Renames the Label on every Conversation; renaming onto another Label
    /// merges the two.
    pub fn rename(&self, from: &str, to: &str) -> Result<Label> {
        let to = valid(to)?;
        json_store::update(&self.file, |file: &mut LabelsFile| {
            let Some(at) = file.labels.iter().position(|label| label.name == from) else {
                return Err(unknown(from));
            };
            if from == to {
                return Ok((false, file.labels[at].clone()));
            }
            if file.labels.iter().any(|label| label.name == to) {
                file.labels.remove(at);
            } else {
                file.labels[at].name = to.clone();
            }
            for entry in &mut file.conversations {
                if let Some(old) = entry.labels.iter().position(|n| n == from) {
                    entry.labels.remove(old);
                    if !entry.labels.contains(&to) {
                        entry.labels.insert(old, to.clone());
                    }
                }
            }
            let label = file
                .labels
                .iter()
                .find(|label| label.name == to)
                .cloned()
                .expect("the Label was just renamed or merged into");
            Ok((true, label))
        })
    }

    pub fn recolor(&self, name: &str, color: LabelColor) -> Result<()> {
        json_store::update(&self.file, |file: &mut LabelsFile| {
            let label = file
                .labels
                .iter_mut()
                .find(|label| label.name == name)
                .ok_or_else(|| unknown(name))?;
            let changed = label.color != color;
            label.color = color;
            Ok((changed, ()))
        })
    }

    /// Deletes the Label and takes it off every Conversation; the Conversations stay.
    pub fn delete(&self, name: &str) -> Result<()> {
        json_store::update(&self.file, |file: &mut LabelsFile| {
            let before = file.labels.len();
            file.labels.retain(|label| label.name != name);
            if file.labels.len() == before {
                return Ok((false, ()));
            }
            for entry in &mut file.conversations {
                entry.labels.retain(|n| n != name);
            }
            file.drop_unlabelled();
            Ok((true, ()))
        })
    }
}

fn valid(name: &str) -> Result<String> {
    label_name(name).ok_or_else(|| Error::Invalid("A label needs a name".into()))
}

fn unknown(name: &str) -> Error {
    Error::Invalid(format!("There is no label named “{name}”"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn labels(dir: &TempDir) -> Labels {
        Labels::at(dir.path().join("data").join(LABELS_FILE))
    }

    #[test]
    fn names_are_trimmed_lower_case_and_hyphenated() {
        assert_eq!(label_name("  Follow  up "), Some("follow-up".into()));
        assert_eq!(label_name("CI"), Some("ci".into()));
        assert_eq!(label_name("   "), None);
        assert_eq!(label_name(&"x".repeat(60)).unwrap().len(), MAX_NAME_CHARS);
    }

    #[test]
    fn labelling_creates_labels_in_turn_and_takes_them_off_again() {
        let dir = TempDir::new().unwrap();
        let labels = labels(&dir);
        assert!(labels.read().labels().is_empty(), "no file reads as none");

        labels.set(Source::ChatGpt, "a", "Bug", true).unwrap();
        labels.set(Source::ChatGpt, "a", "ci", true).unwrap();
        labels.set(Source::Claude, "a", "bug", true).unwrap();
        labels.set(Source::ChatGpt, "a", "bug", true).unwrap();
        let book = labels.read();
        assert_eq!(
            book.labels(),
            [
                Label {
                    name: "bug".into(),
                    color: LabelColor::Orange
                },
                Label {
                    name: "ci".into(),
                    color: LabelColor::Blue
                }
            ]
        );
        let names = |book: &LabelBook, source, id| -> Vec<String> {
            book.of(source, id).iter().map(|l| l.name.clone()).collect()
        };
        assert_eq!(names(&book, Source::ChatGpt, "a"), ["bug", "ci"]);
        assert_eq!(names(&book, Source::Claude, "a"), ["bug"]);
        assert_eq!(book.count("bug"), 2);

        labels.set(Source::ChatGpt, "a", "bug", false).unwrap();
        labels.set(Source::Claude, "a", "bug", false).unwrap();
        let book = labels.read();
        assert_eq!(names(&book, Source::ChatGpt, "a"), ["ci"]);
        assert!(!book.has(Source::Claude, "a", "bug"));
        assert!(
            book.label("bug").is_some(),
            "the Label stays without Conversations"
        );
        assert_eq!(book.count("bug"), 0);
    }

    #[test]
    fn renaming_moves_the_label_and_merges_into_an_existing_one() {
        let dir = TempDir::new().unwrap();
        let labels = labels(&dir);
        labels.set(Source::ChatGpt, "a", "bug", true).unwrap();
        labels.set(Source::ChatGpt, "b", "bugs", true).unwrap();
        labels.set(Source::ChatGpt, "b", "bug", true).unwrap();

        let renamed = labels.rename("bugs", "Defect").unwrap();
        assert_eq!(renamed.name, "defect");
        assert!(labels.read().has(Source::ChatGpt, "b", "defect"));

        labels.rename("defect", "bug").unwrap();
        let book = labels.read();
        assert_eq!(book.labels().len(), 1, "merged");
        assert_eq!(book.of(Source::ChatGpt, "b").len(), 1, "no duplicate");
        assert_eq!(book.count("bug"), 2);
        assert!(labels.rename("nope", "x").is_err());
    }

    #[test]
    fn recolouring_and_deleting_keep_the_conversations() {
        let dir = TempDir::new().unwrap();
        let labels = labels(&dir);
        labels.set(Source::ChatGpt, "a", "docs", true).unwrap();
        labels.set(Source::ChatGpt, "a", "ci", true).unwrap();
        labels.recolor("docs", LabelColor::Pink).unwrap();
        assert_eq!(labels.read().label("docs").unwrap().color, LabelColor::Pink);

        labels.delete("docs").unwrap();
        let book = labels.read();
        assert!(book.label("docs").is_none());
        assert_eq!(book.of(Source::ChatGpt, "a").len(), 1);
        assert_eq!(book.conversations_with("ci").count(), 1);
    }

    #[test]
    fn keeps_labels_another_frontend_wrote_meanwhile() {
        let dir = TempDir::new().unwrap();
        let desktop = labels(&dir);
        let tui = labels(&dir);
        desktop.set(Source::ChatGpt, "a", "bug", true).unwrap();
        tui.set(Source::ChatGpt, "b", "docs", true).unwrap();
        let book = desktop.read();
        assert!(book.has(Source::ChatGpt, "a", "bug"));
        assert!(book.has(Source::ChatGpt, "b", "docs"));
    }

    #[test]
    fn blank_names_are_refused_and_unreadable_files_read_as_none() {
        let dir = TempDir::new().unwrap();
        let labels = labels(&dir);
        assert!(labels.set(Source::ChatGpt, "a", "  ", true).is_err());
        fs::create_dir_all(labels.file().parent().unwrap()).unwrap();
        fs::write(labels.file(), "not json").unwrap();
        assert!(labels.read().labels().is_empty());
        labels.create("ci").unwrap();
        assert_eq!(labels.read().labels().len(), 1);
    }
}
