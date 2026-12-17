//! Gemini's Google Takeout export: the "My Activity" page for Gemini Apps, an
//! HTML list of activity entries, newest first, with uploaded and generated
//! files beside it. There is no conversation data as such: each entry links to
//! the chat it happened in, which is how entries are grouped into
//! Conversations. A Canvas is logged without a link, so each one becomes a
//! Conversation of its own. Entries that link nowhere (feedback, settings)
//! are left out; they stay in the kept Export.
//!
//! A Conversation's raw data is its entries' HTML exactly as the page had it,
//! oldest first, so better readings of the page can be had by re-rendering.

use chrono::{DateTime, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;

use crate::error::{Error, Result};
use crate::fsutil::sha256_hex;
use crate::meta::{Incoming, Kind, Source};
use crate::thread::{Message, Part, Role, Thread, to_markdown};

const ACTIVITY_KEY: &str = "activity";
const ENTRY_START: &str = r#"<div class="outer-cell"#;
const BODY_START: &str = r#"mdl-typography--body-1">"#;
const BODY_END: &str = r#"</div><div class="content-cell"#;
const CAPTION_START: &str = r#"mdl-typography--caption">"#;
const CHAT_LINK: &str = r#"href="https://gemini.google.com/"#;
const PROMPTED: &str = "Prompted";
const CANVAS: &str = "Created Gemini Canvas titled";
const CANVAS_ID_PREFIX: &str = "canvas-";
const TITLE_MAX_CHARS: usize = 80;
/// Takeout names every file an entry holds `<name>-<16 hex digits>.<ext>`,
/// the digits being the same for all of that entry's files.
const ENTRY_SUFFIX_DIGITS: usize = 16;
const IMAGE_EXTENSIONS: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];

static MARKDOWN: LazyLock<htmd::HtmlToMarkdown> = LazyLock::new(|| {
    htmd::HtmlToMarkdown::builder()
        .options(htmd::options::Options {
            bullet_list_marker: htmd::options::BulletListMarker::Dash,
            hr_style: htmd::options::HrStyle::Dashes,
            ul_bullet_spacing: 1,
            ol_number_spacing: 1,
            ..Default::default()
        })
        .build()
});

/// Whether an HTML file is a Takeout "My Activity" page.
pub fn is_activity_page(html: &str) -> bool {
    html.contains(ENTRY_START) && html.contains(BODY_START)
}

/// Each entry's HTML, in page order.
pub fn page_entries(page: &str) -> Vec<String> {
    let mut entries = Vec::new();
    let mut at = 0;
    while let Some(found) = page[at..].find(ENTRY_START) {
        let start = at + found;
        let end = closing_div_end(page, start).unwrap_or(page.len());
        entries.push(page[start..end].to_string());
        at = end;
    }
    entries
}

/// Where the `<div>` opening at `start` closes, counting nested divs.
fn closing_div_end(html: &str, start: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut at = start;
    loop {
        let open = html[at..].find("<div").map(|i| at + i);
        let close = html[at..].find("</div>").map(|i| at + i);
        match (open, close) {
            (Some(open), Some(close)) if open < close => {
                depth += 1;
                at = open + "<div".len();
            }
            (_, Some(close)) => {
                depth = depth.checked_sub(1)?;
                at = close + "</div>".len();
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => return None,
        }
    }
}

/// Groups entries into raw Conversations: one per chat, one per Canvas.
pub fn conversations(entries: &[String]) -> Vec<Value> {
    let mut chats: BTreeMap<String, BTreeMap<EntryKey, String>> = BTreeMap::new();
    let mut canvases = Vec::new();
    for html in entries {
        let Some(entry) = Entry::parse(html) else {
            continue;
        };
        if let Some(chat) = &entry.chat {
            chats
                .entry(chat.clone())
                .or_default()
                .entry(entry.key())
                .or_insert_with(|| html.clone());
        } else if entry.action == CANVAS {
            let id = canvas_id(&entry);
            canvases.push(raw(&id, None, [html.clone()]));
        }
    }
    let mut found: Vec<Value> = chats
        .into_iter()
        .map(|(id, entries)| raw(&id, Some(&chat_url(&id)), entries.into_values()))
        .collect();
    found.extend(canvases);
    found
}

fn raw(id: &str, url: Option<&str>, entries: impl IntoIterator<Item = String>) -> Value {
    let mut value = json!({ "id": id });
    if let Some(url) = url {
        value["url"] = json!(url);
    }
    value[ACTIVITY_KEY] = json!(entries.into_iter().collect::<Vec<_>>());
    value
}

pub fn chat_url(id: &str) -> String {
    format!("https://gemini.google.com/app/{id}")
}

pub fn is_canvas(id: &str) -> bool {
    id.starts_with(CANVAS_ID_PREFIX)
}

fn canvas_id(entry: &Entry) -> String {
    let when = entry.at.map(|at| at.to_rfc3339()).unwrap_or_default();
    let hash = sha256_hex(format!("{when}\n{}", entry.text).as_bytes());
    format!("{CANVAS_ID_PREFIX}{}", &hash[..16])
}

pub fn looks_like(raw: &Value) -> bool {
    raw.get(ACTIVITY_KEY).is_some_and(Value::is_array)
}

fn activity(raw: &Value) -> impl Iterator<Item = &str> {
    raw.get(ACTIVITY_KEY)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// Joins the entries of two copies of a Conversation, so that activity
/// Google has since deleted (it keeps Gemini activity for a limited time)
/// is never lost. Where both hold an entry, `later`'s copy wins.
pub fn merge(earlier: &Value, later: &Value) -> Value {
    let mut entries: BTreeMap<EntryKey, String> = BTreeMap::new();
    for raw in [earlier, later] {
        for html in activity(raw) {
            if let Some(entry) = Entry::parse(html) {
                entries.insert(entry.key(), html.to_string());
            }
        }
    }
    let mut merged = later.clone();
    merged[ACTIVITY_KEY] = json!(entries.into_values().collect::<Vec<_>>());
    merged
}

pub fn parse(raw: Value) -> Result<Incoming> {
    let id = raw
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::Invalid("a Gemini conversation has no id".into()))?
        .to_string();
    let entries = parse_entries(&raw);
    let times = entries.iter().filter_map(|e| e.at);
    let created_at = times
        .clone()
        .min()
        .ok_or_else(|| Error::Invalid(format!("Gemini conversation {id} has no dated activity")))?;
    let updated_at = times.max().unwrap_or(created_at);
    let title = title(&id, &entries);
    let message_count = build_thread(&entries, &HashMap::new()).messages.len();
    Ok(Incoming {
        source: Source::Gemini,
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

fn parse_entries(raw: &Value) -> Vec<Entry> {
    let mut entries: Vec<Entry> = activity(raw).filter_map(Entry::parse).collect();
    entries.sort_by_key(|entry| entry.at);
    entries
}

fn title(id: &str, entries: &[Entry]) -> String {
    let first_line = |text: &str| {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.chars().take(TITLE_MAX_CHARS).collect::<String>())
    };
    if is_canvas(id) {
        return entries
            .first()
            .and_then(|entry| first_line(&entry.text))
            .unwrap_or_else(|| "Untitled Canvas".into());
    }
    entries
        .iter()
        .filter(|entry| entry.action == PROMPTED)
        .find_map(|entry| first_line(&entry.text))
        .unwrap_or_default()
}

/// The files the Conversation shows, among `available` (file names in an
/// Export, or the ids of files already saved with the Conversation).
pub fn file_ids(raw: &Value, available: &BTreeSet<String>) -> BTreeSet<String> {
    parse_entries(raw)
        .iter()
        .flat_map(|entry| entry.files(available))
        .map(|file| file.id)
        .collect()
}

pub fn render(incoming: &Incoming, files: &HashMap<String, String>) -> String {
    to_markdown(incoming, &thread(incoming, files))
}

/// The Conversation's entries as Messages; `files` maps file ids to paths
/// inside the Conversation's folder.
pub fn thread(incoming: &Incoming, files: &HashMap<String, String>) -> Thread {
    build_thread(&parse_entries(&incoming.raw), files)
}

fn build_thread(entries: &[Entry], files: &HashMap<String, String>) -> Thread {
    let available: BTreeSet<String> = files.keys().cloned().collect();
    let mut messages = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let key = entry
            .at
            .map_or_else(|| index.to_string(), |at| at.timestamp().to_string());
        let found = entry.files(&available);
        let file_part = |file: &EntryFile| file_part(file, files);
        match entry.action.as_str() {
            PROMPTED => {
                let mut prompt = Message::new(format!("{key}-prompt"), Role::User, entry.at);
                if !entry.text.trim().is_empty() {
                    prompt.parts.push(Part::Text(entry.text.trim().to_string()));
                }
                prompt.parts.extend(
                    found
                        .iter()
                        .filter(|file| file.uploaded.is_some())
                        .map(file_part),
                );
                messages.push(prompt);
                let mut reply = Message::new(format!("{key}-reply"), Role::Assistant, entry.at);
                if let Some(text) = response_markdown(&entry.response_html) {
                    reply.parts.push(Part::Text(text));
                }
                let generated: Vec<&EntryFile> = found
                    .iter()
                    .filter(|file| file.uploaded.is_none())
                    .collect();
                reply
                    .parts
                    .extend(generated.iter().map(|file| file_part(file)));
                let unmatched = entry.generated.saturating_sub(generated.len());
                if unmatched > 0 {
                    reply.parts.push(Part::Notice(unmatched_notice(unmatched)));
                }
                if !reply.parts.is_empty() {
                    messages.push(reply);
                }
            }
            CANVAS => {
                let mut canvas = Message::new(key, Role::Assistant, entry.at);
                canvas.parts.push(Part::Notice(format!(
                    "Gemini Canvas: {}",
                    non_empty(&entry.text).unwrap_or("untitled")
                )));
                if let Some(content) = non_empty(&entry.details) {
                    canvas.parts.push(Part::Text(content.to_string()));
                }
                messages.push(canvas);
            }
            action => {
                let mut note = Message::new(key, Role::Assistant, entry.at);
                let what = [action, entry.text.trim()].join(" ");
                note.parts.push(Part::Notice(what.trim().to_string()));
                messages.push(note);
            }
        }
    }
    Thread {
        messages,
        ..Thread::default()
    }
}

fn file_part(file: &EntryFile, files: &HashMap<String, String>) -> Part {
    let path = files.get(&file.id).cloned();
    let name = file.uploaded.clone().unwrap_or_else(|| file.id.clone());
    if is_image(&file.id) {
        Part::Image {
            path,
            caption: Some(name),
        }
    } else {
        Part::Attachment {
            name,
            text: None,
            path,
        }
    }
}

fn unmatched_notice(count: usize) -> String {
    let files = if count == 1 { "file" } else { "files" };
    format!(
        "{count} generated {files} not found: the export has none, or doesn't say which of its files they are"
    )
}

fn non_empty(text: &str) -> Option<&str> {
    Some(text.trim()).filter(|t| !t.is_empty())
}

fn response_markdown(html: &str) -> Option<String> {
    let markdown = MARKDOWN
        .convert(html)
        .map(|markdown| without_needless_ampersand_escapes(&markdown))
        .unwrap_or_else(|_| plain_text(html));
    non_empty(&markdown).map(str::to_string)
}

/// The converter writes every `&` as `\&`, which Markdown only needs before
/// something that reads as an entity (`&amp;`); outside code, drops the rest.
fn without_needless_ampersand_escapes(markdown: &str) -> String {
    let mut out = String::with_capacity(markdown.len());
    let mut in_fence = false;
    for line in markdown.split_inclusive('\n') {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if in_fence || !line.contains("\\&") {
            out.push_str(line);
            continue;
        }
        let mut in_code_span = false;
        let mut rest = line;
        while let Some(at) = rest.find(['`', '\\']) {
            out.push_str(&rest[..at]);
            rest = &rest[at..];
            if rest.starts_with('`') {
                in_code_span = !in_code_span;
                out.push('`');
                rest = &rest[1..];
            } else if !in_code_span
                && let Some(after) = rest.strip_prefix("\\&")
                && !starts_like_entity(after)
            {
                out.push('&');
                rest = after;
            } else {
                let length = rest.chars().take(2).map(char::len_utf8).sum();
                out.push_str(&rest[..length]);
                rest = &rest[length..];
            }
        }
        out.push_str(rest);
    }
    out
}

fn starts_like_entity(text: &str) -> bool {
    let name_length = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '#'))
        .unwrap_or(text.len());
    name_length > 0 && text[name_length..].starts_with(';')
}

fn is_image(name: &str) -> bool {
    extension(name).is_some_and(|ext| IMAGE_EXTENSIONS.contains(&ext.to_ascii_lowercase().as_str()))
}

fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty()
        && !ext.is_empty()
        && ext.len() <= 5
        && ext.chars().all(|c| c.is_ascii_alphanumeric()))
    .then_some(ext)
}

/// One activity entry, read from its HTML.
#[derive(Debug)]
struct Entry {
    at: Option<DateTime<Utc>>,
    /// What happened: "Prompted", "Created Gemini Canvas titled", …
    action: String,
    /// The prompt, or the Canvas's title.
    text: String,
    /// More text before the date: a Canvas's content.
    details: String,
    /// Uploaded files: the link as written and the name the user gave it.
    uploads: Vec<(String, String)>,
    /// How many images and videos Gemini says it generated.
    generated: usize,
    response_html: String,
    /// The id in the chat's link, when the entry has one.
    chat: Option<String>,
}

/// Identifies an entry across Exports.
type EntryKey = (Option<DateTime<Utc>>, String, String);

/// A file an entry shows: one the user uploaded (with its name) or one Gemini generated.
#[derive(Debug, PartialEq)]
struct EntryFile {
    id: String,
    uploaded: Option<String>,
}

impl Entry {
    fn parse(html: &str) -> Option<Entry> {
        let body_start = html.find(BODY_START)? + BODY_START.len();
        let body_end = html[body_start..]
            .find(BODY_END)
            .map_or(html.len(), |i| body_start + i);
        let body = &html[body_start..body_end];
        let lines: Vec<&str> = body.split("<br>").collect();
        let date_line = (1..lines.len()).find(|&i| parse_time(lines[i]).is_some());
        let head = &lines[..date_line.unwrap_or(lines.len())];
        let (action, text) = match head.first()?.split_once('\u{a0}') {
            Some((action, text)) => (action.trim(), text),
            None => (head[0].trim(), ""),
        };
        let mut entry = Entry {
            at: date_line.and_then(|i| parse_time(lines[i])),
            action: plain_text(action),
            text: plain_text(text),
            details: String::new(),
            uploads: Vec::new(),
            generated: 0,
            response_html: date_line
                .map(|i| lines[i + 1..].join("<br>"))
                .unwrap_or_default(),
            chat: chat_id(&html[body_end..]),
        };
        let mut details = Vec::new();
        let mut listing_uploads = false;
        for line in &head[1..] {
            let plain = plain_text(line);
            if let Some(count) = generated_count(&plain) {
                entry.generated += count;
            } else if is_upload_count(&plain) {
                listing_uploads = true;
            } else if listing_uploads && let Some(upload) = upload_link(line) {
                entry.uploads.push(upload);
            } else {
                details.push(plain);
            }
        }
        let details = details.join("\n");
        if entry.action == PROMPTED {
            if !details.is_empty() {
                entry.text = format!("{}\n{details}", entry.text);
            }
        } else {
            entry.details = details;
        }
        Some(entry)
    }

    fn key(&self) -> EntryKey {
        (self.at, self.action.clone(), self.text.clone())
    }

    /// Uploads first, then the files Gemini generated: the other files in
    /// `available` named with the same entry suffix as the uploads.
    fn files(&self, available: &BTreeSet<String>) -> Vec<EntryFile> {
        let mut found: Vec<EntryFile> = Vec::new();
        for (link, name) in &self.uploads {
            if let Some(id) = find_file(link, available)
                && !found.iter().any(|f| f.id == *id)
            {
                found.push(EntryFile {
                    id: id.clone(),
                    uploaded: Some(name.clone()),
                });
            }
        }
        let suffixes: BTreeSet<&str> = self
            .uploads
            .iter()
            .filter_map(|(link, _)| entry_suffix(link))
            .collect();
        if self.generated > 0 && !suffixes.is_empty() {
            for name in available {
                if entry_suffix(name).is_some_and(|s| suffixes.contains(s))
                    && !found.iter().any(|f| f.id == *name)
                {
                    found.push(EntryFile {
                        id: name.clone(),
                        uploaded: None,
                    });
                }
            }
        }
        found
    }
}

fn chat_id(caption: &str) -> Option<String> {
    let caption = &caption[caption.find(CAPTION_START)?..];
    let link_start = caption.find(CHAT_LINK)? + CHAT_LINK.len();
    let link = &caption[link_start..];
    let link = &link[..link.find('"')?];
    let path = link.split(['?', '#']).next().unwrap_or_default();
    let id = path.trim_end_matches('/').rsplit('/').next()?;
    (path.contains('/') && !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| id.to_string())
}

fn generated_count(line: &str) -> Option<usize> {
    let (count, rest) = line.trim().split_once(' ')?;
    let kind = rest.strip_prefix("generated ")?.trim_end_matches('.');
    matches!(kind, "image" | "images" | "video" | "videos").then(|| count.parse().ok())?
}

fn is_upload_count(line: &str) -> bool {
    let line = line.trim().trim_end_matches('.');
    line.strip_prefix("Attached ")
        .and_then(|rest| rest.split_once(' '))
        .is_some_and(|(count, noun)| {
            count.parse::<usize>().is_ok() && matches!(noun, "file" | "files")
        })
}

/// `- <a href="x-0123456789abcdef.jpg">x.jpg</a>`: the link and the shown name.
fn upload_link(line: &str) -> Option<(String, String)> {
    let line = line.trim_start_matches(['-', ' ', '\u{a0}']);
    let rest = line.strip_prefix("<a href=\"")?;
    let (href, rest) = rest.split_once('"')?;
    let name = rest.split_once('>')?.1.split_once("</a>")?.0;
    (!href.contains("://")).then(|| (percent_decode(&decode_entities(href)), plain_text(name)))
}

/// The file a link names. Takeout sometimes drops the extension from the
/// file itself, or changes its case.
fn find_file<'a>(link: &str, available: &'a BTreeSet<String>) -> Option<&'a String> {
    if let Some(found) = available.get(link) {
        return Some(found);
    }
    let stem = extension(link).map(|ext| &link[..link.len() - ext.len() - 1]);
    if let Some(found) = stem.and_then(|stem| available.get(stem)) {
        return Some(found);
    }
    available
        .iter()
        .find(|name| name.eq_ignore_ascii_case(link))
}

/// The 16 hex digits after the last `-`, before any `_<n>` and extension.
fn entry_suffix(name: &str) -> Option<&str> {
    let stem = extension(name).map_or(name, |ext| &name[..name.len() - ext.len() - 1]);
    let tail = stem.rsplit_once('-')?.1;
    let digits = tail.split_once('_').map_or(tail, |(digits, _)| digits);
    (digits.len() == ENTRY_SUFFIX_DIGITS && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(digits)
}

/// Text with tags removed and entities decoded; line breaks kept.
fn plain_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(open) = rest.find('<') {
        out.push_str(&decode_entities(&rest[..open]));
        match rest[open..].find('>') {
            Some(close) => rest = &rest[open + close + 1..],
            None => break,
        }
    }
    if !rest.starts_with('<') {
        out.push_str(&decode_entities(rest));
    }
    out.replace('\u{a0}', " ")
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest[1..]
            .find(';')
            .filter(|&end| end <= 10)
            .and_then(|end| {
                let name = &rest[1..=end];
                let char = match name {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some('\u{a0}'),
                    "emsp" => Some('\u{2003}'),
                    _ => name
                        .strip_prefix("#x")
                        .or_else(|| name.strip_prefix("#X"))
                        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                        .or_else(|| name.strip_prefix('#').and_then(|n| n.parse().ok()))
                        .and_then(char::from_u32),
                }?;
                Some((char, end + 2))
            });
        match decoded {
            Some((char, length)) => {
                out.push(char);
                rest = &rest[length..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes
            .get(i + 1..i + 3)
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[i], hex) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}

/// `3 Mar 2026, 14:05:09 CET` (or the US order, `Mar 3, 2026, 2:05:09 PM CET`).
/// The zone abbreviation is read as written.
fn parse_time(line: &str) -> Option<DateTime<Utc>> {
    let line = line.replace(['\u{a0}', '\u{202f}'], " ");
    let (local, zone) = line.trim().rsplit_once(' ')?;
    let offset = zone_offset(zone)?;
    let local = local.replace("Sept ", "Sep ");
    let naive = ["%d %b %Y, %H:%M:%S", "%b %d, %Y, %I:%M:%S %p"]
        .iter()
        .find_map(|format| NaiveDateTime::parse_from_str(&local, format).ok())?;
    let zone = FixedOffset::east_opt(offset)?;
    zone.from_local_datetime(&naive)
        .single()
        .map(|at| at.with_timezone(&Utc))
}

/// Seconds east of UTC for the zone names Takeout writes.
fn zone_offset(zone: &str) -> Option<i32> {
    const HOUR: i32 = 3600;
    let hours = match zone {
        "UTC" | "GMT" | "WET" | "Z" => 0,
        "BST" | "IST" | "WEST" | "CET" | "MET" => 1,
        "CEST" | "MEST" | "EET" | "SAST" => 2,
        "EEST" | "MSK" | "TRT" => 3,
        "GST" => 4,
        "PKT" => 5,
        "ICT" | "WIB" => 7,
        "HKT" | "SGT" | "AWST" | "PHT" => 8,
        "JST" | "KST" => 9,
        "AEST" => 10,
        "AEDT" => 11,
        "NZST" => 12,
        "NZDT" => 13,
        "AST" => -4,
        "EDT" => -4,
        "EST" | "CDT" => -5,
        "CST" | "MDT" => -6,
        "MST" | "PDT" => -7,
        "PST" | "AKDT" => -8,
        "AKST" => -9,
        "HST" => -10,
        _ => return utc_offset(zone),
    };
    Some(hours * HOUR)
}

/// `GMT+01:00`, `UTC-5`, `GMT+0530`.
fn utc_offset(zone: &str) -> Option<i32> {
    let rest = zone
        .strip_prefix("GMT")
        .or_else(|| zone.strip_prefix("UTC"))?;
    let sign = match rest.chars().next()? {
        '+' => 1,
        '-' => -1,
        _ => return None,
    };
    let digits: String = rest[1..].chars().filter(char::is_ascii_digit).collect();
    let (hours, minutes) = match digits.len() {
        1 | 2 => (digits.parse::<i32>().ok()?, 0),
        3 | 4 => (
            digits[..digits.len() - 2].parse::<i32>().ok()?,
            digits[digits.len() - 2..].parse::<i32>().ok()?,
        ),
        _ => return None,
    };
    Some(sign * (hours * 3600 + minutes * 60))
}

/// When Google made a Takeout, from its archive's name:
/// `takeout-20260301T120000Z-1-001.zip`.
pub fn takeout_time(file_name: &str) -> Option<DateTime<Utc>> {
    let stamp = file_name.strip_prefix("takeout-")?.get(..16)?;
    NaiveDateTime::parse_from_str(stamp, "%Y%m%dT%H%M%SZ")
        .ok()
        .map(|naive| naive.and_utc())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn entry(body: &str, chat: Option<&str>) -> String {
        let details = chat.map_or(String::new(), |id| {
            format!(
                r#"<b>Details:</b><br>&emsp;https://gemini.google.com/app/{id}: <a href="https://gemini.google.com/app/{id}">https://gemini.google.com/app/{id}</a><br>"#
            )
        });
        format!(
            r#"<div class="outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp"><div class="mdl-grid"><div class="header-cell mdl-cell mdl-cell--12-col"><p class="mdl-typography--title">Gemini Apps<br></p></div><div class="content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1">{body}</div><div class="content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1 mdl-typography--text-right"></div><div class="content-cell mdl-cell mdl-cell--12-col mdl-typography--caption"><b>Products:</b><br>&emsp;Gemini Apps<br>{details}<b>Why is this here?</b><br>&emsp;Gemini Apps Activity.</div></div></div>"#
        )
    }

    pub(crate) fn page(entries: &[String]) -> String {
        format!(
            r#"<html><head><title>My Activity</title></head><body><div class="mdl-grid">{}</div></body></html>"#,
            entries.concat()
        )
    }

    const CHAT: &str = "3b9e6c2f0a5d8e41";

    fn gotland_page() -> String {
        page(&[
            entry(
                "Prompted\u{a0}and on the way back?<br>14 Mar 2025, 09:40:51 CET<br><p>Take the <strong>evening</strong> ferry.</p>",
                Some(CHAT),
            ),
            entry(
                "Gave feedback: Good response<br>14 Mar 2025, 09:40:00 CET<br>",
                None,
            ),
            entry(
                "Prompted\u{a0}plan a trip to Gotland\n&quot;by ferry&quot;<br>1 generated image.<br>Attached 1 file.<br>-\u{a0}\u{a0}<a href=\"tidtabell%20v2-0123456789abcdef.jpg\">tidtabell v2.jpg</a><br>14 Mar 2025, 09:12:03 CET<br><p>Here is a plan:</p>\n<ul>\n<li>Day 1</li>\n</ul>",
                Some(CHAT),
            ),
            entry(
                "Created Gemini Canvas titled\u{a0}Packlista<br># Packlista\n- pass<br>15 Mar 2025, 10:00:00 CET<br>",
                None,
            ),
        ])
    }

    #[test]
    fn groups_entries_by_chat_and_keeps_canvases_apart() {
        let found = conversations(&page_entries(&gotland_page()));

        assert_eq!(found.len(), 2, "the feedback entry links nowhere");
        assert_eq!(found[0]["id"], CHAT);
        assert_eq!(found[0]["url"], chat_url(CHAT));
        assert_eq!(found[0][ACTIVITY_KEY].as_array().unwrap().len(), 2);
        assert!(is_canvas(found[1]["id"].as_str().unwrap()));
    }

    #[test]
    fn reads_a_chat_oldest_first() {
        let raw = conversations(&page_entries(&gotland_page())).remove(0);

        let incoming = parse(raw).unwrap();

        assert_eq!(incoming.title, "plan a trip to Gotland");
        assert_eq!(
            incoming.created_at.to_rfc3339(),
            "2025-03-14T08:12:03+00:00"
        );
        assert_eq!(
            incoming.updated_at.to_rfc3339(),
            "2025-03-14T08:40:51+00:00"
        );
        assert_eq!(incoming.message_count, 4);
        let thread = thread(&incoming, &HashMap::new());
        assert_eq!(
            thread.messages[0].text(),
            "plan a trip to Gotland\n\"by ferry\""
        );
        assert_eq!(thread.messages[1].text(), "Here is a plan:\n\n- Day 1");
        assert_eq!(thread.messages[3].text(), "Take the **evening** ferry.");
    }

    #[test]
    fn links_uploads_and_the_images_generated_with_them() {
        let raw = conversations(&page_entries(&gotland_page())).remove(0);
        let available: BTreeSet<String> = [
            "tidtabell v2-0123456789abcdef.jpg",
            "watermarked_img_123-0123456789abcdef.png",
            "someone else-fedcba9876543210.png",
        ]
        .map(String::from)
        .into();

        let ids = file_ids(&raw, &available);

        assert_eq!(
            ids,
            BTreeSet::from([
                "tidtabell v2-0123456789abcdef.jpg".to_string(),
                "watermarked_img_123-0123456789abcdef.png".to_string(),
            ])
        );
        let files: HashMap<String, String> = ids
            .iter()
            .map(|id| (id.clone(), format!("files/{id}/{id}")))
            .collect();
        let incoming = parse(raw).unwrap();
        let thread = thread(&incoming, &files);
        assert_eq!(
            thread.messages[0].parts[1],
            Part::Image {
                path: Some(
                    "files/tidtabell v2-0123456789abcdef.jpg/tidtabell v2-0123456789abcdef.jpg"
                        .into()
                ),
                caption: Some("tidtabell v2.jpg".into()),
            }
        );
        assert!(matches!(
            thread.messages[1].parts.last(),
            Some(Part::Image { path: Some(path), caption: _ }) if path.contains("watermarked_img_123")
        ));
    }

    #[test]
    fn says_when_generated_images_cannot_be_found() {
        let raw = conversations(&page_entries(&gotland_page())).remove(0);
        let incoming = parse(raw).unwrap();

        let thread = thread(&incoming, &HashMap::new());

        assert!(matches!(
            thread.messages[1].parts.last(),
            Some(Part::Notice(notice)) if notice.starts_with("1 generated file not found")
        ));
    }

    #[test]
    fn a_canvas_is_a_conversation_of_its_own() {
        let raw = conversations(&page_entries(&gotland_page())).remove(1);

        let incoming = parse(raw).unwrap();

        assert_eq!(incoming.title, "Packlista");
        let thread = thread(&incoming, &HashMap::new());
        assert_eq!(thread.messages.len(), 1);
        assert_eq!(thread.messages[0].text(), "# Packlista\n- pass");
    }

    #[test]
    fn merging_keeps_entries_google_has_since_deleted() {
        let all = conversations(&page_entries(&gotland_page())).remove(0);
        let newest_only = conversations(&page_entries(&page(&[entry(
            "Prompted\u{a0}and on the way back?<br>14 Mar 2025, 09:40:51 CET<br><p>Take the morning ferry.</p>",
            Some(CHAT),
        )])))
        .remove(0);

        let merged = merge(&all, &newest_only);

        let thread = thread(&parse(merged.clone()).unwrap(), &HashMap::new());
        assert_eq!(thread.messages.len(), 4);
        assert_eq!(thread.messages[3].text(), "Take the morning ferry.");
        assert_eq!(
            merge(&merged, &newest_only),
            merged,
            "merging is idempotent"
        );
    }

    #[test]
    fn reads_takeout_times() {
        let at = |text| parse_time(text).map(|t| t.to_rfc3339());
        assert_eq!(
            at("3 Mar 2026, 14:05:09 CET").unwrap(),
            "2026-03-03T13:05:09+00:00"
        );
        assert_eq!(
            at("14 Sept 2025, 18:30:00 CEST").unwrap(),
            "2025-09-14T16:30:00+00:00"
        );
        assert_eq!(
            at("Mar 3, 2026, 2:05:09\u{202f}PM PST").unwrap(),
            "2026-03-03T22:05:09+00:00"
        );
        assert_eq!(
            at("3 Mar 2026, 14:05:09 GMT+05:30").unwrap(),
            "2026-03-03T08:35:09+00:00"
        );
        assert_eq!(at("1 generated image."), None);
        assert_eq!(
            takeout_time("takeout-20260301T120000Z-1-001.zip")
                .unwrap()
                .to_rfc3339(),
            "2026-03-01T12:00:00+00:00"
        );
    }

    #[test]
    fn finds_files_whose_extension_takeout_dropped() {
        let available: BTreeSet<String> =
            ["2026-03-02T08-15-00-000+0100-b1c4e7a2d93f6058".to_string()].into();
        assert_eq!(
            find_file(
                "2026-03-02T08-15-00-000+0100-b1c4e7a2d93f6058.m4a",
                &available
            )
            .unwrap(),
            "2026-03-02T08-15-00-000+0100-b1c4e7a2d93f6058"
        );
        assert_eq!(entry_suffix("image-12345.png"), None);
        assert_eq!(
            entry_suffix("x-b1c4e7a2d93f6058_1.avif"),
            Some("b1c4e7a2d93f6058")
        );
    }

    #[test]
    fn ampersands_are_only_escaped_where_markdown_needs_it() {
        assert_eq!(
            without_needless_ampersand_escapes(
                "Q\\&A [x](https://y?a=1\\&b=2) \\&amp; `c \\& d`\n```\n\\&\n```\n"
            ),
            "Q&A [x](https://y?a=1&b=2) \\&amp; `c \\& d`\n```\n\\&\n```\n"
        );
    }

    #[test]
    fn decodes_entities_and_drops_tags() {
        assert_eq!(
            plain_text("a &amp; b&#39;s <a href=\"x\">link</a>&nbsp;&#x1F600; &unknown;"),
            "a & b's link 😀 &unknown;"
        );
    }
}
