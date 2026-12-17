//! The open Conversation's Thread: a centred column of blocks in a
//! virtualised stack. Each row is memoised on its block's revision and
//! expansion, so a re-import rebuilds only the rows that changed.

use chat_archive_lib::{Part, Role, Thread, ToolUse};
use rune::{Cursor, El, GrowthSpec, ScrollSpec, Spring, Tx, col, el, icon, memo, row, text};
use rune_kit::{Button, Kit, Markdown, Spinner};
use rune_theme_opencode::icons;

use crate::blocks::{Block, BlockKind};
use crate::catalog::{long_date, relative_time};
use crate::state::{App, OpenConversation};

pub const COLUMN_WIDTH: f32 = 760.0;
const IMAGE_WIDTH: f32 = 420.0;
const OUTPUT_LINES: usize = 60;

pub fn view(s: &App, k: &'static Kit) -> El {
    if s.archive().is_none() {
        return no_archive(s, k);
    }
    if let Some(error) = &s.catalog_error {
        return empty(k, &format!("Couldn't read the archive: {error}"));
    }
    let Some(open) = &s.open else {
        return empty(
            k,
            if !s.catalog.is_loaded() {
                "Loading conversations…"
            } else if s.catalog.len() == 0 {
                "This archive has no conversations yet. Import an export with `ca import`."
            } else {
                "Select a conversation"
            },
        );
    };
    if let Some(error) = &open.error
        && open.thread.is_none()
    {
        return empty(k, &format!("Couldn't read this conversation: {error}"));
    }
    if open.thread.is_none() {
        return col()
            .key("thread-loading")
            .w_full()
            .grow(1.0)
            .center()
            .child(Spinner::new().build(k));
    }
    col()
        .key(format!("thread-scroll/{}", open.key.row_key()))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .key("thread-rows")
                .w_full()
                .pt(24.0)
                .pb(48.0)
                .growth(GrowthSpec {
                    spring: Spring::new(0.28, 0.0),
                    ..GrowthSpec::default()
                })
                .virtual_rows(
                    open.blocks.len(),
                    64.0,
                    |s: &App, i| {
                        s.open
                            .as_ref()
                            .and_then(|open| open.blocks.get(i))
                            .map(|block| block.key.as_str().into())
                            .unwrap_or_else(|| format!("missing/{i}").into())
                    },
                    move |s: &App, i| block_row(s, i, k),
                ),
        )
}

fn empty(k: &Kit, message: &str) -> El {
    col()
        .key("thread-empty")
        .w_full()
        .grow(1.0)
        .center()
        .px(40.0)
        .child(
            text(message.to_string())
                .font(k.ty.body)
                .color(k.c.text_faint)
                .wrap()
                .align(rune::Align::Center),
        )
}

/// Before an Archive is chosen, or when the chosen one can't be opened.
fn no_archive(s: &App, k: &'static Kit) -> El {
    let detail = match &s.archive_error {
        Some(error) => error.clone(),
        None => "Choose the folder `ca import` writes to. You can also set the \
                 CHAT_ARCHIVE environment variable."
            .to_string(),
    };
    col()
        .key("no-archive")
        .w_full()
        .grow(1.0)
        .center()
        .gap(14.0)
        .px(40.0)
        .child(icon(&icons::FOLDER, 28.0).color(k.c.icon_faint))
        .child(
            text(if s.archive_error.is_some() {
                "Couldn't open the archive"
            } else {
                "No archive chosen"
            })
            .font(k.ty.body_medium)
            .color(k.c.text_strong),
        )
        .child(
            text(detail)
                .font(k.ty.body)
                .color(k.c.text_muted)
                .wrap()
                .align(rune::Align::Center)
                .max_w(420.0),
        )
        .child(
            Button::new("Choose archive folder…")
                .on_press(super::choose_archive_folder)
                .build(k)
                .key("choose-archive"),
        )
}

fn block_row(s: &App, i: usize, k: &'static Kit) -> El {
    let Some(open) = &s.open else { return el() };
    let (Some(block), Some(thread)) = (open.blocks.get(i), open.thread.as_deref()) else {
        return el();
    };
    let expanded = open.is_expanded(block);
    let found = s.current_find_match() == Some(block.key.as_str());
    let image_ready = image_state(open, block);
    let version = (block.revision, expanded, found, k.dark, image_ready);
    memo(block.key.clone(), version, || {
        let ctx = Ctx { s, open, thread, k };
        let content = ctx.block(block, expanded);
        let framed = if found {
            content
                .padding(6.0)
                .radius(k.radius.md)
                .outline(1.5, 2.0, k.c.border_focus)
        } else {
            content
        };
        row()
            .w_full()
            .justify_center()
            .px(28.0)
            .child(col().w_full().max_w(COLUMN_WIDTH).child(framed))
    })
}

/// 0 when the block shows no image, then 1 while decoding, 2 decoded, 3 failed.
fn image_state(open: &OpenConversation, block: &Block) -> u8 {
    let Some(Part::Image {
        path: Some(path), ..
    }) = open.part(block)
    else {
        return 0;
    };
    match open.images.get(path) {
        Some(image) if image.is_ready() && image.error().is_none() => 2,
        Some(image) if image.error().is_some() => 3,
        _ => 1,
    }
}

struct Ctx<'a> {
    s: &'a App,
    open: &'a OpenConversation,
    thread: &'a Thread,
    k: &'static Kit,
}

impl Ctx<'_> {
    fn block(&self, block: &Block, expanded: bool) -> El {
        let k = self.k;
        let part = self.open.part(block);
        match (&block.kind, part) {
            (BlockKind::Intro, _) => self.intro(),
            (BlockKind::Speaker, _) => self.speaker(block),
            (BlockKind::UserText, _) => self.user(block),
            (BlockKind::Prose(_), Some(Part::Text(body))) => markdown(body, &block.key, k).pb(14.0),
            (BlockKind::Thinking(_), Some(Part::Thinking(body))) => {
                let lead = icon(&icons::BRAIN, 14.0).color(k.c.icon_muted);
                let label = text("Thinking").font(k.ty.ui).color(k.c.text_muted);
                let body = text(body.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .wrap()
                    .selectable(true);
                self.folding(block, expanded, lead, label, body)
            }
            (BlockKind::Tool(_), Some(Part::Tool(call))) => self.tool(block, call, expanded),
            (BlockKind::Image(_), Some(Part::Image { path, caption })) => {
                self.image(path.as_deref(), caption.as_deref())
            }
            (
                BlockKind::Attachment(_),
                Some(Part::Attachment {
                    name,
                    text: body,
                    path,
                }),
            ) => self.attachment(block, name, body.as_deref(), path.as_deref(), expanded),
            (BlockKind::Notice(_), Some(Part::Notice(notice))) => {
                row().w_full().justify_center().py(10.0).child(
                    text(notice.clone())
                        .font(k.ty.small)
                        .color(k.c.text_faint)
                        .wrap(),
                )
            }
            _ => el(),
        }
    }

    /// When it started and was last active, its size, the Source's summary
    /// and a note when other Branches are left out.
    fn intro(&self) -> El {
        let k = self.k;
        let entry = &self.open.entry;
        let mut facts = vec![format!("Started {}", long_date(entry.created_ms))];
        if entry.updated_ms - entry.created_ms > 60_000 {
            facts.push(format!(
                "last activity {}",
                activity(entry.updated_ms, self.s.now_ms())
            ));
        }
        facts.push(entry.subtitle());
        let mut column = col().w_full().gap(10.0).pb(22.0).child(
            text(facts.join(" · "))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .wrap(),
        );
        if let Some(summary) = self
            .thread
            .summary
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            column = column.child(
                col()
                    .key("summary")
                    .w_full()
                    .pl(12.0)
                    .border_sides([0.0, 0.0, 0.0, 2.0], k.c.border_base)
                    .child(markdown(summary, "summary", k)),
            );
        }
        if self.thread.other_branch_messages > 0 {
            let n = self.thread.other_branch_messages;
            column = column.child(
                row()
                    .key("other-branches")
                    .gap(6.0)
                    .center_y()
                    .child(icon(&icons::DOT_GRID, 12.0).color(k.c.icon_faint))
                    .child(
                        text(format!(
                            "{n} {} on other branches not shown. This is the branch that was \
                             open last.",
                            if n == 1 { "message" } else { "messages" }
                        ))
                        .font(k.ty.small)
                        .color(k.c.text_faint)
                        .wrap(),
                    ),
            );
        }
        column
    }

    fn speaker(&self, block: &Block) -> El {
        let k = self.k;
        let Some(message) = self.thread.messages.get(block.message) else {
            return el();
        };
        let name = message.role.speaker(self.open.key.source);
        let time = message
            .at
            .map(|at| activity(at.timestamp_millis(), self.s.now_ms()))
            .unwrap_or_default();
        let user = message.role == Role::User;
        let line = row()
            .gap(8.0)
            .center_y()
            .child(text(name).font(k.ty.small_medium).color(k.c.text_muted))
            .child(text(time).font(k.ty.small).color(k.c.text_faint));
        let placed = row()
            .w_full()
            .pt(if block.message == 0 { 0.0 } else { 10.0 })
            .pb(6.0)
            .child(line);
        if user {
            placed.justify_end()
        } else {
            placed.justify_start()
        }
    }

    fn user(&self, block: &Block) -> El {
        let k = self.k;
        let Some(message) = self.thread.messages.get(block.message) else {
            return el();
        };
        let body: Vec<&str> = message
            .parts
            .iter()
            .filter_map(|part| match part {
                Part::Text(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        row().w_full().justify_end().pb(12.0).child(
            col()
                .max_w(COLUMN_WIDTH * 0.8)
                .shrink()
                .px(14.0)
                .py(10.0)
                .radius(k.radius.lg)
                .fill(k.c.surface_raised_base)
                .border(1.0, k.c.border_weak)
                .child(
                    text(body.join("\n\n"))
                        .font(k.ty.body)
                        .color(k.c.text_base)
                        .wrap()
                        .selectable(true),
                ),
        )
    }

    /// A closed-by-default row that opens to show `body`.
    fn folding(&self, block: &Block, expanded: bool, lead: El, label: El, body: El) -> El {
        let k = self.k;
        let toggle = block.key.clone();
        let chevron = icon(&icons::CHEVRON_RIGHT, 12.0)
            .color(k.c.icon_faint)
            .rotate(if expanded { 90.0 } else { 0.0 });
        let header = row()
            .key(format!("toggle/{toggle}"))
            .w_full()
            .h(28.0)
            .gap(8.0)
            .center_y()
            .radius(k.radius.sm)
            .cursor(Cursor::Pointer)
            .hover_fill(k.c.surface_hover)
            .role("button")
            .expanded(expanded)
            .on_press(move |s: &mut App| s.toggle_block(&toggle))
            .child(lead)
            .child(label.shrink())
            .child(chevron);
        let mut column = col().w_full().pb(10.0).child(header);
        if expanded {
            column = column.child(col().w_full().pl(22.0).pt(4.0).gap(8.0).child(body));
        }
        column
    }

    fn tool(&self, block: &Block, call: &ToolUse, expanded: bool) -> El {
        let k = self.k;
        let lead = if call.failed {
            icon(&icons::CIRCLE_X, 14.0).color(k.c.danger.icon)
        } else {
            icon(tool_icon(&call.name), 14.0).color(k.c.icon_muted)
        };
        let label = row()
            .gap(6.0)
            .center_y()
            .child(text(tool_verb(call)).font(k.ty.ui).color(k.c.text_muted))
            .child(
                text(first_line(&tool_target(call)))
                    .font(k.ty.mono)
                    .color(k.c.text_base)
                    .truncate(),
            );
        let mut body = col().w_full().gap(8.0);
        if !call.input.trim().is_empty() {
            let (input, language) = tool_input(call);
            body = body.child(markdown(
                &fenced(&input, &language),
                &format!("{}/input", block.key),
                k,
            ));
        }
        let output = match call.output.as_deref().map(str::trim_end) {
            Some("") | None => "No output".to_string(),
            Some(output) => clip_lines(output, OUTPUT_LINES),
        };
        body = body.child(
            col()
                .w_full()
                .px(12.0)
                .py(10.0)
                .radius(k.radius.md)
                .fill(k.c.surface_weak)
                .child(
                    text(output)
                        .font(k.ty.mono)
                        .color(if call.failed {
                            k.c.danger.fg
                        } else {
                            k.c.text_base
                        })
                        .wrap()
                        .selectable(true),
                ),
        );
        self.folding(block, expanded, lead, label, body)
    }

    fn image(&self, path: Option<&str>, caption: Option<&str>) -> El {
        let k = self.k;
        let caption_el = caption.map(|caption| {
            text(caption.to_string())
                .font(k.ty.small)
                .color(k.c.text_faint)
                .wrap()
                .selectable(true)
                .max_w(IMAGE_WIDTH)
        });
        let image = path.and_then(|path| Some((path, self.open.images.get(path)?)));
        let picture = match image {
            Some((path, image)) if image.error().is_none() => {
                let width = image
                    .intrinsic_size()
                    .map_or(IMAGE_WIDTH, |[w, _]| w.min(IMAGE_WIDTH));
                let file = self.open.entry.dir.join(path);
                let mut picture = el()
                    .key(format!("image/{path}"))
                    .w(width)
                    .radius(k.radius.lg)
                    .border(1.0, k.c.border_weak)
                    .cursor(Cursor::Pointer)
                    .role("button")
                    .label(caption.unwrap_or("Image"))
                    .on_press(move |s: &mut App, tx: &mut Tx| {
                        if let Err(error) = tx.open_path(&file) {
                            s.toast("Couldn't open the image", Some(error.to_string()), true);
                        }
                    });
                if image.is_ready() {
                    picture = picture.pixels(image.pixels());
                } else {
                    picture = picture
                        .aspect_ratio(1.0)
                        .fill(k.c.surface_weak)
                        .center()
                        .child(Spinner::new().build(k));
                }
                picture
            }
            _ => {
                let missing = if path.is_some() {
                    "Image couldn't be read"
                } else {
                    "Image not saved in the export"
                };
                row()
                    .gap(8.0)
                    .center_y()
                    .px(12.0)
                    .h(36.0)
                    .radius(k.radius.md)
                    .border(1.0, k.c.border_weak)
                    .child(icon(&icons::OUTLINE_PHOTO, 14.0).color(k.c.icon_faint))
                    .child(text(missing).font(k.ty.small).color(k.c.text_faint))
            }
        };
        col()
            .w_full()
            .gap(6.0)
            .pb(14.0)
            .child(picture)
            .children(caption_el)
    }

    fn attachment(
        &self,
        block: &Block,
        name: &str,
        body: Option<&str>,
        path: Option<&str>,
        expanded: bool,
    ) -> El {
        let k = self.k;
        let lead = icon(&icons::FILE_DOCUMENT, 14.0).color(k.c.icon_muted);
        let label = text(name.to_string())
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .truncate();
        let body = match (body.map(str::trim_end), path) {
            (Some(body), _) if !body.is_empty() => text(clip_lines(body, OUTPUT_LINES))
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .selectable(true),
            (_, Some(path)) => markdown(
                &format!("The file is saved with the conversation: [open it](<{path}>)."),
                &block.key,
                k,
            ),
            _ => text("The export holds no text for this attachment.")
                .font(k.ty.small)
                .color(k.c.text_faint),
        };
        let row = self.folding(block, expanded, lead, label, body);
        let Some(message) = self.thread.messages.get(block.message) else {
            return row;
        };
        if message.role == Role::User {
            col()
                .w_full()
                .items_end()
                .child(col().w(COLUMN_WIDTH * 0.5).child(row))
        } else {
            row
        }
    }
}

fn markdown(source: &str, key: &str, k: &'static Kit) -> El {
    Markdown::new(source.to_string())
        .selectable(true)
        .on_link_tx(|s: &mut App, link: &str, tx: &mut Tx| s.follow_link(link, tx))
        .build(k)
        .key(format!("md/{key}"))
        .w_full()
}

/// "2h ago", or a date once it is more than a week old.
fn activity(ms: i64, now_ms: i64) -> String {
    let short = relative_time(ms, now_ms);
    match short.chars().last() {
        Some('m' | 'h' | 'd') if short.chars().next().is_some_and(|c| c.is_ascii_digit()) => {
            format!("{short} ago")
        }
        _ if now_ms - ms > 7 * 86_400_000 => long_date(ms),
        _ => short,
    }
}

fn tool_icon(name: &str) -> &'static rune::Icon {
    let name = name.to_ascii_lowercase();
    if name.contains("search") || name.contains("browser") || name.contains("fetch") {
        &icons::GLOBE
    } else if name.contains("python") || name.contains("repl") || name.contains("code") {
        &icons::TERMINAL
    } else {
        &icons::DOT_GRID
    }
}

fn tool_verb(call: &ToolUse) -> String {
    let name = call.name.to_ascii_lowercase();
    if name.contains("search") {
        "Searched".into()
    } else if name.contains("python") || name.contains("repl") {
        "Ran code".into()
    } else if name.contains("browser") || name.contains("fetch") {
        "Browsed".into()
    } else {
        call.name.clone()
    }
}

/// What the call was about: a search's query, a code cell's first line.
fn tool_target(call: &ToolUse) -> String {
    let input = call.input.trim();
    if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str::<serde_json::Value>(input)
    {
        for key in ["query", "q", "url", "command", "code", "path"] {
            if let Some(serde_json::Value::String(value)) = fields.get(key) {
                return value.clone();
            }
        }
    }
    if input.is_empty() || tool_verb(call) == call.name {
        String::new()
    } else {
        input.to_string()
    }
}

/// The call's input as it reads best: a code cell's code rather than the
/// JSON that carries it.
fn tool_input(call: &ToolUse) -> (String, String) {
    if let Ok(serde_json::Value::Object(fields)) = serde_json::from_str(call.input.trim())
        && let Some(serde_json::Value::String(code)) = fields.get("code")
    {
        let language = match fields.get("language") {
            Some(serde_json::Value::String(language)) => language.clone(),
            _ if call.name.contains("repl") => "javascript".into(),
            _ => String::new(),
        };
        return (code.clone(), language);
    }
    (call.input.clone(), call.input_language.clone())
}

fn fenced(body: &str, language: &str) -> String {
    let longest_run = body.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest_run.max(2) + 1);
    format!("{fence}{language}\n{}\n{fence}", body.trim_end())
}

fn first_line(text: &str) -> String {
    let line = text.lines().next().unwrap_or_default();
    if text.lines().nth(1).is_some() {
        format!("{line} …")
    } else {
        line.to_string()
    }
}

pub fn clip_lines(text: &str, max: usize) -> String {
    let total = text.lines().count();
    if total <= max {
        return text.to_string();
    }
    let kept: Vec<&str> = text.lines().take(max).collect();
    format!("{}\n… {} more lines", kept.join("\n"), total - max)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fences_outrun_backticks_in_the_content() {
        let source = fenced("```rust\nb\n```", "markdown");
        assert!(source.starts_with("````markdown\n"), "{source}");
        assert!(source.ends_with("\n````"));
    }

    #[test]
    fn tool_rows_name_what_the_call_was_about() {
        let call = ToolUse {
            name: "web_search".into(),
            input: r#"{"query": "Visby ferry"}"#.into(),
            ..ToolUse::default()
        };
        assert_eq!(tool_verb(&call), "Searched");
        assert_eq!(tool_target(&call), "Visby ferry");
        let other = ToolUse {
            name: "artifacts".into(),
            input: "{}".into(),
            ..ToolUse::default()
        };
        assert_eq!(tool_verb(&other), "artifacts");
        assert_eq!(tool_target(&other), "");
        let repl = ToolUse {
            name: "repl".into(),
            input: r#"{"code": "console.log(1)"}"#.into(),
            ..ToolUse::default()
        };
        assert_eq!(
            tool_input(&repl),
            ("console.log(1)".into(), "javascript".into())
        );
    }

    #[test]
    fn long_output_is_clipped_with_a_count() {
        let output: String = (0..100).map(|i| format!("line {i}\n")).collect();
        assert!(clip_lines(&output, 60).ends_with("… 40 more lines"));
    }

    #[test]
    fn recent_activity_reads_as_ago_and_older_as_a_date() {
        let now = 1_796_914_800_000;
        assert_eq!(activity(now - 2 * 3_600_000, now), "2h ago");
        assert_eq!(activity(now - 30_000, now), "now");
    }
}
