//! Runs the `ca` binary against a small Archive, as an agent would.

use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const CONVERSATIONS: &str = r#"[
  {"uuid": "0198dba5-2091-733d-ae05-33a6f4c70001", "name": "Gotland trip",
   "created_at": "2025-03-14T08:12:03Z", "updated_at": "2025-03-14T08:12:03Z",
   "chat_messages": [
     {"uuid": "a1", "sender": "human", "created_at": "2025-03-14T08:12:03Z", "text": "",
      "content": [{"type": "text", "text": "Which ferry goes from Nynäshamn to Visby?"}],
      "attachments": [], "files": []},
     {"uuid": "a2", "sender": "assistant", "created_at": "2025-03-14T08:12:04Z", "text": "",
      "content": [{"type": "text", "text": "Destination Gotland runs the ferry from Nynäshamn to Visby."}],
      "attachments": [], "files": []}]},
  {"uuid": "0198dba5-2091-733d-ae05-33a6f4c70002", "name": "Kanelbullar",
   "created_at": "2024-03-13T08:12:03Z", "updated_at": "2024-03-13T08:12:03Z",
   "chat_messages": [
     {"uuid": "b1", "sender": "human", "created_at": "2024-03-13T08:12:03Z", "text": "",
      "content": [{"type": "text", "text": "How do I bake cinnamon buns with cardamom?"}],
      "attachments": [], "files": []},
     {"uuid": "b2", "sender": "assistant", "created_at": "2024-03-13T08:12:04Z", "text": "",
      "content": [{"type": "text", "text": "Knead butter, sugar and cardamom into the dough."}],
      "attachments": [], "files": []}]}
]"#;

const FERRY: &str = "f4c70001";
const BUNS: &str = "f4c70002";

struct Fixture {
    _temp: tempfile::TempDir,
    archive: PathBuf,
    home: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let export = temp.path().join("export");
        fs::create_dir_all(&export).unwrap();
        fs::write(export.join("conversations.json"), CONVERSATIONS).unwrap();
        let fixture = Fixture {
            archive: temp.path().join("archive"),
            home: temp.path().join("home"),
            _temp: temp,
        };
        fixture.ok(&["import", export.to_str().unwrap()]);
        fixture
    }

    fn run(&self, args: &[&str], stdin: Option<&str>) -> std::process::Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ca"))
            .args(args)
            .env("CHAT_ARCHIVE", &self.archive)
            .env("HOME", &self.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.unwrap_or_default().as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        self.ok_with(args, None)
    }

    fn ok_with(&self, args: &[&str], stdin: Option<&str>) -> String {
        let output = self.run(args, stdin);
        assert!(
            output.status.success(),
            "ca {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut all = vec!["--format", "json"];
        all.extend_from_slice(args);
        serde_json::from_str(&self.ok(&all)).unwrap()
    }

    fn listed(&self, args: &[&str]) -> Vec<String> {
        let mut all = vec!["list"];
        all.extend_from_slice(args);
        self.ok(&all)
            .lines()
            .map(|line| line.split_whitespace().next().unwrap().to_string())
            .collect()
    }
}

#[test]
fn list_starts_each_line_with_a_short_id_most_recent_first() {
    let fixture = Fixture::new();

    assert_eq!(fixture.listed(&[]), [FERRY, BUNS]);
    assert_eq!(fixture.listed(&["--reverse"]), [BUNS, FERRY]);
    assert_eq!(fixture.listed(&["--since", "2025-01-01"]), [FERRY]);
    assert_eq!(fixture.listed(&["--title", "KANEL"]), [BUNS]);
}

#[test]
fn show_prints_the_readable_copy_or_the_users_messages_as_json() {
    let fixture = Fixture::new();

    assert!(fixture.ok(&["show", FERRY]).contains("Destination Gotland"));

    let shown = fixture.json(&["show", FERRY, "--user-only"]);
    assert_eq!(shown["title"], "Gotland trip");
    let messages = shown["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0]["role"], "user");
    assert!(messages[0]["text"].as_str().unwrap().contains("Nynäshamn"));
}

#[test]
fn stars_and_labels_take_short_ids_and_piped_listings() {
    let fixture = Fixture::new();

    fixture.ok(&["star", FERRY]);
    assert_eq!(fixture.listed(&["--starred"]), [FERRY]);

    let listing = fixture.ok(&["list"]);
    fixture.ok_with(&["label", "Swedish things", "-"], Some(&listing));
    assert_eq!(
        fixture.listed(&["--label", "swedish-things"]),
        [FERRY, BUNS]
    );

    fixture.ok(&["unlabel", "swedish-things", BUNS]);
    assert_eq!(fixture.listed(&["--label", "swedish-things"]), [FERRY]);
    let labels = fixture.json(&["labels"]);
    assert_eq!(labels[0]["conversations"], 1);

    let unknown = fixture.run(&["list", "--label", "nope"], None);
    assert!(!unknown.status.success());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("swedish-things"));
}

#[test]
fn an_unknown_reference_names_what_it_takes() {
    let fixture = Fixture::new();

    let output = fixture.run(&["show", "deadbeef"], None);

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("short id"));
}

#[test]
fn corpus_writes_batches_oldest_first_with_an_index() {
    let fixture = Fixture::new();
    let out = fixture.home.join("corpus");

    let report = fixture.json(&[
        "corpus",
        "--out",
        out.to_str().unwrap(),
        "--user-only",
        "--batch-chars",
        "10",
    ]);

    assert_eq!(report["batches"], 2, "one conversation per tiny batch");
    let first = read(&out.join("batch-001.md"));
    assert!(first.contains("cinnamon buns"), "oldest first: {first}");
    assert!(!first.contains("Knead"), "user's messages only");
    let index: Value = serde_json::from_str(&read(&out.join("index.json"))).unwrap();
    assert_eq!(index["batches"][1]["conversations"][0]["short_id"], FERRY);

    fixture.ok(&["corpus", FERRY, "--out", out.to_str().unwrap()]);
    assert!(
        !out.join("batch-002.md").exists(),
        "an earlier corpus is replaced"
    );
    assert!(read(&out.join("batch-001.md")).contains("Destination Gotland"));
}

#[test]
fn search_takes_filters_and_prints_short_ids() {
    let fixture = Fixture::new();

    let hits = fixture.ok(&["search", "--exact", "cardamom"]);
    assert!(hits.starts_with(BUNS), "{hits}");

    let filtered = fixture.json(&["search", "--exact", "cardamom", "--since", "2025-01-01"]);
    assert_eq!(filtered.as_array().unwrap().len(), 0);
}

#[test]
fn stats_counts_per_year() {
    let fixture = Fixture::new();

    let years = fixture.json(&["stats", "--by", "year"]);

    assert_eq!(years[0]["period"], "2024");
    assert_eq!(years[1]["total"], 1);
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

const GEMINI_CHAT: &str = "3b9e6c2f0a5d8e41";

fn gemini_entry(body: &str, chat: Option<&str>) -> String {
    let details = chat.map_or(String::new(), |id| {
        let url = format!("https://gemini.google.com/app/{id}");
        format!("<b>Details:</b><br>&emsp;{url}: <a href=\"{url}\">{url}</a><br>")
    });
    format!(
        "<div class=\"outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp\"><div class=\"mdl-grid\"><div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1\">{body}</div><div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1 mdl-typography--text-right\"></div><div class=\"content-cell mdl-cell mdl-cell--12-col mdl-typography--caption\"><b>Products:</b><br>&emsp;Gemini Apps<br>{details}</div></div></div>"
    )
}

/// A loose Takeout folder: one chat with an upload and the image made from
/// it, and an image Takeout doesn't tie to any entry.
fn gemini_takeout(dir: &Path) -> PathBuf {
    let takeout = dir.join("Takeout");
    let folder = takeout.join("My Activity/Gemini Apps");
    fs::create_dir_all(&folder).unwrap();
    let entries = [
        gemini_entry(
            "Prompted\u{a0}Paint it as a watercolour<br>1 generated image.<br>Attached 1 file.<br>-\u{a0}\u{a0}<a href=\"sketch-0123456789abcdef.png\">sketch.png</a><br>14 Mar 2025, 09:12:03 CET<br><p>Here it is.</p>",
            Some(GEMINI_CHAT),
        ),
        gemini_entry(
            "Prompted\u{a0}Which ferry goes to Visby?<br>1 generated image.<br>13 Mar 2025, 09:00:00 CET<br><p>Destination Gotland.</p>",
            Some("0000aaaa1111bbbb"),
        ),
    ];
    fs::write(
        folder.join("My Activity.html"),
        format!("<html><body>{}</body></html>", entries.concat()),
    )
    .unwrap();
    fs::write(
        folder.join("sketch-0123456789abcdef.png"),
        b"\x89PNG sketch",
    )
    .unwrap();
    fs::write(
        folder.join("watermarked_img_1-0123456789abcdef.png"),
        b"\x89PNG watercolour",
    )
    .unwrap();
    fs::write(folder.join("9876-fedcba9876543210.png"), b"\x89PNG ferry").unwrap();
    takeout
}

#[test]
fn a_gemini_takeout_imports_once_and_keeps_files_it_cannot_place() {
    let fixture = Fixture::new();
    let takeout = gemini_takeout(fixture._temp.path());

    let first = fixture.ok(&["import", takeout.to_str().unwrap()]);
    let second = fixture.ok(&["import", takeout.to_str().unwrap()]);

    assert!(first.contains("Gemini export"), "{first}");
    assert!(first.contains("2 added"), "{first}");
    assert!(second.contains("2 unchanged"), "{second}");
    assert_eq!(
        fixture.listed(&["--source", "gemini"]),
        ["0a5d8e41", "1111bbbb"]
    );
    let shown = fixture.ok(&["show", "0a5d8e41"]);
    assert!(shown.contains("## Gemini"), "{shown}");
    assert!(
        shown.contains("watermarked_img_1-0123456789abcdef.png"),
        "{shown}"
    );
    let kept = fixture
        .archive
        .join("_exports/gemini/2025-03-14/Takeout/My Activity/Gemini Apps");
    assert!(kept.join("My Activity.html").is_file());
    assert!(
        kept.join("9876-fedcba9876543210.png").is_file(),
        "an image no entry names is kept with the export"
    );
    assert!(
        !kept.join("sketch-0123456789abcdef.png").exists(),
        "a placed file lives with its conversation only"
    );
}
