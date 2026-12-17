use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Claude,
    #[serde(rename = "chatgpt")]
    ChatGpt,
    Gemini,
}

impl Source {
    pub const ALL: [Source; 3] = [Source::Claude, Source::ChatGpt, Source::Gemini];

    pub fn dir_name(self) -> &'static str {
        match self {
            Source::Claude => "claude",
            Source::ChatGpt => "chatgpt",
            Source::Gemini => "gemini",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Source::Claude => "Claude.ai",
            Source::ChatGpt => "ChatGPT",
            Source::Gemini => "Gemini",
        }
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Conversation,
    DesignChat,
}

impl Kind {
    pub const ALL: [Kind; 2] = [Kind::Conversation, Kind::DesignChat];

    pub fn dir_name(self) -> &'static str {
        match self {
            Kind::Conversation => "conversations",
            Kind::DesignChat => "design-chats",
        }
    }
}

/// The small summary stored next to each Conversation's raw data.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub format: u32,
    pub source: Source,
    pub kind: Kind,
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub message_count: usize,
    /// The Source account the Conversation belongs to, when the Export says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub content_hash: String,
    pub exported_at: DateTime<Utc>,
    pub imported_at: DateTime<Utc>,
    pub imported_from: String,
}

/// Where an Import's data came from.
#[derive(Debug, Clone)]
pub struct Provenance {
    /// When the Source made the Export.
    pub exported_at: DateTime<Utc>,
    /// The Export's folder inside the Archive, e.g. `_exports/claude/2026-12-10`.
    pub imported_from: String,
    pub imported_at: DateTime<Utc>,
}

/// Decides between two copies of the same thing: the later change wins, and
/// on a tie the later Export, whose format is usually richer.
pub fn is_newer(
    incoming: (Option<DateTime<Utc>>, DateTime<Utc>),
    stored: (Option<DateTime<Utc>>, DateTime<Utc>),
) -> bool {
    incoming > stored
}

/// A Conversation read from an Export, ready to be stored.
#[derive(Debug, Clone)]
pub struct Incoming {
    pub source: Source,
    pub kind: Kind,
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub message_count: usize,
    pub account: Option<String>,
    pub raw: serde_json::Value,
}
