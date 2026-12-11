//! `chat-archive-desktop`: a desktop browser for an Archive of Claude.ai and
//! ChatGPT conversations.
//!
//! `--demo` opens a generated demo Archive instead of yours, at a fixed
//! clock, which is what the golden snapshots render.

mod actions;
mod blocks;
mod catalog;
mod config;
mod demo;
mod labeling;
mod links;
mod scenes;
mod semantic;
mod state;
mod view;
mod workers;

use std::time::Duration;

use rune::{AppSpec, Chrome, Key, KeyEvent, Tx};

use crate::config::Settings;
use crate::state::App;

/// How long a headless `--settle` run waits for images to decode.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);

fn is_demo() -> bool {
    rune::extra_args().iter().any(|arg| arg == "--demo")
        || std::env::var_os("CHAT_ARCHIVE_DEMO").is_some()
}

/// Headless tooling runs render once from synchronously loaded data.
fn is_headless_tooling() -> bool {
    std::env::args().any(|arg| {
        matches!(
            arg.as_str(),
            "--snap" | "--tree" | "--script" | "--list-scenes"
        )
    })
}

fn init() -> App {
    let headless = is_headless_tooling();
    if is_demo() {
        return demo_app(!headless);
    }
    let settings = Settings::discover();
    let archive = settings.archive();
    let mut app = App::new(settings, archive, None, None, !headless);
    if headless {
        app.load_now();
    }
    app
}

/// The app on a freshly generated demo Archive, with the list loaded and
/// the first Conversation open.
pub fn demo_app(background: bool) -> App {
    let dir = tempfile::tempdir().expect("create a demo folder");
    let root = demo::build(dir.path()).expect("build the demo archive");
    let settings = Settings::at(dir.path().join("config.json"));
    let mut app = App::new(
        settings,
        Some(root),
        Some(dir),
        Some(demo::DEMO_NOW_MS),
        background,
    );
    app.load_now();
    app
}

fn setup(s: &mut App, waker: rune::Waker) {
    s.setup(waker);
}

fn poll(s: &mut App, clock: f64, tx: &mut Tx) -> bool {
    let changed = s.drain();
    let ticked = s.tick(clock);
    if s.catalog.needs_resort() || !s.toasts.is_empty() {
        tx.wake_after(Duration::from_millis(500));
    }
    changed || ticked
}

fn on_key(s: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if rune_kit::shell::is_sidebar_toggle(event) {
        s.sidebar.toggle();
        return true;
    }
    if event.is_command('k') {
        s.open_palette();
        return true;
    }
    if event.is_command('f') {
        s.open_find();
        return true;
    }
    if event.is_command(',') {
        s.open_settings();
        return true;
    }
    if event.is_command('d') {
        actions::star_selected(s);
        return true;
    }
    if tx.text_focused() || s.palette.is_some() || s.dialog.is_some() || s.label_picker.is_some() {
        return false;
    }
    if matches!(&event.key, Key::Text(text) if text == "l") && !event.mods.cmd {
        actions::label_selected(s);
        return true;
    }
    let forward = match &event.key {
        Key::Down => true,
        Key::Up => false,
        Key::Text(text) if text == "j" && !event.mods.cmd => true,
        Key::Text(text) if text == "k" && !event.mods.cmd => false,
        Key::Enter => {
            if let Some(key) = s.selected.clone() {
                s.select(key.clone());
                tx.scroll_into_view(key.row_key());
            }
            return true;
        }
        _ => return false,
    };
    s.touch_sidebar(tx.t());
    if let Some(key) = s.select_neighbour(forward) {
        tx.scroll_into_view(key.row_key());
    }
    true
}

fn spec(init: fn() -> App) -> AppSpec<App> {
    AppSpec {
        min_size: Some((720.0, 480.0)),
        scenes: scenes::SCENES,
        fonts: rune_theme_opencode::FONTS,
        families: rune_theme_opencode::FAMILIES,
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Chat Archive", (1280.0, 820.0), init, view::view)
    }
}

/// A bundled app gets its icon from `Chat Archive.app`; `cargo run` would
/// otherwise show the generic executable icon in the Dock.
fn show_icon_when_unbundled() {
    let bundled = std::env::current_exe()
        .is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"));
    if !bundled {
        let _ = rune::set_app_icon(include_bytes!("../assets/AppIcon.icns").as_slice());
    }
}

fn main() {
    show_icon_when_unbundled();
    let chrome = Chrome {
        full_size_content: true,
        traffic_lights: Some((16.0, 25.0)),
        drag_regions: true,
    };
    rune::App::new(spec(init))
        .chrome(chrome)
        .settle_ready(SETTLE_TIMEOUT, App::settled)
        .run();
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use chat_archive_lib::Source;

    use super::*;
    use crate::state::IndexStatus;

    fn wait_for(app: &mut App, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !done(app) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            app.drain();
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Reads (never writes) the Archive in `CHAT_ARCHIVE`: lists it, opens a
    /// Conversation from each Source and finds one by words inside it.
    /// `CHAT_ARCHIVE=… cargo test -p chat-archive-gui -- --ignored real_archive`
    #[test]
    #[ignore = "needs a real archive in CHAT_ARCHIVE"]
    fn real_archive_lists_opens_and_searches() {
        let root = std::env::var_os(config::ARCHIVE_ENV).expect("CHAT_ARCHIVE");
        let config = tempfile::tempdir().unwrap();
        let settings = Settings::at(config.path().join("config.json"));
        let mut app = App::new(settings, Some(root.into()), None, None, true);
        wait_for(&mut app, "the list", |app| app.catalog.is_loaded());
        println!("{} conversations", app.catalog.len());
        assert!(app.catalog.len() > 0);

        for source in Source::ALL {
            let key = app
                .catalog
                .entries()
                .find(|entry| entry.meta.source == source && entry.meta.message_count > 2)
                .map(|entry| entry.key())
                .expect("a conversation from each source");
            app.select(key.clone());
            wait_for(&mut app, "the thread", |app| {
                app.open.as_ref().is_some_and(|open| open.thread.is_some())
            });
            let open = app.open.as_ref().unwrap();
            assert!(open.error.is_none(), "{:?}", open.error);
            println!(
                "{source:?}: {} rows in {:?}",
                open.blocks.len(),
                open.entry.title
            );
            assert!(open.blocks.len() > 2);
        }

        wait_for(&mut app, "the search index", |app| {
            matches!(app.index, IndexStatus::Ready | IndexStatus::Failed(_))
        });
        if let IndexStatus::Failed(error) = &app.index {
            panic!("the search index failed: {error}");
        }
        app.open_palette();
        app.palette.as_mut().unwrap().edit = rune::TextEdit::new("pedagogerna");
        app.update_palette();
        wait_for(&mut app, "search results", |app| {
            app.palette
                .as_ref()
                .is_some_and(|p| p.answered == "pedagogerna")
        });
        let palette = app.palette.as_ref().unwrap();
        let with_snippets = palette
            .hits
            .iter()
            .filter(|hit| hit.snippet.is_some())
            .count();
        println!("{} hits, {with_snippets} with snippets", palette.hits.len());
        assert!(with_snippets > 0, "words inside conversations are found");
    }
}
