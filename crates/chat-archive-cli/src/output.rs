//! How commands print Conversations: aligned lines for people, JSON for
//! scripts and agents.

use chat_archive_lib::{Stored, short_id};
use clap::ValueEnum;
use serde_json::{Value, json};

use crate::select::Marks;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Text,
    Json,
}

/// Which date a listing shows and sorts by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum DateKind {
    Created,
    Updated,
}

/// One line per Conversation, starting with its short id so it can be piped
/// back into `ca show`, `ca label`, `ca corpus` and the like.
pub fn line(stored: &Stored, marks: &Marks, date: DateKind) -> String {
    let meta = &stored.meta;
    let at = match date {
        DateKind::Created => meta.created_at,
        DateKind::Updated => meta.updated_at,
    };
    let star = if marks.is_starred(stored) { "★ " } else { "" };
    let labels: String = marks
        .label_names(stored)
        .iter()
        .map(|name| format!("  #{name}"))
        .collect();
    format!(
        "{}  {}  {:<9}  {star}{}{labels}",
        short_id(&meta.id),
        at.format("%Y-%m-%d"),
        meta.source.display_name(),
        meta.title
    )
}

pub fn conversation(stored: &Stored, marks: &Marks) -> Value {
    let meta = &stored.meta;
    json!({
        "id": meta.id,
        "short_id": short_id(&meta.id),
        "source": meta.source,
        "kind": meta.kind,
        "title": meta.title,
        "created_at": meta.created_at,
        "updated_at": meta.updated_at,
        "messages": meta.message_count,
        "account": meta.account,
        "starred": marks.is_starred(stored),
        "labels": marks.label_names(stored),
        "folder": stored.dir,
        "readable": stored.readable_path(),
    })
}

pub fn print_json(value: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("JSON values serialise")
    );
}
