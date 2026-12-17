//! Splits a Conversation into Passages: the pieces of prose that get embedded.
//!
//! A Passage is one exchange, the user's prompt plus the assistant's reply
//! text, cut into windows short enough for the model. Thinking, tool calls,
//! images, attachments and notices are left out: they are noisy for "what was
//! this about", and the word index already covers most of them.

use crate::thread::{Part, Role, Thread};

/// Longest Passage, in characters: about the model's 512-token window.
pub const MAX_PASSAGE_CHARS: usize = 1_500;
/// Characters repeated at the start of the next window of a long exchange.
const OVERLAP_CHARS: usize = 200;
/// Passages kept per Conversation, so a marathon Conversation can't swamp
/// the index.
pub const MAX_PASSAGES: usize = 400;

/// The Passages of a Conversation, in order: the title first, then each
/// exchange.
pub fn passages(title: Option<&str>, thread: &Thread) -> Vec<String> {
    let mut passages = Vec::new();
    let title = title.map(str::trim).filter(|title| !title.is_empty());
    let first_prompt = first_user_text(thread);
    if let Some(title) = title
        && !first_prompt.is_some_and(|prompt| prompt.starts_with(title))
    {
        passages.push(title.to_string());
    }
    for exchange in exchanges(thread) {
        passages.extend(windows(&exchange));
        if passages.len() >= MAX_PASSAGES {
            passages.truncate(MAX_PASSAGES);
            break;
        }
    }
    passages
}

fn first_user_text(thread: &Thread) -> Option<&str> {
    thread
        .messages
        .iter()
        .filter(|message| message.role == Role::User)
        .flat_map(|message| &message.parts)
        .find_map(|part| match part {
            Part::Text(text) if !text.trim().is_empty() => Some(text.trim()),
            _ => None,
        })
}

/// Prompt and reply text of each exchange, joined by a blank line.
fn exchanges(thread: &Thread) -> Vec<String> {
    let mut exchanges = Vec::new();
    let mut current = String::new();
    let mut in_reply = false;
    for message in &thread.messages {
        if message.role == Role::User && in_reply {
            exchanges.push(std::mem::take(&mut current));
            in_reply = false;
        }
        for part in &message.parts {
            let Part::Text(text) = part else {
                continue;
            };
            let text = text.trim();
            if text.is_empty() {
                continue;
            }
            if !current.is_empty() {
                current.push_str("\n\n");
            }
            current.push_str(text);
            in_reply |= message.role == Role::Assistant;
        }
    }
    if !current.trim().is_empty() {
        exchanges.push(current);
    }
    exchanges
}

/// Cuts `text` into windows of at most [`MAX_PASSAGE_CHARS`], ending on
/// whitespace where possible, each repeating the last [`OVERLAP_CHARS`] of the
/// one before.
fn windows(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= MAX_PASSAGE_CHARS {
        return vec![text.to_string()];
    }
    let mut windows = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let hard_end = (start + MAX_PASSAGE_CHARS).min(chars.len());
        let end = if hard_end == chars.len() {
            hard_end
        } else {
            let earliest = start + MAX_PASSAGE_CHARS / 2;
            (earliest..hard_end)
                .rev()
                .find(|at| chars[*at].is_whitespace())
                .unwrap_or(hard_end)
        };
        let window: String = chars[start..end].iter().collect();
        let window = window.trim();
        if !window.is_empty() {
            windows.push(window.to_string());
        }
        if end == chars.len() {
            break;
        }
        start = (end.saturating_sub(OVERLAP_CHARS)).max(start + 1);
    }
    windows
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thread::{Message, ToolUse};

    fn text(text: &str) -> Part {
        Part::Text(text.into())
    }

    fn thread(messages: Vec<(Role, Vec<Part>)>) -> Thread {
        Thread {
            messages: messages
                .into_iter()
                .enumerate()
                .map(|(at, (role, parts))| Message {
                    parts,
                    ..Message::new(format!("m{at}"), role, None)
                })
                .collect(),
            ..Thread::default()
        }
    }

    #[test]
    fn each_exchange_joins_prompt_and_reply_text_only() {
        let thread = thread(vec![
            (
                Role::User,
                vec![
                    text("Plan a trip to Gotland"),
                    Part::Attachment {
                        name: "tidtabell.pdf".into(),
                        text: Some("Avgång 07.25".into()),
                        path: None,
                    },
                ],
            ),
            (
                Role::Assistant,
                vec![
                    Part::Thinking("hmm".into()),
                    Part::Tool(ToolUse {
                        name: "web_search".into(),
                        input: "{\"query\": \"färjor\"}".into(),
                        ..ToolUse::default()
                    }),
                    Part::Image {
                        path: None,
                        caption: Some("map".into()),
                    },
                    text("Take the ferry from Nynäshamn."),
                ],
            ),
            (
                Role::User,
                vec![text("Thanks, and back?"), Part::Notice("edited".into())],
            ),
            (Role::Assistant, vec![text("The evening ferry.")]),
        ]);

        assert_eq!(
            passages(Some("Gotland trip"), &thread),
            vec![
                "Gotland trip",
                "Plan a trip to Gotland\n\nTake the ferry from Nynäshamn.",
                "Thanks, and back?\n\nThe evening ferry.",
            ]
        );
    }

    #[test]
    fn a_title_that_is_just_the_first_prompt_is_not_repeated() {
        let thread = thread(vec![(
            Role::User,
            vec![text("Plan a trip to Gotland please")],
        )]);

        assert_eq!(
            passages(Some("Plan a trip to Gotland"), &thread),
            vec!["Plan a trip to Gotland please"]
        );
    }

    #[test]
    fn long_exchanges_are_cut_into_overlapping_windows_on_whitespace() {
        let reply = "ord ".repeat(1_000);
        let thread = thread(vec![
            (Role::User, vec![text("Förklara")]),
            (Role::Assistant, vec![text(&reply)]),
        ]);

        let passages = passages(None, &thread);

        assert!(passages.len() >= 3, "4 000 characters need several windows");
        assert!(
            passages
                .iter()
                .all(|passage| passage.chars().count() <= MAX_PASSAGE_CHARS)
        );
        assert!(
            passages[1..]
                .iter()
                .all(|passage| passage.starts_with("ord"))
        );
        assert!(passages[0].starts_with("Förklara"));
    }

    #[test]
    fn a_conversation_keeps_at_most_max_passages() {
        let messages: Vec<(Role, Vec<Part>)> = (0..MAX_PASSAGES + 50)
            .flat_map(|at| {
                [
                    (Role::User, vec![text(&format!("question {at}"))]),
                    (Role::Assistant, vec![text("answer")]),
                ]
            })
            .collect();

        assert_eq!(passages(None, &thread(messages)).len(), MAX_PASSAGES);
    }
}
