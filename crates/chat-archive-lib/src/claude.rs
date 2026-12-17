//! Claude.ai's export format: conversations, design chats, Claude projects and memories.

use chrono::{DateTime, Utc};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fmt::Write;

use crate::error::{Error, Result};
use crate::export::parse_time;
use crate::meta::{Incoming, Kind, Source};
use crate::thread::{Message, Part, Role, Thread, ToolUse, to_markdown};

const ROOT_PARENT: &str = "00000000-0000-4000-8000-000000000000";

pub fn parse(raw: Value, kind: Kind) -> Result<Incoming> {
    let text = |key: &str| raw.get(key).and_then(Value::as_str);
    let id = text("uuid")
        .ok_or_else(|| Error::Invalid("a Claude.ai conversation has no uuid".into()))?
        .to_string();
    let time = |key: &str| text(key).and_then(parse_time);
    let created_at = time("created_at")
        .ok_or_else(|| Error::Invalid(format!("Claude.ai conversation {id} has no created_at")))?;
    let updated_at = time("updated_at").unwrap_or(created_at);
    let (title_key, messages_key) = match kind {
        Kind::Conversation => ("name", "chat_messages"),
        Kind::DesignChat => ("title", "messages"),
    };
    let title = text(title_key).unwrap_or_default().trim().to_string();
    let message_count = raw
        .get(messages_key)
        .and_then(Value::as_array)
        .map_or(0, Vec::len);
    Ok(Incoming {
        source: Source::Claude,
        kind,
        id,
        title,
        created_at,
        updated_at,
        message_count,
        account: raw
            .pointer("/account/uuid")
            .and_then(Value::as_str)
            .map(str::to_string),
        raw,
    })
}

pub fn render(incoming: &Incoming) -> String {
    to_markdown(incoming, &thread(incoming))
}

pub fn thread(incoming: &Incoming) -> Thread {
    match incoming.kind {
        Kind::Conversation => conversation_thread(&incoming.raw),
        Kind::DesignChat => design_chat_thread(&incoming.raw),
    }
}

fn conversation_thread(raw: &Value) -> Thread {
    let messages: Vec<&Value> = raw
        .get("chat_messages")
        .and_then(Value::as_array)
        .map(|m| m.iter().collect())
        .unwrap_or_default();
    let branch = current_branch(&messages);
    let summary = raw
        .get("summary")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let messages_out = branch
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let role = match message.get("sender").and_then(Value::as_str) {
                Some("human") => Role::User,
                _ => Role::Assistant,
            };
            let key = message
                .get("uuid")
                .and_then(Value::as_str)
                .map_or_else(|| index.to_string(), str::to_string);
            let mut out = Message::new(key, role, message_time(message));
            add_parts(message, &mut out);
            out
        })
        .collect();
    Thread {
        summary,
        other_branch_messages: messages.len() - branch.len(),
        messages: messages_out,
    }
}

/// The path from the first message to the newest leaf, as Claude.ai shows it.
fn current_branch<'a>(messages: &[&'a Value]) -> Vec<&'a Value> {
    let uuid = |m: &Value| m.get("uuid").and_then(Value::as_str).map(str::to_string);
    let parent = |m: &Value| {
        m.get("parent_message_uuid")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    if messages.iter().any(|m| parent(m).is_none()) {
        return messages.to_vec();
    }
    let parents: HashSet<String> = messages.iter().filter_map(|m| parent(m)).collect();
    let by_id: HashMap<String, &Value> = messages
        .iter()
        .filter_map(|m| uuid(m).map(|id| (id, *m)))
        .collect();
    let newest_leaf = messages
        .iter()
        .enumerate()
        .filter(|(_, m)| uuid(m).is_some_and(|id| !parents.contains(&id)))
        .max_by_key(|(index, m)| (message_time(m), *index))
        .map(|(_, m)| *m);
    let Some(mut current) = newest_leaf else {
        return messages.to_vec();
    };
    let mut branch = vec![current];
    let mut seen = HashSet::new();
    while let Some(parent_id) = parent(current) {
        if parent_id == ROOT_PARENT || !seen.insert(parent_id.clone()) {
            break;
        }
        match by_id.get(&parent_id) {
            Some(next) => {
                current = next;
                branch.push(current);
            }
            None => break,
        }
    }
    branch.reverse();
    branch
}

fn message_time(message: &Value) -> Option<DateTime<Utc>> {
    message
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(parse_time)
}

fn add_parts(message: &Value, out: &mut Message) {
    let blocks = message.get("content").and_then(Value::as_array);
    let has_text_block = blocks.is_some_and(|b| {
        b.iter()
            .any(|block| block.get("type").and_then(Value::as_str) == Some("text"))
    });
    if !has_text_block
        && let Some(text) = message
            .get("text")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
    {
        out.parts.push(Part::Text(text.trim().to_string()));
    }
    for block in blocks.into_iter().flatten() {
        add_block(block, out);
    }
    for attachment in message
        .get("attachments")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = attachment
            .get("file_name")
            .and_then(Value::as_str)
            .unwrap_or("attachment");
        let text = attachment
            .get("extracted_content")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
            .map(str::to_string);
        out.parts.push(Part::Attachment {
            name: name.to_string(),
            text,
            path: None,
        });
    }
    for file in message
        .get("files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let name = file
            .get("file_name")
            .and_then(Value::as_str)
            .unwrap_or("file");
        out.parts.push(Part::Image {
            path: None,
            caption: Some(name.to_string()),
        });
    }
}

fn add_block(block: &Value, out: &mut Message) {
    let text = |key: &str| {
        block
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
    };
    match block
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "text" if !text("text").is_empty() => out.parts.push(Part::Text(text("text").to_string())),
        "thinking" if !text("thinking").is_empty() => {
            out.parts.push(Part::Thinking(text("thinking").to_string()))
        }
        "tool_use" => out.parts.push(Part::Tool(ToolUse {
            id: block.get("id").and_then(Value::as_str).map(str::to_string),
            name: text("name").to_string(),
            input: block
                .get("input")
                .map(|i| serde_json::to_string_pretty(i).unwrap_or_default())
                .unwrap_or_default(),
            input_language: "json".into(),
            ..ToolUse::default()
        })),
        "tool_result" => {
            let output = tool_result_text(block.get("content"));
            let failed = block.get("is_error").and_then(Value::as_bool) == Some(true);
            let id = block.get("tool_use_id").and_then(Value::as_str);
            if !out.attach_output(id, output.clone(), failed) {
                out.parts.push(Part::Tool(ToolUse {
                    name: text("name").to_string(),
                    output: Some(output),
                    failed,
                    ..ToolUse::default()
                }));
            }
        }
        "voice_note" => {
            if let Some(spoken) = ["text", "transcript", "title"]
                .iter()
                .map(|key| text(key))
                .find(|t| !t.is_empty())
            {
                out.parts.push(Part::Text(format!("🎙 {spoken}")));
            }
        }
        _ => {}
    }
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let field = |key: &str| item.get(key).and_then(Value::as_str);
                match (field("title"), field("url")) {
                    (Some(title), Some(url)) => Some(format!("{title} — {url}")),
                    _ => field("text").map(str::to_string),
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn design_chat_thread(raw: &Value) -> Thread {
    let messages = raw
        .get("messages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, message)| {
            let role = match message.get("role").and_then(Value::as_str) {
                Some("user") => Role::User,
                _ => Role::Assistant,
            };
            let key = message
                .get("uuid")
                .and_then(Value::as_str)
                .map_or_else(|| index.to_string(), str::to_string);
            let mut out = Message::new(key, role, message_time(message));
            let body = message.get("content");
            let text = body
                .and_then(|c| c.get("content"))
                .and_then(Value::as_str)
                .or_else(|| body.and_then(Value::as_str))
                .unwrap_or_default()
                .trim();
            if !text.is_empty() {
                out.parts.push(Part::Text(text.to_string()));
            }
            let tool_calls = body
                .and_then(|c| c.get("contentBlocks"))
                .and_then(Value::as_array)
                .map_or(0, |blocks| {
                    blocks
                        .iter()
                        .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_call"))
                        .count()
                });
            if tool_calls > 0 {
                out.parts.push(Part::Notice(format!(
                    "{tool_calls} tool calls (in conversation.json)"
                )));
            }
            out
        })
        .collect();
    let summary = raw
        .pointer("/project/name")
        .and_then(Value::as_str)
        .map(|project| format!("Design project: **{project}**"));
    Thread {
        summary,
        other_branch_messages: 0,
        messages,
    }
}

pub struct Project<'a> {
    pub raw: &'a Value,
    pub id: String,
    pub name: String,
    pub updated_at: Option<DateTime<Utc>>,
}

impl<'a> Project<'a> {
    pub fn parse(raw: &'a Value) -> Result<Self> {
        let id = raw
            .get("uuid")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Invalid("a Claude project has no uuid".into()))?
            .to_string();
        let name = raw
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let updated_at = raw
            .get("updated_at")
            .and_then(Value::as_str)
            .and_then(parse_time);
        Ok(Project {
            raw,
            id,
            name,
            updated_at,
        })
    }

    pub fn instructions(&self) -> Option<&str> {
        self.raw
            .get("prompt_template")
            .and_then(Value::as_str)
            .filter(|t| !t.trim().is_empty())
    }

    /// (file name, content) of each project document.
    pub fn docs(&self) -> Vec<(&str, &str)> {
        self.raw
            .get("docs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|doc| {
                (
                    doc.get("filename")
                        .and_then(Value::as_str)
                        .unwrap_or("document"),
                    doc.get("content")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                )
            })
            .collect()
    }
}

/// The newest change in a memories snapshot, to keep an older export from overwriting it.
pub fn memories_updated_at(raw: &Value) -> Option<DateTime<Utc>> {
    raw.get("memory_files")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|file| {
            file.get("updated_at")
                .and_then(Value::as_str)
                .and_then(parse_time)
        })
        .max()
}

pub fn render_memories(raw: &Value, project_names: &HashMap<String, String>) -> String {
    let mut out = String::from("# Claude.ai memory\n");
    if let Some(summary) = raw
        .get("conversations_memory")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        let _ = write!(out, "\n## From conversations\n\n{}\n", summary.trim());
    }
    if let Some(projects) = raw
        .get("project_memories")
        .and_then(Value::as_object)
        .filter(|p| !p.is_empty())
    {
        out.push_str("\n## Claude projects\n");
        for (id, memory) in projects {
            let name = project_names.get(id).map_or(id.as_str(), String::as_str);
            let _ = write!(
                out,
                "\n### {name}\n\n{}\n",
                memory.as_str().unwrap_or_default().trim()
            );
        }
    }
    if let Some(files) = raw
        .get("memory_files")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty())
    {
        out.push_str("\n## Memory files\n");
        for file in files {
            let path = file.get("path").and_then(Value::as_str).unwrap_or("memory");
            let content = file
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let _ = write!(out, "\n### {path}\n\n{}\n", content.trim());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(uuid: &str, parent: &str, sender: &str, at: &str, text: &str) -> Value {
        json!({
            "uuid": uuid, "parent_message_uuid": parent, "sender": sender,
            "created_at": at, "text": text,
            "content": [{"type": "text", "text": text}],
            "attachments": [], "files": []
        })
    }

    fn conversation(messages: Vec<Value>) -> Incoming {
        parse(
            json!({
                "uuid": "0198dba5-2091-733d-ae05-33a6f4c72adf",
                "name": "Gotland",
                "created_at": "2025-03-14T08:12:03Z",
                "updated_at": "2025-03-14T09:40:51Z",
                "chat_messages": messages
            }),
            Kind::Conversation,
        )
        .unwrap()
    }

    #[test]
    fn shows_the_newest_branch_and_counts_the_rest() {
        let root = ROOT_PARENT;
        let incoming = conversation(vec![
            message(
                "q",
                root,
                "human",
                "2025-03-14T08:12:03Z",
                "Hur tar jag mig till Visby?",
            ),
            message("a1", "q", "assistant", "2025-03-14T08:12:10Z", "Old answer"),
            message(
                "a2",
                "q",
                "assistant",
                "2025-03-14T08:20:00Z",
                "Ta färjan från Nynäshamn.",
            ),
        ]);

        let markdown = render(&incoming);

        assert!(markdown.contains("Ta färjan från Nynäshamn."));
        assert!(!markdown.contains("Old answer"));
        assert!(markdown.contains("1 edited or regenerated messages"));
    }

    #[test]
    fn old_exports_without_parents_keep_their_order() {
        let mut first = message("q", "", "human", "2024-01-01T10:00:00Z", "first");
        first.as_object_mut().unwrap().remove("parent_message_uuid");
        let mut second = message("a", "", "assistant", "2024-01-01T10:01:00Z", "second");
        second
            .as_object_mut()
            .unwrap()
            .remove("parent_message_uuid");

        let markdown = render(&conversation(vec![first, second]));

        assert!(markdown.find("first").unwrap() < markdown.find("second").unwrap());
    }

    #[test]
    fn tools_thinking_and_attachments_fold_away() {
        let incoming = conversation(vec![json!({
            "uuid": "a", "parent_message_uuid": ROOT_PARENT, "sender": "assistant",
            "created_at": "2025-03-14T08:12:03Z", "text": "",
            "content": [
                {"type": "thinking", "thinking": "Let me check the ferry times"},
                {"type": "tool_use", "name": "web_search", "input": {"query": "Gotlandsbolaget"}},
                {"type": "tool_result", "name": "web_search", "content": [{"type": "knowledge", "title": "Tidtabell", "url": "https://example.com"}]},
                {"type": "token_budget"},
                {"type": "text", "text": "Färjan går 07:30."}
            ],
            "attachments": [{"file_name": "notes.txt", "extracted_content": "packlista"}],
            "files": [{"file_name": "karta.png", "file_uuid": "f"}]
        })]);

        let markdown = render(&incoming);

        assert!(markdown.contains("<summary>Thinking</summary>"));
        assert!(markdown.contains("<summary>🔧 web_search</summary>"));
        assert!(markdown.contains("Tidtabell — https://example.com"));
        assert!(markdown.contains("<summary>📎 notes.txt</summary>"));
        assert!(markdown.contains("karta.png"));
        assert!(markdown.contains("Färjan går 07:30."));
    }

    #[test]
    fn memories_name_their_claude_projects() {
        let raw = json!({
            "conversations_memory": "Lives in Sweden.",
            "project_memories": {"p1": "Uses Rust."},
            "memory_files": [{"path": "/memories/x.md", "content": "Likes ferries", "updated_at": "2026-01-02T00:00:00Z"}]
        });
        let names = HashMap::from([("p1".to_string(), "Hobby code".to_string())]);

        let markdown = render_memories(&raw, &names);

        assert!(markdown.contains("### Hobby code\n\nUses Rust."));
        assert_eq!(
            memories_updated_at(&raw).unwrap().to_rfc3339(),
            "2026-01-02T00:00:00+00:00"
        );
    }
}
