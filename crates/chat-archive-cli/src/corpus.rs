//! `ca corpus`: Conversations written out as plain-text batches small enough
//! for one agent (or subagent) to read whole, for analysing a history in a
//! map-reduce pass: one reader per batch, then one summary of their notes.

use anyhow::{Context, Result};
use chat_archive_lib::{Role, Stored, load_thread, short_id};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

use crate::select::Marks;

pub const INDEX_FILE: &str = "index.json";
const BATCH_PREFIX: &str = "batch-";

#[derive(Debug, Clone, Copy)]
pub struct Shape {
    /// Only what the user wrote: their questions and ideas, at a fraction of the size.
    pub user_only: bool,
    /// A batch is closed once it reaches this many characters.
    pub batch_chars: usize,
    /// Longer messages are cut to this many characters.
    pub message_chars: usize,
}

pub struct Written {
    pub batches: usize,
    pub conversations: usize,
    pub chars: usize,
}

/// Writes `conversations`, oldest first, to `out/batch-NNN.md` plus an
/// `index.json` naming each batch's Conversations. Replaces an earlier
/// corpus in `out`, and nothing else there.
pub fn write(
    out: &Path,
    conversations: &[&Stored],
    marks: &Marks,
    shape: Shape,
    progress: &dyn Fn(usize, usize),
) -> Result<Written> {
    fs::create_dir_all(out).with_context(|| format!("creating {}", out.display()))?;
    remove_earlier(out)?;
    let mut ordered = conversations.to_vec();
    ordered.sort_by_key(|stored| stored.meta.created_at);

    let mut batches: Vec<Batch> = Vec::new();
    let mut current = Batch::default();
    for (done, stored) in ordered.iter().enumerate() {
        progress(done, ordered.len());
        let Some(text) = conversation_text(stored, marks, shape)? else {
            continue;
        };
        if !current.text.is_empty() && current.text.len() + text.len() > shape.batch_chars {
            batches.push(std::mem::take(&mut current));
        }
        current.text.push_str(&text);
        current.members.push(json!({
            "id": stored.meta.id,
            "short_id": short_id(&stored.meta.id),
            "source": stored.meta.source,
            "title": stored.meta.title,
            "created_at": stored.meta.created_at,
        }));
    }
    progress(ordered.len(), ordered.len());
    if !current.text.is_empty() {
        batches.push(current);
    }

    let total = batches.len();
    let width = total.to_string().len().max(3);
    let mut index = Vec::new();
    let mut chars = 0;
    for (at, batch) in batches.iter().enumerate() {
        let name = format!("{BATCH_PREFIX}{:0width$}.md", at + 1);
        let heading = format!(
            "# Chat history, batch {} of {total}: {} conversations{}\n\n",
            at + 1,
            batch.members.len(),
            if shape.user_only {
                ", the user's messages only"
            } else {
                ""
            }
        );
        let body = format!("{heading}{}", batch.text);
        fs::write(out.join(&name), &body).with_context(|| format!("writing {name}"))?;
        chars += body.chars().count();
        index.push(json!({
            "file": name,
            "chars": body.chars().count(),
            "conversations": batch.members,
        }));
    }
    let conversations: usize = batches.iter().map(|b| b.members.len()).sum();
    let manifest: Value = json!({
        "user_only": shape.user_only,
        "message_chars": shape.message_chars,
        "conversations": conversations,
        "chars": chars,
        "batches": index,
    });
    fs::write(
        out.join(INDEX_FILE),
        serde_json::to_string_pretty(&manifest).expect("JSON values serialise"),
    )
    .with_context(|| format!("writing {INDEX_FILE}"))?;
    Ok(Written {
        batches: total,
        conversations,
        chars,
    })
}

#[derive(Default)]
struct Batch {
    text: String,
    members: Vec<Value>,
}

fn remove_earlier(out: &Path) -> Result<()> {
    for entry in fs::read_dir(out)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if (name.starts_with(BATCH_PREFIX) && name.ends_with(".md")) || name == INDEX_FILE {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// The Conversation as compact Markdown, or `None` when it has nothing to read.
fn conversation_text(stored: &Stored, marks: &Marks, shape: Shape) -> Result<Option<String>> {
    let (_, thread) = load_thread(stored)?;
    let meta = &stored.meta;
    let mut messages = String::new();
    for message in &thread.messages {
        if shape.user_only && message.role != Role::User {
            continue;
        }
        let text = message.text();
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        messages.push_str(&format!(
            "**{}:** {}\n\n",
            message.role.speaker(meta.source),
            cut(text, shape.message_chars)
        ));
    }
    if messages.is_empty() {
        return Ok(None);
    }
    let labels: String = marks
        .label_names(stored)
        .iter()
        .map(|name| format!(" · #{name}"))
        .collect();
    Ok(Some(format!(
        "## {}\n{} · {} · {}{}{labels}\n\n{messages}",
        meta.title,
        short_id(&meta.id),
        meta.source,
        meta.created_at.format("%Y-%m-%d"),
        if marks.is_starred(stored) {
            " · ★"
        } else {
            ""
        },
    )))
}

fn cut(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept} […{} more characters]", count - limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_messages_are_cut_with_a_note_of_what_was_left_out() {
        assert_eq!(cut("kort", 10), "kort");
        assert_eq!(cut("åäöåäö", 3), "åäö […3 more characters]");
    }
}
