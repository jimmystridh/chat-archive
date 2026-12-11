use chrono::{DateTime, Datelike, Utc};
use std::path::PathBuf;
use unicode_normalization::UnicodeNormalization;

const TITLE_MAX_CHARS: usize = 80;
const UNTITLED: &str = "Untitled";

/// `<YYYY>/<MM>/<YYYY-MM-DD> <title> · <id8>`, relative to a kind's directory.
pub fn dated_dir(created_at: DateTime<Utc>, title: &str, id: &str) -> PathBuf {
    PathBuf::from(format!("{:04}", created_at.year()))
        .join(format!("{:02}", created_at.month()))
        .join(format!(
            "{} {} · {}",
            created_at.format("%Y-%m-%d"),
            safe_title(title),
            short_id(id)
        ))
}

/// `<title> · <id8>`, for things without a date such as Claude projects.
pub fn named_dir(title: &str, id: &str) -> String {
    format!("{} · {}", safe_title(title), short_id(id))
}

/// The last eight hex digits of an id: random even in time-ordered UUIDs.
pub fn short_id(id: &str) -> String {
    let hex: Vec<char> = id.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let digits = if hex.len() >= 8 {
        hex[hex.len() - 8..].iter().collect()
    } else {
        id.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
    };
    digits.to_ascii_lowercase()
}

pub fn safe_title(title: &str) -> String {
    let replaced: String = title
        .nfc()
        .map(|c| {
            if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = collapsed.chars().take(TITLE_MAX_CHARS).collect();
    let trimmed = cut.trim().trim_end_matches('.').trim();
    if trimmed.is_empty() {
        UNTITLED.to_string()
    } else {
        trimmed.to_string()
    }
}

/// A file name for a document inside the archive, keeping its extension.
pub fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned = safe_title(base);
    if cleaned.starts_with('.') {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn short_id_uses_the_random_tail_of_a_uuid() {
        assert_eq!(short_id("0198dba5-2091-733d-ae05-33a6f4c72adf"), "f4c72adf");
    }

    #[test]
    fn titles_keep_swedish_letters_and_drop_path_characters() {
        assert_eq!(
            safe_title("Frysa ägg i 5 år / tips?"),
            "Frysa ägg i 5 år tips"
        );
        assert_eq!(safe_title("  \n "), "Untitled");
        assert_eq!(safe_title("a".repeat(200).as_str()).chars().count(), 80);
    }

    #[test]
    fn decomposed_letters_are_normalised() {
        assert_eq!(safe_title("Go\u{308}ta kanal"), "Göta kanal");
    }

    #[test]
    fn dated_dir_uses_utc_year_month_and_day() {
        let created = Utc.with_ymd_and_hms(2025, 3, 14, 23, 59, 0).unwrap();
        assert_eq!(
            dated_dir(
                created,
                "Planera: Gotland",
                "8b0f1234-aaaa-bbbb-cccc-00009f2c41ab"
            ),
            PathBuf::from("2025/03/2025-03-14 Planera Gotland · 9f2c41ab")
        );
    }

    #[test]
    fn hidden_file_names_are_made_visible() {
        assert_eq!(safe_file_name(".env"), "_.env");
        assert_eq!(safe_file_name("docs/notes.md"), "notes.md");
    }
}
