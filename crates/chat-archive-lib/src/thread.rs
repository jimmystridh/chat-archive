//! A Conversation's Current branch as a Source-independent list of Messages:
//! what both the Readable copy and the desktop app show.

use chrono::{DateTime, Utc};

use crate::markdown::{Readable, block_quote, details, fenced, truncated};
use crate::meta::Incoming;

const TOOL_INPUT_LIMIT: usize = 1_500;
const TOOL_OUTPUT_LIMIT: usize = 2_000;
const ATTACHMENT_LIMIT: usize = 4_000;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Thread {
    /// The Source's own summary of the Conversation, if it wrote one.
    pub summary: Option<String>,
    /// Edited or regenerated Messages on other Branches, not in `messages`.
    pub other_branch_messages: usize,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// Stable within the Conversation, for the app to keep its view state.
    pub key: String,
    pub role: Role,
    pub model: Option<String>,
    pub at: Option<DateTime<Utc>>,
    pub parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Markdown.
    Text(String),
    Thinking(String),
    Tool(ToolUse),
    /// An image the Message showed; `path` is relative to the Conversation's
    /// folder and `None` when the Export did not include the file.
    Image {
        path: Option<String>,
        caption: Option<String>,
    },
    /// A document the user attached; `text` is what the Source extracted from
    /// it, and `path` where the file itself is, relative to the Conversation's
    /// folder, when the Export held it.
    Attachment {
        name: String,
        text: Option<String>,
        path: Option<String>,
    },
    Notice(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolUse {
    pub id: Option<String>,
    pub name: String,
    /// The call's input, as the Source wrote it (often JSON or code).
    pub input: String,
    pub input_language: String,
    pub output: Option<String>,
    pub failed: bool,
}

impl Message {
    pub fn new(key: impl Into<String>, role: Role, at: Option<DateTime<Utc>>) -> Message {
        Message {
            key: key.into(),
            role,
            model: None,
            at,
            parts: Vec::new(),
        }
    }

    /// Fills in the output of the latest matching call that has none yet;
    /// returns false when there is no such call.
    pub fn attach_output(&mut self, id: Option<&str>, output: String, failed: bool) -> bool {
        let call = self.parts.iter_mut().rev().find_map(|part| match part {
            Part::Tool(call)
                if call.output.is_none() && (id.is_none() || call.id.as_deref() == id) =>
            {
                Some(call)
            }
            _ => None,
        });
        match call {
            Some(call) => {
                call.output = Some(output);
                call.failed = failed;
                true
            }
            None => false,
        }
    }

    /// The Message's prose, without thinking, tools or attachments.
    pub fn text(&self) -> String {
        self.parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }
}

impl Role {
    pub fn speaker(self, source: crate::Source) -> &'static str {
        match (self, source) {
            (Role::User, _) => "You",
            (Role::Assistant, crate::Source::Claude) => "Claude",
            (Role::Assistant, crate::Source::ChatGpt) => "ChatGPT",
            (Role::Assistant, crate::Source::Gemini) => "Gemini",
        }
    }
}

/// The Readable copy (see docs/FORMAT.md).
pub fn to_markdown(incoming: &Incoming, thread: &Thread) -> String {
    let mut out = Readable::header(incoming);
    if let Some(summary) = thread.summary.as_deref().filter(|s| !s.trim().is_empty()) {
        out.paragraph(&block_quote(summary.trim()));
    }
    if thread.other_branch_messages > 0 {
        out.paragraph(&format!(
            "_{} edited or regenerated messages on other branches are not shown; they are in conversation.json._",
            thread.other_branch_messages
        ));
    }
    for message in &thread.messages {
        out.message_heading(message.role.speaker(incoming.source), message.at);
        let parts: Vec<String> = message.parts.iter().filter_map(part_markdown).collect();
        out.paragraph(&if parts.is_empty() {
            "_(empty message)_".to_string()
        } else {
            parts.join("\n\n")
        });
    }
    out.finish()
}

fn part_markdown(part: &Part) -> Option<String> {
    Some(match part {
        Part::Text(text) => text.trim().to_string(),
        Part::Thinking(text) => details("Thinking", text.trim()),
        Part::Tool(call) => {
            let mut body = String::new();
            if !call.input.trim().is_empty() {
                body.push_str(&fenced(
                    &call.input_language,
                    &truncated(&call.input, TOOL_INPUT_LIMIT),
                ));
            }
            if let Some(output) = call.output.as_deref().filter(|o| !o.trim().is_empty()) {
                if !body.is_empty() {
                    body.push_str("\n\n");
                }
                body.push_str(&fenced("", &truncated(output, TOOL_OUTPUT_LIMIT)));
            }
            let icon = if call.failed { "⚠️" } else { "🔧" };
            details(&format!("{icon} {}", call.name), &body)
        }
        Part::Image {
            path: Some(path),
            caption,
        } => {
            let alt = caption.as_deref().map(|c| c.replace(['\n', '[', ']'], " "));
            format!("![{}](<{path}>)", alt.unwrap_or_else(|| "image".into()))
        }
        Part::Image {
            path: None,
            caption: Some(caption),
        } => format!("_🖼 image not saved: {caption}_"),
        Part::Image {
            path: None,
            caption: None,
        } => "_🖼 image not saved_".to_string(),
        Part::Attachment {
            name,
            text: Some(text),
            ..
        } => details(
            &format!("📎 {name}"),
            &fenced("", &truncated(text, ATTACHMENT_LIMIT)),
        ),
        Part::Attachment {
            name,
            text: None,
            path: Some(path),
        } => format!("📎 [{}](<{path}>)", name.replace(['[', ']'], " ")),
        Part::Attachment {
            name,
            text: None,
            path: None,
        } => {
            format!("_📎 {name} (the file itself is not in the export)_")
        }
        Part::Notice(text) => format!("_{}_", text.trim()),
    })
    .filter(|text| !text.is_empty())
}
