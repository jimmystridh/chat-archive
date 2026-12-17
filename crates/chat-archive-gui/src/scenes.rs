//! Named states for `--snap --scene NAME --demo`: the golden screenshots.

use chat_archive_lib::SearchIndex;

use crate::blocks::BlockKind;
use crate::state::{App, IndexStatus};

type Scene = (&'static str, fn(&mut App));

pub const SCENES: &[Scene] = &[
    ("empty", App::forget_archive),
    ("list", |_| {}),
    ("claude", claude),
    ("chatgpt", |s| open(s, "Rita en ekorre")),
    ("gemini", |s| open(s, "Which trains go")),
    ("palette", palette),
    ("settings", |s| {
        #[cfg(semantic)]
        semantic_demo(s);
        word_index(s);
        s.open_settings();
    }),
    ("label-filter", |s| {
        s.toggle_label_filter("resor");
        open(s, "Sunset over Visby");
    }),
    ("label-picker", |s| {
        open(s, "Kanelbullar");
        if let Some(key) = s.selected.clone() {
            s.open_label_picker(&key);
        }
    }),
    ("find", find),
    ("created", |s| {
        s.set_recent_order(crate::catalog::RecentOrder::Created);
    }),
    ("semantic-offer", |s| {
        s.semantic = crate::semantic::SemanticView::Off;
        s.semantic_prompt = true;
    }),
    #[cfg(semantic)]
    ("semantic-search", semantic_search),
    #[cfg(semantic)]
    ("similar", similar),
];

/// Selects the first Conversation whose title contains `needle` and reads
/// its Thread on this thread.
pub fn open(s: &mut App, needle: &str) {
    let Some(key) = s
        .catalog
        .entries()
        .find(|entry| entry.title.contains(needle))
        .map(|entry| entry.key())
    else {
        return;
    };
    s.select(key);
    s.load_open_now();
}

/// A Claude conversation with its thinking and tool call opened.
fn claude(s: &mut App) {
    open(s, "Retry policy");
    let opened: Vec<String> = s
        .open
        .iter()
        .flat_map(|open| &open.blocks)
        .filter(|block| matches!(block.kind, BlockKind::Thinking(_) | BlockKind::Tool(_)))
        .map(|block| block.key.clone())
        .collect();
    for key in opened {
        s.toggle_block(&key);
    }
}

/// The word index of the demo Archive, built on this thread.
fn word_index(s: &mut App) -> Option<(SearchIndex, Vec<chat_archive_lib::Stored>)> {
    let archive = s.archive()?;
    let conversations = archive.conversations().ok()?;
    let index = SearchIndex::open(&s.data_dir(archive).join("search.sqlite")).ok()?;
    index.sync(&conversations, |_| {}).ok()?;
    s.index = IndexStatus::Ready;
    Some((index, conversations))
}

fn type_in_palette(s: &mut App, query: &str) {
    s.open_palette();
    if let Some(palette) = &mut s.palette {
        palette.edit = rune::TextEdit::new(query);
        palette.edit.focused = true;
    }
    s.update_palette();
}

/// Words only: semantic search stays out of this scene.
fn palette(s: &mut App) {
    const QUERY: &str = "Visby";
    s.semantic = crate::semantic::SemanticView::Off;
    type_in_palette(s, QUERY);
    let Some((index, _)) = word_index(s) else {
        return;
    };
    if let Ok(hits) = index.search(QUERY, 20) {
        s.apply_search_results(QUERY.into(), hits);
    }
}

/// The demo Archive embedded with the stand-in model, as if semantic search
/// had been on for a while.
#[cfg(semantic)]
fn semantic_demo(s: &mut App) -> Option<chat_archive_lib::SemanticIndex> {
    use chat_archive_lib::semantic::WordHashEmbedder;
    let conversations = s.archive()?.conversations().ok()?;
    let index = s.semantic_search.as_ref()?.open_index().ok()?;
    index
        .sync(
            &conversations,
            &mut WordHashEmbedder,
            |_| {},
            &Default::default(),
        )
        .ok()?;
    s.semantic = crate::semantic::SemanticView::Ready {
        conversations: index.stats().ok()?.conversations,
    };
    Some(index)
}

/// A search whose words only some Conversations have: the rest are found
/// by meaning and tagged Similar.
#[cfg(semantic)]
fn semantic_search(s: &mut App) {
    use chat_archive_lib::semantic::{Meaning, SearchMode, WordHashEmbedder, hybrid};
    const QUERY: &str = "färja till Gotland";
    let Some(semantic_index) = semantic_demo(s) else {
        return;
    };
    type_in_palette(s, QUERY);
    let Some((words, _)) = word_index(s) else {
        return;
    };
    let meaning = Meaning {
        index: &semantic_index,
        embedder: &mut WordHashEmbedder,
    };
    if let Ok(hits) = hybrid::search(&words, Some(meaning), QUERY, SearchMode::Both, 20, None) {
        s.apply_search_results(QUERY.into(), hits);
    }
}

/// "Find similar conversations" on an open one.
#[cfg(semantic)]
fn similar(s: &mut App) {
    let Some(index) = semantic_demo(s) else {
        return;
    };
    open(s, "Planera Gotlandsresan");
    let Some(key) = s.selected.clone() else {
        return;
    };
    s.find_similar(&key);
    if let Ok(hits) = index.similar(key.source, &key.id, 20) {
        s.apply_similar_results(key, chat_archive_lib::semantic::hybrid::meaning_hits(hits));
    }
}

fn find(s: &mut App) {
    open(s, "Planera Gotlandsresan");
    s.open_find();
    if let Some(find) = &mut s.find {
        find.edit = rune::TextEdit::new("Visby");
    }
    s.refresh_find();
}
