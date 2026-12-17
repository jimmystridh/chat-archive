//! How a Thread reads on screen: a list of blocks, each one row of the
//! thread view. Every Message starts with its speaker and time; a user's
//! prose joins into one bubble, and every other Part is a row of its own so
//! long replies virtualise well. Keys come from the Messages' own keys, so
//! a re-imported Conversation keeps the rows that did not change.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use chat_archive_lib::{Part, Role, Thread};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub key: String,
    /// Index of the Message in the Thread; unused by `Intro`.
    pub message: usize,
    pub kind: BlockKind,
    /// Changes whenever what the block shows changes; rows are rebuilt only then.
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// The Conversation's dates and size, the Source's summary and a note
    /// about hidden Branches.
    Intro,
    /// Who wrote the Message, and when.
    Speaker,
    /// A user Message's prose, joined into one bubble.
    UserText,
    Prose(usize),
    Thinking(usize),
    Tool(usize),
    Image(usize),
    Attachment(usize),
    Notice(usize),
}

impl BlockKind {
    pub fn part(&self) -> Option<usize> {
        match self {
            Self::Prose(i)
            | Self::Thinking(i)
            | Self::Tool(i)
            | Self::Image(i)
            | Self::Attachment(i)
            | Self::Notice(i) => Some(*i),
            Self::Intro | Self::Speaker | Self::UserText => None,
        }
    }
}

pub fn blocks(thread: &Thread) -> Vec<Block> {
    let mut out = vec![Block {
        key: "intro".into(),
        message: 0,
        kind: BlockKind::Intro,
        revision: revision(|h| {
            thread.summary.hash(h);
            thread.other_branch_messages.hash(h);
        }),
    }];
    for (index, message) in thread.messages.iter().enumerate() {
        let block = |kind: BlockKind, key: String, revision: u64| Block {
            key,
            message: index,
            kind,
            revision,
        };
        out.push(block(
            BlockKind::Speaker,
            format!("speaker/{}", message.key),
            revision(|h| {
                message.at.hash(h);
                message.model.hash(h);
            }),
        ));
        let user = message.role == Role::User;
        if user {
            let prose: Vec<&String> = message
                .parts
                .iter()
                .filter_map(|part| match part {
                    Part::Text(text) => Some(text),
                    _ => None,
                })
                .collect();
            if !prose.is_empty() {
                out.push(block(
                    BlockKind::UserText,
                    format!("user/{}", message.key),
                    revision(|h| prose.hash(h)),
                ));
            }
        }
        for (part_index, part) in message.parts.iter().enumerate() {
            let kind = match part {
                Part::Text(_) if user => continue,
                Part::Text(_) => BlockKind::Prose(part_index),
                Part::Thinking(_) => BlockKind::Thinking(part_index),
                Part::Tool(_) => BlockKind::Tool(part_index),
                Part::Image { .. } => BlockKind::Image(part_index),
                Part::Attachment { .. } => BlockKind::Attachment(part_index),
                Part::Notice(_) => BlockKind::Notice(part_index),
            };
            out.push(block(
                kind,
                format!("part/{}/{part_index}", message.key),
                revision(|h| format!("{part:?}").hash(h)),
            ));
        }
    }
    out
}

fn revision(write: impl FnOnce(&mut DefaultHasher)) -> u64 {
    let mut hasher = DefaultHasher::new();
    write(&mut hasher);
    hasher.finish()
}

/// The text a block shows, for find-in-conversation.
pub fn block_text(thread: &Thread, block: &Block) -> String {
    let Some(message) = thread.messages.get(block.message) else {
        return thread.summary.clone().unwrap_or_default();
    };
    let part_text = |part: &Part| -> String {
        match part {
            Part::Text(text) | Part::Thinking(text) | Part::Notice(text) => text.clone(),
            Part::Tool(call) => format!(
                "{}\n{}\n{}",
                call.name,
                call.input,
                call.output.as_deref().unwrap_or_default()
            ),
            Part::Image { caption, .. } => caption.clone().unwrap_or_default(),
            Part::Attachment { name, text, .. } => {
                format!("{name}\n{}", text.as_deref().unwrap_or_default())
            }
        }
    };
    match &block.kind {
        BlockKind::Intro => thread.summary.clone().unwrap_or_default(),
        BlockKind::Speaker => String::new(),
        BlockKind::UserText => message.text(),
        kind => kind
            .part()
            .and_then(|i| message.parts.get(i))
            .map(part_text)
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chat_archive_lib::{Message, ToolUse};

    fn thread() -> Thread {
        let mut question = Message::new("q", Role::User, None);
        question.parts = vec![
            Part::Text("Plan the trip".into()),
            Part::Attachment {
                name: "map.pdf".into(),
                text: None,
                path: None,
            },
        ];
        let mut answer = Message::new("a", Role::Assistant, None);
        answer.parts = vec![
            Part::Thinking("Hmm".into()),
            Part::Tool(ToolUse {
                name: "web_search".into(),
                ..ToolUse::default()
            }),
            Part::Text("Here is a plan".into()),
        ];
        Thread {
            summary: None,
            other_branch_messages: 0,
            messages: vec![question, answer],
        }
    }

    #[test]
    fn each_message_has_a_speaker_and_a_row_per_part() {
        let kinds: Vec<BlockKind> = blocks(&thread()).into_iter().map(|b| b.kind).collect();
        assert_eq!(
            kinds,
            [
                BlockKind::Intro,
                BlockKind::Speaker,
                BlockKind::UserText,
                BlockKind::Attachment(1),
                BlockKind::Speaker,
                BlockKind::Thinking(0),
                BlockKind::Tool(1),
                BlockKind::Prose(2),
            ]
        );
    }

    #[test]
    fn keys_hold_and_revisions_follow_content() {
        let before = blocks(&thread());
        let mut changed = thread();
        changed.messages[1].parts[2] = Part::Text("A better plan".into());
        let after = blocks(&changed);
        let keys = |blocks: &[Block]| blocks.iter().map(|b| b.key.clone()).collect::<Vec<_>>();
        assert_eq!(keys(&before), keys(&after));
        assert_eq!(before[2], after[2], "the question is untouched");
        assert_ne!(before[7].revision, after[7].revision);
        assert_eq!(block_text(&changed, &after[7]), "A better plan");
    }
}
