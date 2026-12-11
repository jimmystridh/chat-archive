//! ChatGPT's conversation format: a tree of message nodes (`mapping`) and the
//! node ChatGPT showed last (`current_node`). Official exports hold an array
//! of these in `conversations.json`; older browser extensions saved one per file.

use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::error::{Error, Result};
use crate::files::asset_tokens;
use crate::meta::{Incoming, Kind, Source};
use crate::thread::{Message, Part, Role, Thread, ToolUse, to_markdown};

pub fn parse(raw: Value) -> Result<Incoming> {
    let id = ["conversation_id", "id"]
        .iter()
        .find_map(|key| raw.get(*key).and_then(Value::as_str))
        .ok_or_else(|| Error::Invalid("a ChatGPT conversation has no id".into()))?
        .to_string();
    let time = |key: &str| raw.get(key).and_then(Value::as_f64).and_then(epoch);
    let created_at = time("create_time")
        .ok_or_else(|| Error::Invalid(format!("ChatGPT conversation {id} has no create_time")))?;
    let updated_at = time("update_time").unwrap_or(created_at).max(created_at);
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    let message_count = current_branch(&raw)
        .iter()
        .filter(|message| is_shown(message))
        .count();
    Ok(Incoming {
        source: Source::ChatGpt,
        kind: Kind::Conversation,
        id,
        title,
        created_at,
        updated_at,
        message_count,
        account: None,
        raw,
    })
}

/// Seconds since 1970; some browser extensions saved milliseconds instead.
fn epoch(value: f64) -> Option<DateTime<Utc>> {
    const LATEST_PLAUSIBLE_SECONDS: f64 = 1e11;
    let seconds = if value > LATEST_PLAUSIBLE_SECONDS {
        value / 1000.0
    } else {
        value
    };
    let millis = (seconds * 1000.0).round() as i64;
    Utc.timestamp_millis_opt(millis).single()
}

/// The asset ids of every image in the conversation, on any branch.
pub fn asset_ids(raw: &Value) -> BTreeSet<String> {
    let mut ids = BTreeSet::new();
    for node in raw
        .get("mapping")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(_, n)| n)
    {
        let parts = node
            .pointer("/message/content/parts")
            .and_then(Value::as_array);
        for part in parts.into_iter().flatten() {
            if let Some(pointer) = part.get("asset_pointer").and_then(Value::as_str) {
                ids.extend(asset_tokens(pointer));
            }
        }
    }
    ids
}

/// The messages from the root to `current_node`, as ChatGPT showed them.
fn current_branch(raw: &Value) -> Vec<&Value> {
    let Some(mapping) = raw.get("mapping").and_then(Value::as_object) else {
        return Vec::new();
    };
    let start = raw
        .get("current_node")
        .and_then(Value::as_str)
        .filter(|node| mapping.contains_key(*node))
        .map(str::to_string)
        .or_else(|| newest_leaf(mapping));
    let mut branch = Vec::new();
    let mut seen = HashSet::new();
    let mut next = start;
    while let Some(id) = next {
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(node) = mapping.get(&id) else { break };
        if let Some(message) = node.get("message").filter(|m| !m.is_null()) {
            branch.push(message);
        }
        next = node
            .get("parent")
            .and_then(Value::as_str)
            .map(str::to_string);
    }
    branch.reverse();
    branch
}

fn newest_leaf(mapping: &serde_json::Map<String, Value>) -> Option<String> {
    mapping
        .iter()
        .filter(|(_, node)| {
            node.get("children")
                .and_then(Value::as_array)
                .is_none_or(|children| children.is_empty())
        })
        .max_by(|(_, a), (_, b)| {
            let time = |n: &Value| {
                n.pointer("/message/create_time")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.0)
            };
            time(a).total_cmp(&time(b))
        })
        .map(|(id, _)| id.clone())
}

fn role(message: &Value) -> &str {
    message
        .pointer("/author/role")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn is_hidden(message: &Value) -> bool {
    message
        .pointer("/metadata/is_visually_hidden_from_conversation")
        .and_then(Value::as_bool)
        == Some(true)
}

fn is_shown(message: &Value) -> bool {
    !is_hidden(message)
        && matches!(role(message), "user" | "assistant" | "tool")
        && !pieces(message, &HashMap::new()).is_empty()
}

/// What one raw message contributes: new parts, or output for a call made earlier.
enum Piece {
    Part(Part),
    Output { tool: String, text: String },
}

pub fn render(incoming: &Incoming, files: &HashMap<String, String>) -> String {
    to_markdown(incoming, &thread(incoming, files))
}

/// The Current branch; `files` maps asset ids to paths inside the Conversation's folder.
pub fn thread(incoming: &Incoming, files: &HashMap<String, String>) -> Thread {
    let branch = current_branch(&incoming.raw);
    let total = incoming
        .raw
        .get("mapping")
        .and_then(Value::as_object)
        .map_or(0, |m| {
            m.values()
                .filter(|n| n.get("message").is_some_and(|m| !m.is_null()))
                .count()
        });
    let mut messages: Vec<Message> = Vec::new();
    for (index, message) in branch.iter().enumerate() {
        if is_hidden(message) {
            continue;
        }
        let role = match role(message) {
            "user" => Role::User,
            "assistant" | "tool" => Role::Assistant,
            _ => continue,
        };
        let pieces = pieces(message, files);
        if pieces.is_empty() {
            continue;
        }
        if messages.last().is_none_or(|last| last.role != role) {
            let key = message
                .get("id")
                .and_then(Value::as_str)
                .map_or_else(|| index.to_string(), str::to_string);
            let at = message
                .get("create_time")
                .and_then(Value::as_f64)
                .and_then(epoch);
            let mut new = Message::new(key, role, at);
            new.model = message
                .pointer("/metadata/model_slug")
                .and_then(Value::as_str)
                .map(str::to_string);
            messages.push(new);
        }
        let current = messages.last_mut().expect("just pushed");
        for piece in pieces {
            match piece {
                Piece::Part(part) => current.parts.push(part),
                Piece::Output { tool, text } => {
                    if !current.attach_output(None, text.clone(), false) {
                        current.parts.push(Part::Tool(ToolUse {
                            name: tool,
                            output: Some(text),
                            ..ToolUse::default()
                        }));
                    }
                }
            }
        }
    }
    Thread {
        summary: None,
        other_branch_messages: total.saturating_sub(branch.len()),
        messages,
    }
}

fn pieces(message: &Value, files: &HashMap<String, String>) -> Vec<Piece> {
    let content = message.get("content").unwrap_or(&Value::Null);
    let text = |key: &str| {
        content
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
    };
    let tool = message
        .pointer("/author/name")
        .and_then(Value::as_str)
        .unwrap_or("tool")
        .to_string();
    let is_tool = role(message) == "tool";
    let output = |body: &str| {
        if body.is_empty() {
            Vec::new()
        } else {
            vec![Piece::Output {
                tool: tool.clone(),
                text: body.to_string(),
            }]
        }
    };
    match content
        .get("content_type")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "text" | "multimodal_text" => {
            let parts: Vec<Part> = content
                .get("parts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|part| content_part(part, files))
                .collect();
            if is_tool && parts.iter().all(|p| matches!(p, Part::Text(_))) {
                let body = parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Text(t) => Some(t.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n\n");
                output(&body)
            } else {
                parts.into_iter().map(Piece::Part).collect()
            }
        }
        "code" if !text("text").is_empty() => {
            let language = content
                .get("language")
                .and_then(Value::as_str)
                .unwrap_or_default();
            vec![Piece::Part(Part::Tool(ToolUse {
                name: message
                    .get("recipient")
                    .and_then(Value::as_str)
                    .unwrap_or("code")
                    .to_string(),
                input: text("text").to_string(),
                input_language: if language == "unknown" {
                    String::new()
                } else {
                    language.to_string()
                },
                ..ToolUse::default()
            }))]
        }
        "execution_output" => output(text("text")),
        "tether_quote" => {
            output(format!("{}\n{}\n\n{}", text("title"), text("url"), text("text")).trim())
        }
        "tether_browsing_display" => output(if text("summary").is_empty() {
            text("result")
        } else {
            text("summary")
        }),
        "system_error" if !text("text").is_empty() => {
            vec![Piece::Part(Part::Notice(format!("⚠️ {}", text("text"))))]
        }
        "thoughts" => {
            let thoughts: Vec<String> = content
                .get("thoughts")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|t| t.get("content").and_then(Value::as_str))
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect();
            if thoughts.is_empty() {
                Vec::new()
            } else {
                vec![Piece::Part(Part::Thinking(thoughts.join("\n\n")))]
            }
        }
        "code"
        | "system_error"
        | "reasoning_recap"
        | "model_editable_context"
        | "user_editable_context" => Vec::new(),
        _ if !text("text").is_empty() => vec![Piece::Part(Part::Text(text("text").to_string()))],
        _ => Vec::new(),
    }
}

fn content_part(part: &Value, files: &HashMap<String, String>) -> Option<Part> {
    if let Some(text) = part.as_str() {
        return Some(Part::Text(text.trim().to_string()))
            .filter(|p| !matches!(p, Part::Text(t) if t.is_empty()));
    }
    match part.get("content_type").and_then(Value::as_str)? {
        "image_asset_pointer" => {
            let pointer = part
                .get("asset_pointer")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let caption = part
                .pointer("/metadata/dalle/prompt")
                .and_then(Value::as_str)
                .map(|p| p.trim().to_string());
            let path = asset_tokens(pointer)
                .into_iter()
                .find_map(|id| files.get(&id).cloned());
            Some(Part::Image { path, caption })
        }
        "audio_transcription" => part
            .get("text")
            .and_then(Value::as_str)
            .map(|t| Part::Text(format!("🎙 {}", t.trim()))),
        _ => part
            .get("text")
            .and_then(Value::as_str)
            .map(|t| Part::Text(t.trim().to_string()))
            .filter(|p| !matches!(p, Part::Text(t) if t.is_empty())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(id: &str, parent: Option<&str>, children: &[&str], message: Value) -> (String, Value) {
        (
            id.to_string(),
            json!({"id": id, "parent": parent, "children": children, "message": message}),
        )
    }

    fn message(role: &str, time: f64, content: Value) -> Value {
        json!({"author": {"role": role}, "create_time": time, "content": content, "metadata": {}})
    }

    fn conversation() -> Value {
        let mapping: serde_json::Map<String, Value> = [
            node("root", None, &["q"], Value::Null),
            node("q", Some("root"), &["a1", "a2"], message("user", 1.7e9, json!({"content_type": "text", "parts": ["Rita en ekorre"]}))),
            node("a1", Some("q"), &[], message("assistant", 1.7e9 + 5.0, json!({"content_type": "text", "parts": ["Old answer"]}))),
            node("a2", Some("q"), &[], message("assistant", 1.7e9 + 9.0, json!({"content_type": "multimodal_text", "parts": [
                {"content_type": "image_asset_pointer", "asset_pointer": "file-service://file-weplTavIG1YsyJ2SM5kF3guv",
                 "metadata": {"dalle": {"prompt": "A squirrel with IKEA bolts"}}},
                {"content_type": "image_asset_pointer", "asset_pointer": "file-service://file-MissingMissingMissing1"}
            ]}))),
        ]
        .into_iter()
        .collect();
        json!({
            "id": "6f3a2b1c-0000-4000-8000-00000000abcd", "title": "Ekorrar",
            "create_time": 1.7e9, "update_time": 1.7e9 + 9.0,
            "current_node": "a2", "mapping": mapping
        })
    }

    #[test]
    fn parses_ids_times_and_the_shown_branch() {
        let incoming = parse(conversation()).unwrap();

        assert_eq!(incoming.id, "6f3a2b1c-0000-4000-8000-00000000abcd");
        assert_eq!(
            incoming.created_at.to_rfc3339(),
            "2023-11-14T22:13:20+00:00"
        );
        assert_eq!(incoming.message_count, 2);
    }

    #[test]
    fn millisecond_timestamps_are_read_as_milliseconds() {
        let mut raw = conversation();
        raw["update_time"] = json!(1.7e12 + 9000.0);

        let incoming = parse(raw).unwrap();

        assert_eq!(
            incoming.updated_at.to_rfc3339(),
            "2023-11-14T22:13:29+00:00"
        );
    }

    #[test]
    fn images_link_to_saved_files_and_say_when_they_are_missing() {
        let incoming = parse(conversation()).unwrap();
        let files = HashMap::from([(
            "file-weplTavIG1YsyJ2SM5kF3guv".to_string(),
            "files/file-weplTavIG1YsyJ2SM5kF3guv/ekorre.webp".to_string(),
        )]);

        let markdown = render(&incoming, &files);

        assert!(markdown.contains(
            "![A squirrel with IKEA bolts](<files/file-weplTavIG1YsyJ2SM5kF3guv/ekorre.webp>)"
        ));
        assert!(markdown.contains("_🖼 image not saved_"));
        assert!(!markdown.contains("Old answer"));
        assert_eq!(asset_ids(&incoming.raw).len(), 2);
    }

    #[test]
    fn code_and_its_output_fold_away() {
        let mapping: serde_json::Map<String, Value> = [
            node(
                "c",
                None,
                &["o"],
                json!({"author": {"role": "assistant"}, "recipient": "python", "create_time": 1.0,
                "content": {"content_type": "code", "language": "unknown", "text": "print(1)"}}),
            ),
            node(
                "o",
                Some("c"),
                &[],
                json!({"author": {"role": "tool", "name": "python"}, "create_time": 2.0,
                "content": {"content_type": "execution_output", "text": "1"}}),
            ),
        ]
        .into_iter()
        .collect();
        let raw = json!({"id": "x", "create_time": 1.0, "current_node": "o", "mapping": mapping});

        let markdown = render(&parse(raw).unwrap(), &HashMap::new());

        assert!(markdown.contains("<summary>🔧 python</summary>"));
        assert!(markdown.contains("print(1)"));
        assert!(
            markdown.contains("```\n1\n```"),
            "the output sits with its call"
        );
        assert_eq!(markdown.matches("<details>").count(), 1);
    }
}
