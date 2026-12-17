//! The demo Archive `--demo` opens: Claude.ai, ChatGPT and Gemini exports
//! written in their own formats, imported with `chat_archive_lib::import` at a
//! fixed clock, then given Labels and Stars. Swedish and English, images (some
//! not saved), hidden Branches, thinking, tool calls, attachments and a Canvas.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chat_archive_lib::{Archive, Source};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{Value, json};

/// 2026-12-10 15:00 UTC: the demo's "now", so relative times never drift.
pub const DEMO_NOW_MS: i64 = 1_796_914_800_000;
pub const ARCHIVE_NAME: &str = "Chat Archive";

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
const ROOT_PARENT: &str = "00000000-0000-4000-8000-000000000000";

pub const SQUIRREL_ASSET: &str = "file-EkorreDemoBild0001";
const MISSING_ASSET: &str = "file-EkorreSaknasBild0002";
const HARBOUR_ASSET: &str = "file-VisbyHamnFoto0003";

/// Builds the demo Archive under `dir` and returns its folder.
pub fn build(dir: &Path) -> io::Result<PathBuf> {
    let root = dir.join(ARCHIVE_NAME);
    let claude = dir.join("exports/claude-export");
    let chatgpt = dir.join("exports/chatgpt-export");
    let gemini = dir.join("exports/Takeout");
    write_json(&claude.join("conversations.json"), &claude_conversations())?;
    write_json(
        &claude.join("design_chats/landing-page.json"),
        &design_chat(),
    )?;
    write_json(
        &chatgpt.join("conversations.json"),
        &chatgpt_conversations(),
    )?;
    write_png(
        &chatgpt.join(SQUIRREL_ASSET).join("ekorre.png"),
        squirrel_pixel,
    )?;
    write_png(
        &chatgpt.join(HARBOUR_ASSET).join("visby-hamn.png"),
        harbour_pixel,
    )?;

    write_gemini_takeout(&gemini)?;

    let mut archive = Archive::create(&root).map_err(io::Error::other)?;
    let now = at(0);
    for export in [claude, chatgpt, gemini] {
        chat_archive_lib::import(&mut archive, &[export], now).map_err(io::Error::other)?;
    }
    for (source, id, names) in LABELLED {
        for name in *names {
            archive
                .labels()
                .set(*source, id, name, true)
                .map_err(io::Error::other)?;
        }
    }
    for (source, id) in STARRED {
        archive
            .stars()
            .set(*source, id, true)
            .map_err(io::Error::other)?;
    }
    Ok(root)
}

const GOTLAND: &str = "c1a7e2d4-0b6f-4c3e-9a51-6f2d8e4b9a01";
const RETRY: &str = "c2b8f3e5-1c70-4d4f-8b62-7a3e9f5cab12";
const KANEL: &str = "c3c904f6-2d81-4e50-9c73-8b4fa06dbc23";
const LIFETIMES: &str = "c4da15a7-3e92-4f61-ad84-9c50b17ecd34";
const MINUTES: &str = "c5eb26b8-4fa3-4072-be95-ad61c28fde45";
const HAIKU: &str = "c6fc37c9-50b4-4183-8fa6-be72d39aef56";
const DESIGN: &str = "d7ad48da-61c5-4294-a0b7-cf83e4abf067";
const SQUIRREL: &str = "a8be59eb-72d6-43a5-b1c8-d094f5bc0178";
const HARBOUR: &str = "a9cf6afc-83e7-44b6-82d9-e1a506cd1289";
const RENAME: &str = "aad07b0d-94f8-45c7-93ea-f2b617de239a";
const SOURDOUGH: &str = "abe18c1e-a509-46d8-a4fb-03c728ef34ab";
const BUDGET: &str = "acf29d2f-b61a-47e9-b50c-14d839f045bc";
const HIKING: &str = "ad03ae30-c72b-48fa-861d-25e94a0156cd";
const FIKA: &str = "3f1c9a7b2e4d6c80";
const OSLO: &str = "8a2e5d0c71b94f36";

const LABELLED: &[(Source, &str, &[&str])] = &[
    (Source::Claude, GOTLAND, &["resor"]),
    (Source::Claude, RETRY, &["work"]),
    (Source::Claude, KANEL, &["mat"]),
    (Source::Claude, MINUTES, &["work"]),
    (Source::ChatGpt, SQUIRREL, &["kul"]),
    (Source::ChatGpt, HARBOUR, &["resor"]),
    (Source::ChatGpt, RENAME, &["work"]),
    (Source::ChatGpt, SOURDOUGH, &["mat"]),
    (Source::ChatGpt, HIKING, &["resor"]),
];

const STARRED: &[(Source, &str)] = &[(Source::Claude, GOTLAND), (Source::ChatGpt, SQUIRREL)];

fn at(offset_ms: i64) -> DateTime<Utc> {
    DateTime::from_timestamp_millis(DEMO_NOW_MS - offset_ms).expect("a demo time")
}

fn rfc3339(offset_ms: i64) -> String {
    at(offset_ms).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn seconds(offset_ms: i64) -> f64 {
    (DEMO_NOW_MS - offset_ms) as f64 / 1000.0
}

// ----- Claude.ai -----

struct ClaudeMessage {
    uuid: &'static str,
    parent: &'static str,
    human: bool,
    ago: i64,
    content: Vec<Value>,
    attachments: Vec<Value>,
}

fn text(body: &str) -> Value {
    json!({"type": "text", "text": body})
}

fn thinking(body: &str) -> Value {
    json!({"type": "thinking", "thinking": body})
}

fn tool_use(id: &str, name: &str, input: Value) -> Value {
    json!({"type": "tool_use", "id": id, "name": name, "input": input})
}

fn tool_result(id: &str, name: &str, output: &str) -> Value {
    json!({"type": "tool_result", "tool_use_id": id, "name": name,
           "content": [{"type": "text", "text": output}], "is_error": false})
}

fn claude_conversation(
    uuid: &str,
    name: &str,
    summary: &str,
    messages: Vec<ClaudeMessage>,
) -> Value {
    let created = messages.iter().map(|m| m.ago).max().unwrap_or(0);
    let updated = messages.iter().map(|m| m.ago).min().unwrap_or(0);
    let chat_messages: Vec<Value> = messages
        .into_iter()
        .map(|m| {
            let plain: Vec<&str> = m
                .content
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            json!({
                "uuid": m.uuid,
                "parent_message_uuid": m.parent,
                "sender": if m.human { "human" } else { "assistant" },
                "created_at": rfc3339(m.ago),
                "updated_at": rfc3339(m.ago),
                "text": plain.join("\n\n"),
                "content": m.content,
                "attachments": m.attachments,
                "files": [],
            })
        })
        .collect();
    json!({
        "uuid": uuid,
        "name": name,
        "summary": summary,
        "created_at": rfc3339(created),
        "updated_at": rfc3339(updated),
        "account": {"uuid": "demo-account-0001"},
        "chat_messages": chat_messages,
    })
}

fn claude_conversations() -> Value {
    json!([
        claude_conversation(
            GOTLAND,
            "Planera Gotlandsresan",
            "",
            vec![
                ClaudeMessage {
                    uuid: "g-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: 3 * HOUR,
                    content: vec![text(
                        "Vi är fyra personer som vill åka till Gotland en långhelg i juni. \
                         Kan du föreslå en plan med färjetider och några utflykter?",
                    )],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "g-2",
                    parent: "g-1",
                    human: false,
                    ago: 3 * HOUR - 2 * MINUTE,
                    content: vec![
                        thinking(
                            "Fyra personer, långhelg i juni. Färjan går från Nynäshamn eller \
                             Oskarshamn till Visby. Jag bör kolla aktuella tider innan jag \
                             föreslår något, och sedan lägga upp dagarna så att de inte kör \
                             fram och tillbaka över ön.",
                        ),
                        tool_use(
                            "toolu_gotland_1",
                            "web_search",
                            json!({"query": "Destination Gotland färjetider juni Nynäshamn Visby"}),
                        ),
                        tool_result(
                            "toolu_gotland_1",
                            "web_search",
                            "Destination Gotland – Tidtabell sommar: Nynäshamn–Visby 07:30, 12:30, 17:45 \
                             (3 h 15 min). Oskarshamn–Visby 08:15, 15:40 (2 h 55 min).",
                        ),
                        text(
                            "Här är ett förslag för en långhelg, torsdag till söndag:\n\n\
                             **Torsdag**\n\
                             - Färja Nynäshamn 07:30 → Visby 10:45\n\
                             - Eftermiddag: promenad längs ringmuren och Almedalen\n\n\
                             **Fredag** – norra Gotland\n\
                             - Raukarna vid *Langhammars* på Fårö\n\
                             - Lunch i Sudersand, bad om vattnet tillåter\n\n\
                             **Lördag** – södra Gotland\n\
                             - Hoburgsgubben och Holmhällar\n\
                             - Middag i Burgsvik\n\n\
                             **Söndag**\n\
                             - Frukost i Visby, färja 17:45 hem\n\n\
                             Boka färjan tidigt: midsommarveckan blir fullbokad redan i april.",
                        ),
                    ],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "g-3",
                    parent: "g-2",
                    human: true,
                    ago: 2 * HOUR,
                    content: vec![text("Behöver vi hyra bil, eller räcker cyklar?")],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "g-4",
                    parent: "g-3",
                    human: false,
                    ago: 2 * HOUR - MINUTE,
                    content: vec![text(
                        "För Visby och närmaste omgivningar räcker cyklar gott. Men Fårö och \
                         södra udden ligger 8–9 mil från Visby, så för fredag och lördag är en \
                         hyrbil mycket bekvämare. Ett bra mellanläge: cyklar torsdag och \
                         söndag, bil fredag–lördag.",
                    )],
                    attachments: vec![],
                },
            ],
        ),
        claude_conversation(
            RETRY,
            "Retry policy for the billing client",
            "The user asked how to make the billing client retry on 503s without \
             hammering the server; Claude suggested exponential backoff with jitter and \
             checked the delays in code.",
            vec![
                ClaudeMessage {
                    uuid: "r-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: DAY + 4 * HOUR,
                    content: vec![text(
                        "Our billing client gives up on the first 503. How should it retry \
                         without hammering the server when it's already struggling?",
                    )],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "r-2a",
                    parent: "r-1",
                    human: false,
                    ago: DAY + 4 * HOUR - MINUTE,
                    content: vec![text("Retry three times with a one second pause.")],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "r-2",
                    parent: "r-1",
                    human: false,
                    ago: DAY + 3 * HOUR,
                    content: vec![
                        thinking(
                            "A fixed pause makes every client retry in lockstep, which is what \
                             keeps a struggling server down. Exponential backoff with full \
                             jitter spreads them out. Let me compute the delays to show the \
                             spread.",
                        ),
                        tool_use(
                            "toolu_retry_1",
                            "repl",
                            json!({"code": "const base = 200, cap = 10_000;\nfor (let attempt = 0; attempt < 6; attempt++) {\n  const ceiling = Math.min(cap, base * 2 ** attempt);\n  console.log(attempt, ceiling);\n}"}),
                        ),
                        tool_result(
                            "toolu_retry_1",
                            "repl",
                            "0 200\n1 400\n2 800\n3 1600\n4 3200\n5 6400",
                        ),
                        text(
                            "Use **exponential backoff with full jitter**:\n\n\
                             ```rust\nlet ceiling = (BASE_MS * 2u64.pow(attempt)).min(CAP_MS);\n\
                             let delay = rand::thread_rng().gen_range(0..=ceiling);\n\
                             sleep(Duration::from_millis(delay)).await;\n```\n\n\
                             - Retry only idempotent requests, and only on 502, 503 and 504.\n\
                             - Honour `Retry-After` when the server sends it.\n\
                             - Stop after six attempts (about 12 seconds in total).\n\n\
                             The jitter matters more than the curve: it keeps a fleet of \
                             clients from retrying in lockstep.",
                        ),
                    ],
                    attachments: vec![],
                },
            ],
        ),
        claude_conversation(
            KANEL,
            "Kanelbullar utan ägg",
            "",
            vec![
                ClaudeMessage {
                    uuid: "k-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: 3 * DAY,
                    content: vec![text(
                        "Kan du göra om mammas recept så att det fungerar utan ägg? \
                         Pensla med något annat också.",
                    )],
                    attachments: vec![json!({
                        "file_name": "mammas-kanelbullar.txt",
                        "file_type": "text/plain",
                        "extracted_content": "Kanelbullar (ca 30 st)\n\n50 g jäst\n5 dl mjölk\n150 g smör\n1 dl socker\n1 ägg\n13 dl vetemjöl\n\nFyllning: 150 g smör, 1 dl socker, 2 msk kanel\nPensling: 1 ägg, pärlsocker",
                    })],
                },
                ClaudeMessage {
                    uuid: "k-2",
                    parent: "k-1",
                    human: false,
                    ago: 3 * DAY - MINUTE,
                    content: vec![text(
                        "Ägget i degen ger mest färg och lite fyllighet, så det går fint att \
                         byta ut:\n\n\
                         | I receptet | Byt mot |\n|---|---|\n\
                         | 1 ägg i degen | 2 msk aquafaba eller 1 dl extra mjölk |\n\
                         | Pensling med ägg | Mjölk med en tesked sirap |\n\n\
                         Allt annat är som vanligt. Utan ägg blir bullarna lite ljusare, så \
                         låt dem gå ett par minuter längre i ugnen (225 °C, 7–8 minuter).",
                    )],
                    attachments: vec![],
                },
            ],
        ),
        claude_conversation(
            LIFETIMES,
            "Explain Rust lifetimes with a diagram",
            "The user wanted an intuition for lifetimes; Claude explained them as the \
             regions where a borrow must stay valid.",
            vec![
                ClaudeMessage {
                    uuid: "l-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: 20 * DAY,
                    content: vec![text("Explain Rust lifetimes with a small diagram.")],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "l-2",
                    parent: "l-1",
                    human: false,
                    ago: 20 * DAY - MINUTE,
                    content: vec![text(
                        "A lifetime is the stretch of code where a reference must stay valid:\n\n\
                         ```text\nlet r;                // ---------+-- 'a\n{                     //          |\n    let x = 5;        // -+-- 'b  |\n    r = &x;           //  |       |\n}                     // -+       |\nprintln!(\"{r}\");      //          |\n```\n\n\
                         `r` lives for `'a`, but it borrows `x`, which only lives for `'b`. \
                         The compiler rejects it because `'b` ends before `r` is used.",
                    )],
                    attachments: vec![],
                },
            ],
        ),
        claude_conversation(
            MINUTES,
            "Sammanfatta mötesanteckningar",
            "",
            vec![
                ClaudeMessage {
                    uuid: "m-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: 270 * DAY,
                    content: vec![text("Sammanfatta det här i tre punkter för styrgruppen.")],
                    attachments: vec![json!({
                        "file_name": "styrgrupp-mars.docx",
                        "extracted_content": "Närvarande: Anna, Erik, Fatima\n1. Budgeten för Q2 godkänd med ändringar.\n2. Lanseringen flyttas till vecka 22.\n3. Ny rekrytering av en backendutvecklare.",
                    })],
                },
                ClaudeMessage {
                    uuid: "m-2",
                    parent: "m-1",
                    human: false,
                    ago: 270 * DAY - MINUTE,
                    content: vec![text(
                        "- **Budget:** Q2-budgeten är godkänd, med ändringar.\n\
                         - **Lansering:** flyttas till vecka 22.\n\
                         - **Rekrytering:** en backendutvecklare anställs.",
                    )],
                    attachments: vec![],
                },
            ],
        ),
        claude_conversation(
            HAIKU,
            "Haiku about autumn",
            "",
            vec![
                ClaudeMessage {
                    uuid: "h-1",
                    parent: ROOT_PARENT,
                    human: true,
                    ago: 420 * DAY,
                    content: vec![text("Write a haiku about the first frost.")],
                    attachments: vec![],
                },
                ClaudeMessage {
                    uuid: "h-2",
                    parent: "h-1",
                    human: false,
                    ago: 420 * DAY - MINUTE,
                    content: vec![text(
                        "*Glass on the puddles —*\n*the birch lets go of its gold*\n*one leaf at a time.*",
                    )],
                    attachments: vec![],
                },
            ],
        ),
    ])
}

fn design_chat() -> Value {
    json!({
        "uuid": DESIGN,
        "title": "Landing page for the bakery",
        "created_at": rfc3339(60 * DAY),
        "updated_at": rfc3339(60 * DAY - 10 * MINUTE),
        "project": {"name": "Bageriet"},
        "messages": [
            {"uuid": "dc-1", "role": "user", "created_at": rfc3339(60 * DAY),
             "content": {"content": "A warm landing page for a small bakery: opening hours, today's bread, a map."}},
            {"uuid": "dc-2", "role": "assistant", "created_at": rfc3339(60 * DAY - 10 * MINUTE),
             "content": {"content": "Here's a first version with a hero photo, a list of today's bread and the opening hours in the footer.",
                         "contentBlocks": [{"type": "tool_call"}, {"type": "tool_call"}]}}
        ]
    })
}

// ----- ChatGPT -----

struct Node {
    id: &'static str,
    parent: Option<&'static str>,
    role: &'static str,
    ago: i64,
    content: Value,
    extra: Value,
}

fn plain(parts: &[&str]) -> Value {
    json!({"content_type": "text", "parts": parts})
}

fn chatgpt_conversation(id: &str, title: &str, current: &str, nodes: Vec<Node>) -> Value {
    let created = nodes.iter().map(|n| n.ago).max().unwrap_or(0);
    let updated = nodes.iter().map(|n| n.ago).min().unwrap_or(0);
    let mut mapping = serde_json::Map::new();
    mapping.insert(
        "root".into(),
        json!({"id": "root", "parent": null, "children": children_of(&nodes, None), "message": null}),
    );
    for node in &nodes {
        let mut message = json!({
            "id": node.id,
            "author": {"role": node.role},
            "create_time": seconds(node.ago),
            "content": node.content,
            "metadata": {},
        });
        if node.role == "assistant" {
            message["metadata"]["model_slug"] = json!("gpt-4o");
        }
        if let (Value::Object(message), Value::Object(extra)) = (&mut message, &node.extra) {
            for (key, value) in extra {
                message.insert(key.clone(), value.clone());
            }
        }
        mapping.insert(
            node.id.into(),
            json!({
                "id": node.id,
                "parent": node.parent.unwrap_or("root"),
                "children": children_of(&nodes, Some(node.id)),
                "message": message,
            }),
        );
    }
    json!({
        "id": id,
        "conversation_id": id,
        "title": title,
        "create_time": seconds(created),
        "update_time": seconds(updated),
        "current_node": current,
        "mapping": mapping,
    })
}

fn children_of(nodes: &[Node], parent: Option<&str>) -> Vec<&'static str> {
    nodes
        .iter()
        .filter(|node| node.parent == parent)
        .map(|node| node.id)
        .collect()
}

fn image(asset: &str, prompt: Option<&str>) -> Value {
    let mut part = json!({
        "content_type": "image_asset_pointer",
        "asset_pointer": format!("file-service://{asset}"),
        "width": 512, "height": 512,
    });
    if let Some(prompt) = prompt {
        part["metadata"] = json!({"dalle": {"prompt": prompt}});
    }
    part
}

fn chatgpt_conversations() -> Value {
    json!([
        chatgpt_conversation(
            SQUIRREL,
            "Rita en ekorre med IKEA-skruvar",
            "s-6",
            vec![
                Node {
                    id: "s-1",
                    parent: None,
                    role: "user",
                    ago: 5 * HOUR,
                    content: plain(&["Rita en ekorre som bygger en bokhylla med IKEA-skruvar."]),
                    extra: json!({}),
                },
                Node {
                    id: "s-2",
                    parent: Some("s-1"),
                    role: "assistant",
                    ago: 5 * HOUR - MINUTE,
                    content: plain(&[
                        "Jag kunde inte skapa bilden just nu. Försök igen om en stund."
                    ]),
                    extra: json!({}),
                },
                Node {
                    id: "s-3",
                    parent: Some("s-1"),
                    role: "assistant",
                    ago: 4 * HOUR,
                    content: json!({"content_type": "multimodal_text", "parts": [
                        image(SQUIRREL_ASSET, Some(
                            "A cheerful red squirrel assembling a flat-pack bookshelf, \
                             a small pile of hex bolts beside it, flat pastel illustration"))
                    ]}),
                    extra: json!({}),
                },
                Node {
                    id: "s-4",
                    parent: Some("s-3"),
                    role: "assistant",
                    ago: 4 * HOUR - MINUTE,
                    content: plain(&[
                        "Här är ekorren mitt i bygget! Säg till om du vill ha den i en annan stil, \
                         till exempel som akvarell.",
                    ]),
                    extra: json!({}),
                },
                Node {
                    id: "s-5",
                    parent: Some("s-4"),
                    role: "user",
                    ago: 3 * HOUR,
                    content: plain(&["Ja, gör en akvarellversion också!"]),
                    extra: json!({}),
                },
                Node {
                    id: "s-6",
                    parent: Some("s-5"),
                    role: "assistant",
                    ago: 3 * HOUR - MINUTE,
                    content: json!({"content_type": "multimodal_text", "parts": [
                        image(MISSING_ASSET, Some("The same squirrel and bookshelf as a soft watercolour"))
                    ]}),
                    extra: json!({}),
                },
            ],
        ),
        chatgpt_conversation(
            HARBOUR,
            "Sunset over Visby harbour",
            "v-2",
            vec![
                Node {
                    id: "v-1",
                    parent: None,
                    role: "user",
                    ago: DAY + 2 * HOUR,
                    content: json!({"content_type": "multimodal_text", "parts": [
                        image(HARBOUR_ASSET, None),
                        "I took this in Visby last summer. What would make a better composition next time?"
                    ]}),
                    extra: json!({}),
                },
                Node {
                    id: "v-2",
                    parent: Some("v-1"),
                    role: "assistant",
                    ago: DAY + 2 * HOUR - MINUTE,
                    content: plain(&["Lovely light! A few ideas:\n\n\
                         1. **Lower the horizon.** The sky is the subject; give it two thirds of the frame.\n\
                         2. **Use the reflection.** Step to the side so the sun's path on the water leads into the picture.\n\
                         3. **Wait ten minutes.** Just after sunset the sky turns deeper and the harbour lights come on.",]),
                    extra: json!({}),
                },
            ],
        ),
        chatgpt_conversation(
            RENAME,
            "Python script to rename photos",
            "p-5",
            vec![
                Node {
                    id: "p-1",
                    parent: None,
                    role: "user",
                    ago: 9 * DAY,
                    content: plain(&[
                        "Write a Python script that renames my photos to their capture date, like 2024-06-21 18.04.12.jpg."
                    ]),
                    extra: json!({}),
                },
                Node {
                    id: "p-2",
                    parent: Some("p-1"),
                    role: "assistant",
                    ago: 9 * DAY - MINUTE,
                    content: json!({"content_type": "code", "language": "python",
                        "text": "from pathlib import Path\nfrom PIL import Image\n\nfor photo in Path('photos').glob('*.jpg'):\n    taken = Image.open(photo).getexif().get(36867)\n    print(photo.name, '->', taken)"}),
                    extra: json!({"recipient": "python"}),
                },
                Node {
                    id: "p-3",
                    parent: Some("p-2"),
                    role: "tool",
                    ago: 9 * DAY - MINUTE,
                    content: json!({"content_type": "execution_output",
                        "text": "IMG_4411.jpg -> 2024:06:21 18:04:12\nIMG_4412.jpg -> 2024:06:21 18:05:40"}),
                    extra: json!({"author": {"role": "tool", "name": "python"}}),
                },
                Node {
                    id: "p-5",
                    parent: Some("p-3"),
                    role: "assistant",
                    ago: 9 * DAY - 2 * MINUTE,
                    content: plain(&["The EXIF dates read fine. Here's the full script:\n\n\
                         ```python\nfrom datetime import datetime\nfrom pathlib import Path\nfrom PIL import Image\n\n\
                         for photo in Path('photos').glob('*.jpg'):\n    taken = Image.open(photo).getexif().get(36867)\n    if not taken:\n        continue\n    \
                         stamp = datetime.strptime(taken, '%Y:%m:%d %H:%M:%S')\n    photo.rename(photo.with_name(stamp.strftime('%Y-%m-%d %H.%M.%S') + '.jpg'))\n```\n\n\
                         Run it on a copy first: renaming can't be undone.",]),
                    extra: json!({}),
                },
            ],
        ),
        chatgpt_conversation(
            SOURDOUGH,
            "Vad är skillnaden mellan surdeg och jäst?",
            "sd-2",
            vec![
                Node {
                    id: "sd-1",
                    parent: None,
                    role: "user",
                    ago: 85 * DAY,
                    content: plain(&[
                        "Vad är egentligen skillnaden mellan surdeg och vanlig jäst?"
                    ]),
                    extra: json!({}),
                },
                Node {
                    id: "sd-2",
                    parent: Some("sd-1"),
                    role: "assistant",
                    ago: 85 * DAY - MINUTE,
                    content: plain(&["Båda får degen att jäsa, men på olika sätt:\n\n\
                         - **Bagerijäst** är en enda svampart, odlad för att jäsa snabbt och förutsägbart.\n\
                         - **Surdeg** är en blandning av vildjäst och mjölksyrabakterier. Bakterierna ger den syrliga smaken och gör brödet hållbarare, men jäsningen tar mycket längre tid.",]),
                    extra: json!({}),
                },
            ],
        ),
        chatgpt_conversation(
            BUDGET,
            "Trip budget spreadsheet formulas",
            "b-2",
            vec![
                Node {
                    id: "b-1",
                    parent: None,
                    role: "user",
                    ago: 380 * DAY,
                    content: plain(&["How do I split shared trip costs fairly in a spreadsheet?"]),
                    extra: json!({}),
                },
                Node {
                    id: "b-2",
                    parent: Some("b-1"),
                    role: "assistant",
                    ago: 380 * DAY - MINUTE,
                    content: plain(&[
                        "Put each expense on a row with who paid, then compute each person's balance:\n\n\
                         `=SUMIF(B:B, \"Anna\", C:C) - SUM(C:C) / 4`\n\n\
                         A positive balance means they're owed money.",
                    ]),
                    extra: json!({}),
                },
            ],
        ),
        chatgpt_conversation(
            HIKING,
            "Bästa vandringslederna i Jämtland",
            "j-3",
            vec![
                Node {
                    id: "j-1",
                    parent: None,
                    role: "user",
                    ago: 800 * DAY,
                    content: plain(&[
                        "Vilka är de bästa vandringslederna i Jämtland för nybörjare?"
                    ]),
                    extra: json!({}),
                },
                Node {
                    id: "j-2",
                    parent: Some("j-1"),
                    role: "tool",
                    ago: 800 * DAY - MINUTE,
                    content: json!({"content_type": "tether_quote", "title": "Jämtlandstriangeln",
                        "url": "https://www.svenskaturistforeningen.se/", "text": "Jämtlandstriangeln är 47 km och går mellan Storulvån, Sylarna och Blåhammaren."}),
                    extra: json!({"author": {"role": "tool", "name": "browser"}}),
                },
                Node {
                    id: "j-3",
                    parent: Some("j-2"),
                    role: "assistant",
                    ago: 800 * DAY - 2 * MINUTE,
                    content: plain(&[
                        "För nybörjare passar **Jämtlandstriangeln** bra: 47 km fördelat på tre dagar, \
                         med fjällstationer att sova på. Vill du ha något kortare är Åreskutan en dagstur.",
                    ]),
                    extra: json!({}),
                },
            ],
        ),
    ])
}

// ----- Gemini -----

/// Takeout names an entry's files `<name>-<these digits>.<ext>`.
const FIKA_FILES: &str = "5e0f2b8c41a7d396";
const OSLO_FILES: &str = "c08d2e6a9b134f75";

/// A Google Takeout of Gemini's activity: the "My Activity" page, newest
/// entry first, with the files beside it.
fn write_gemini_takeout(dir: &Path) -> io::Result<()> {
    let folder = dir.join("My Activity/Gemini Apps");
    let entries = [
        gemini_entry(
            "Prompted\u{a0}And which is cheapest?",
            2 * DAY,
            "<p>The <strong>morning train</strong> via Halden, booked a few weeks ahead.</p>",
            Some(OSLO),
        ),
        gemini_entry(
            "Created Gemini Canvas titled\u{a0}Packlista för Oslo<br># Packlista\n\n- Pass\n- Laddare\n- Regnjacka",
            2 * DAY + 4 * MINUTE,
            "",
            None,
        ),
        gemini_entry(
            &format!(
                "Prompted\u{a0}Which trains go from Göteborg to Oslo? Here is last year&#39;s timetable.<br>Attached 1 file.<br>-\u{a0}\u{a0}<a href=\"tidtabell-{OSLO_FILES}.pdf\">tidtabell.pdf</a>"
            ),
            2 * DAY + 6 * MINUTE,
            "<p>Two direct trains a day, and more with a change in Halden:</p>\n<table><thead><tr><th>Leaves</th><th>Arrives</th><th>Change</th></tr></thead><tbody><tr><td>06:40</td><td>10:28</td><td>Halden</td></tr><tr><td>10:15</td><td>13:50</td><td>none</td></tr></tbody></table>",
            Some(OSLO),
        ),
        gemini_entry("Gave feedback: Good response", 5 * DAY, "", None),
        gemini_entry(
            "Prompted\u{a0}Lägg till en kanelbulle på bordet<br>1 generated image.",
            5 * DAY + 2 * MINUTE,
            "<p>Här är bilden med en kanelbulle bredvid koppen.</p>",
            Some(FIKA),
        ),
        gemini_entry(
            &format!(
                "Prompted\u{a0}Måla om min skiss av en fikapaus som akvarell<br>1 generated image.<br>Attached 1 file.<br>-\u{a0}\u{a0}<a href=\"skiss-{FIKA_FILES}.png\">skiss.png</a>"
            ),
            5 * DAY + 3 * MINUTE,
            "<p>Här är din skiss som en mjuk akvarell:</p>",
            Some(FIKA),
        ),
    ];
    fs::create_dir_all(&folder)?;
    fs::write(
        folder.join("My Activity.html"),
        format!(
            "<html><head><title>My Activity History</title></head><body><div class=\"mdl-grid\">{}</div></body></html>",
            entries.concat()
        ),
    )?;
    write_png(
        &folder.join(format!("skiss-{FIKA_FILES}.png")),
        sketch_pixel,
    )?;
    write_png(
        &folder.join(format!("watermarked_img_4207-{FIKA_FILES}.png")),
        watercolour_pixel,
    )?;
    fs::write(
        folder.join(format!("tidtabell-{OSLO_FILES}.pdf")),
        b"%PDF-1.4\n% demo timetable\n",
    )
}

fn gemini_entry(head: &str, ago: i64, response: &str, chat: Option<&str>) -> String {
    let when = at(ago).format("%-d %b %Y, %H:%M:%S UTC");
    let details = chat.map_or(String::new(), |id| {
        let url = format!("https://gemini.google.com/app/{id}");
        format!("<b>Details:</b><br>&emsp;{url}: <a href=\"{url}\">{url}</a><br>")
    });
    format!(
        "<div class=\"outer-cell mdl-cell mdl-cell--12-col mdl-shadow--2dp\"><div class=\"mdl-grid\">\
         <div class=\"header-cell mdl-cell mdl-cell--12-col\"><p class=\"mdl-typography--title\">Gemini Apps<br></p></div>\
         <div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1\">{head}<br>{when}<br>{response}</div>\
         <div class=\"content-cell mdl-cell mdl-cell--6-col mdl-typography--body-1 mdl-typography--text-right\"></div>\
         <div class=\"content-cell mdl-cell mdl-cell--12-col mdl-typography--caption\"><b>Products:</b><br>&emsp;Gemini Apps<br>{details}\
         <b>Why is this here?</b><br>&emsp;Gemini Apps Activity was on.</div></div></div>"
    )
}

// ----- files -----

fn write_json(path: &Path, value: &Value) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_vec_pretty(value)?)
}

const IMAGE_SIDE: u32 = 512;

fn write_png(path: &Path, pixel: fn(f32, f32) -> [u8; 3]) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut data = Vec::with_capacity((IMAGE_SIDE * IMAGE_SIDE * 3) as usize);
    for y in 0..IMAGE_SIDE {
        for x in 0..IMAGE_SIDE {
            let (u, v) = (x as f32 / IMAGE_SIDE as f32, y as f32 / IMAGE_SIDE as f32);
            data.extend(pixel(u, v));
        }
    }
    let file = io::BufWriter::new(fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, IMAGE_SIDE, IMAGE_SIDE);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(io::Error::other)?;
    writer.write_image_data(&data).map_err(io::Error::other)
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0);
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn rgb(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| v.clamp(0.0, 255.0) as u8)
}

/// Coverage of a disc at `(cx, cy)` with radius `r`, softened over a pixel.
fn disc(u: f32, v: f32, cx: f32, cy: f32, r: f32) -> f32 {
    let d = ((u - cx).powi(2) + (v - cy).powi(2)).sqrt();
    ((r - d) * IMAGE_SIDE as f32 + 0.5).clamp(0.0, 1.0)
}

fn ellipse(u: f32, v: f32, cx: f32, cy: f32, rx: f32, ry: f32) -> f32 {
    let d = ((u - cx) / rx).powi(2) + ((v - cy) / ry).powi(2);
    ((1.0 - d) * 40.0).clamp(0.0, 1.0)
}

/// A cup on a table, drawn in pencil.
fn sketch_pixel(u: f32, v: f32) -> [u8; 3] {
    let paper = [246.0, 244.0, 238.0];
    let pencil = [70.0, 70.0, 76.0];
    let cup = ellipse(u, v, 0.5, 0.55, 0.18, 0.16) - ellipse(u, v, 0.5, 0.55, 0.165, 0.145);
    let handle = disc(u, v, 0.7, 0.55, 0.06) - disc(u, v, 0.7, 0.55, 0.045);
    let table = if (v - 0.74).abs() < 0.004 { 1.0 } else { 0.0 };
    rgb(mix(paper, pencil, cup.max(handle).max(table).max(0.0)))
}

/// The same cup in watercolour, steam rising.
fn watercolour_pixel(u: f32, v: f32) -> [u8; 3] {
    let wash = mix(
        [250.0, 228.0, 200.0],
        [214.0, 232.0, 238.0],
        v + (u * 9.0).sin() * 0.04,
    );
    let table = if v > 0.74 { 1.0 } else { 0.0 };
    let mut c = mix(wash, [176.0, 120.0, 84.0], table * 0.8);
    let cup = ellipse(u, v, 0.5, 0.55, 0.18, 0.16).max(disc(u, v, 0.7, 0.55, 0.06));
    c = mix(c, [72.0, 132.0, 170.0], cup * 0.85);
    let coffee = ellipse(u, v, 0.5, 0.45, 0.15, 0.04);
    c = mix(c, [96.0, 60.0, 40.0], coffee);
    let steam = ((v * 30.0 + (u * 20.0).sin() * 2.0).sin() * 0.5 + 0.5)
        * ellipse(u, v, 0.5, 0.28, 0.08, 0.14);
    rgb(mix(c, [255.0, 255.0, 255.0], steam * 0.6))
}

/// A flat pastel squirrel beside a shelf and a few hex bolts.
fn squirrel_pixel(u: f32, v: f32) -> [u8; 3] {
    let mut c = mix([250.0, 236.0, 214.0], [238.0, 214.0, 190.0], v);
    // Floor.
    if v > 0.8 {
        c = [214.0, 180.0, 140.0];
    }
    // Shelf.
    if (0.62..0.9).contains(&u) && (0.3..0.8).contains(&v) {
        let plank = ((v - 0.3) * 100.0) as i32 % 12 < 2;
        c = if plank || u < 0.64 || u > 0.88 {
            [170.0, 120.0, 80.0]
        } else {
            [236.0, 206.0, 168.0]
        };
    }
    let fur = [205.0, 102.0, 52.0];
    let belly = [246.0, 210.0, 170.0];
    // Tail, then body, head and ears.
    let tail = ellipse(u, v, 0.22, 0.45, 0.14, 0.25) * (1.0 - ellipse(u, v, 0.3, 0.42, 0.08, 0.2));
    c = mix(c, [190.0, 88.0, 44.0], tail);
    c = mix(c, fur, ellipse(u, v, 0.4, 0.62, 0.13, 0.17));
    c = mix(c, belly, ellipse(u, v, 0.44, 0.65, 0.07, 0.11));
    c = mix(c, fur, disc(u, v, 0.43, 0.38, 0.09));
    c = mix(c, fur, ellipse(u, v, 0.38, 0.28, 0.025, 0.05));
    c = mix(c, fur, ellipse(u, v, 0.47, 0.28, 0.025, 0.05));
    c = mix(c, [40.0, 30.0, 30.0], disc(u, v, 0.46, 0.37, 0.014));
    c = mix(c, [60.0, 40.0, 40.0], disc(u, v, 0.515, 0.405, 0.01));
    // Bolts on the floor.
    for (bx, by) in [(0.55, 0.88), (0.6, 0.9), (0.52, 0.92)] {
        c = mix(c, [150.0, 156.0, 166.0], disc(u, v, bx, by, 0.018));
        c = mix(c, [110.0, 116.0, 126.0], disc(u, v, bx, by, 0.007));
    }
    rgb(c)
}

/// A harbour at sunset: sky, sun, sea with its reflection, a breakwater.
fn harbour_pixel(u: f32, v: f32) -> [u8; 3] {
    let horizon = 0.62;
    if v < horizon {
        let sky = mix([62.0, 72.0, 140.0], [250.0, 160.0, 90.0], v / horizon);
        let sun = disc(u, v, 0.62, horizon - 0.05, 0.07);
        let glow = (1.0 - ((u - 0.62).powi(2) + (v - horizon + 0.05).powi(2)).sqrt() * 3.0)
            .clamp(0.0, 1.0);
        let c = mix(sky, [255.0, 200.0, 120.0], glow * 0.6);
        return rgb(mix(c, [255.0, 236.0, 180.0], sun));
    }
    let depth = (v - horizon) / (1.0 - horizon);
    let mut c = mix([200.0, 110.0, 80.0], [30.0, 40.0, 80.0], depth);
    let ripple = ((v * 180.0).sin() * 0.5 + 0.5) * (1.0 - depth);
    if (u - 0.62).abs() < 0.04 + depth * 0.06 {
        c = mix(c, [255.0, 210.0, 140.0], ripple);
    }
    if (0.0..0.35).contains(&u) && v < horizon + 0.05 + u * 0.1 {
        c = [40.0, 36.0, 48.0];
    }
    rgb(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demo_archive_has_every_source_images_labels_and_stars() {
        let dir = tempfile::tempdir().unwrap();
        let root = build(dir.path()).unwrap();
        let archive = Archive::open(&root).unwrap();
        let conversations = archive.conversations().unwrap();
        assert_eq!(conversations.len(), 16);
        let squirrel = conversations
            .iter()
            .find(|c| c.meta.id == SQUIRREL)
            .unwrap();
        let (_, thread) = chat_archive_lib::load_thread(squirrel).unwrap();
        assert!(
            thread.other_branch_messages > 0,
            "a regenerated image is hidden"
        );
        let images: Vec<_> = thread
            .messages
            .iter()
            .flat_map(|m| &m.parts)
            .filter_map(|part| match part {
                chat_archive_lib::Part::Image { path, .. } => Some(path.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), 2);
        assert!(squirrel.dir.join(images[0].as_ref().unwrap()).is_file());
        assert_eq!(images[1], None, "the watercolour was not in the export");
        assert_eq!(archive.stars().read().len(), 2);
        assert_eq!(archive.labels().read().count("resor"), 3);
    }

    #[test]
    fn the_gemini_takeout_links_uploads_generated_images_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = build(dir.path()).unwrap();
        let archive = Archive::open(&root).unwrap();
        let conversations = archive.conversations().unwrap();
        let fika = conversations.iter().find(|c| c.meta.id == FIKA).unwrap();
        let (_, thread) = chat_archive_lib::load_thread(fika).unwrap();
        let parts: Vec<_> = thread.messages.iter().flat_map(|m| &m.parts).collect();
        let saved_images = parts
            .iter()
            .filter(|part| matches!(part, chat_archive_lib::Part::Image { path: Some(path), .. } if fika.dir.join(path).is_file()))
            .count();
        assert_eq!(saved_images, 2, "the sketch and the watercolour");
        assert!(
            parts
                .iter()
                .any(|part| matches!(part, chat_archive_lib::Part::Notice(_))),
            "the cinnamon bun image is not in the export"
        );
        let canvases = conversations
            .iter()
            .filter(|c| c.meta.source == Source::Gemini && c.meta.id.starts_with("canvas-"))
            .count();
        assert_eq!(canvases, 1);
    }
}
