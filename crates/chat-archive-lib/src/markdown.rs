//! Building blocks for Readable copies.

use chrono::{DateTime, Utc};

use crate::meta::Incoming;

const TIME_FORMAT: &str = "%Y-%m-%d %H:%M UTC";

pub struct Readable {
    out: String,
}

impl Readable {
    pub fn header(incoming: &Incoming) -> Readable {
        let title = if incoming.title.is_empty() {
            "Untitled"
        } else {
            incoming.title.as_str()
        };
        let mut out = format!("# {title}\n\n");
        out.push_str(&format!(
            "{} · started {} · last activity {} · {} messages\n",
            incoming.source,
            incoming.created_at.format(TIME_FORMAT),
            incoming.updated_at.format(TIME_FORMAT),
            incoming.message_count
        ));
        Readable { out }
    }

    pub fn paragraph(&mut self, text: &str) {
        self.out.push('\n');
        self.out.push_str(text.trim_end());
        self.out.push('\n');
    }

    pub fn message_heading(&mut self, speaker: &str, at: Option<DateTime<Utc>>) {
        match at {
            Some(at) => self.out.push_str(&format!(
                "\n---\n\n## {speaker} · {}\n",
                at.format(TIME_FORMAT)
            )),
            None => self.out.push_str(&format!("\n---\n\n## {speaker}\n")),
        }
    }

    pub fn finish(self) -> String {
        self.out
    }
}

pub fn details(summary: &str, body: &str) -> String {
    format!(
        "<details><summary>{summary}</summary>\n\n{}\n\n</details>",
        body.trim_end()
    )
}

/// A code block whose fence is longer than any backtick run inside it.
pub fn fenced(language: &str, body: &str) -> String {
    let longest_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!("{fence}{language}\n{}\n{fence}", body.trim_end())
}

pub fn block_quote(text: &str) -> String {
    text.lines()
        .map(|line| format!("> {line}").trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn truncated(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!(
        "{kept}\n… ({} more characters in conversation.json)",
        count - limit
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_outgrow_backticks_in_the_body() {
        assert_eq!(fenced("", "a ```b``` c"), "````\na ```b``` c\n````");
    }

    #[test]
    fn truncation_says_how_much_was_cut() {
        assert_eq!(
            truncated("åäöåäö", 3),
            "åäö\n… (3 more characters in conversation.json)"
        );
        assert_eq!(truncated("kort", 10), "kort");
    }
}
