//! The Conversation actions menu (the header's `⋯` and a row's right-click)
//! and what each item does. Nothing here changes a Conversation: only its
//! Star and Labels.

use chat_archive_lib::Source;
use rune::{PopupAnchor, PopupItem, PopupMenu, Tx};

use crate::catalog::ConversationKey;
use crate::state::App;

pub const MENU_ANCHOR: &str = "conversation-actions";

pub fn open_conversation_menu(
    s: &mut App,
    key: &ConversationKey,
    anchor: PopupAnchor,
    tx: &mut Tx,
) {
    let Some(menu) = conversation_menu(s, key) else {
        return;
    };
    let key = key.clone();
    tx.popup_menu(menu, anchor, move |s: &mut App, picked, tx| {
        if let Some(picked) = picked {
            perform(s, &key, picked, tx);
        }
    });
}

/// The link to a Conversation in its Source; it may no longer exist there.
/// Gemini's export gives no link to a Canvas, only to Gemini itself.
pub fn source_url(key: &ConversationKey) -> String {
    match key.source {
        Source::Claude => format!("https://claude.ai/chat/{}", key.id),
        Source::ChatGpt => format!("https://chatgpt.com/c/{}", key.id),
        Source::Gemini if key.id.starts_with("canvas-") => "https://gemini.google.com/".into(),
        Source::Gemini => format!("https://gemini.google.com/app/{}", key.id),
    }
}

pub(crate) fn conversation_menu(s: &App, key: &ConversationKey) -> Option<PopupMenu> {
    s.catalog.get(key)?;
    let star = if s.is_starred(key) {
        "Remove star"
    } else {
        "Star"
    };
    let labels = s
        .labels
        .labels()
        .iter()
        .map(|label| {
            PopupItem::new(format!("label:{}", label.name), label.name.clone())
                .checked(s.labels.has(key.source, &key.id, &label.name))
        })
        .collect::<Vec<_>>();
    let mut label_menu = PopupMenu::new().items(labels);
    if !s.labels.labels().is_empty() {
        label_menu = label_menu.separator();
    }
    label_menu = label_menu.item(PopupItem::new("labels", "New label…"));
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("star", star))
        .submenu("Labels", label_menu)
        .separator()
        .item(PopupItem::new(
            "open-source",
            format!("Open in {}", key.source.display_name()),
        ))
        .item(PopupItem::new("open-readable", "Open readable copy"))
        .item(PopupItem::new("reveal", "Show in Finder"))
        .item(PopupItem::new("copy-id", "Copy conversation ID"));
    if s.semantic.is_on() {
        menu = menu
            .separator()
            .item(PopupItem::new("similar", "Find similar conversations"));
    }
    Some(menu)
}

pub fn perform(s: &mut App, key: &ConversationKey, action: &str, tx: &mut Tx) {
    let Some(entry) = s.catalog.get(key) else {
        return;
    };
    let dir = entry.dir.clone();
    match action {
        "star" => s.toggle_star(key),
        "labels" => s.open_label_picker(key),
        "similar" => s.find_similar(key),
        "copy-id" => {
            tx.copy(key.id.clone());
            s.toast("Conversation ID copied", Some(key.id.clone()), false);
        }
        "open-source" => {
            if let Err(error) = tx.open_url(&source_url(key)) {
                s.toast("Couldn't open the link", Some(error.to_string()), true);
            }
        }
        "open-readable" => {
            let readable = dir.join("conversation.md");
            if let Err(error) = tx.open_path(&readable) {
                s.toast(
                    "Couldn't open the readable copy",
                    Some(error.to_string()),
                    true,
                );
            }
        }
        "reveal" => {
            if let Err(error) = tx.reveal_path(&dir) {
                s.toast("Couldn't show the folder", Some(error.to_string()), true);
            }
        }
        _ => {
            if let Some(name) = action.strip_prefix("label:") {
                s.toggle_label(key, name);
            }
        }
    }
}

/// Stars or unstars the selected Conversation.
pub fn star_selected(s: &mut App) {
    if let Some(key) = s.selected.clone() {
        s.toggle_star(&key);
    }
}

pub fn label_selected(s: &mut App) {
    if let Some(key) = s.selected.clone() {
        s.open_label_picker(&key);
    }
}

#[cfg(test)]
mod tests {
    use rune::Runtime;

    use super::*;
    use crate::catalog::SidebarItem;

    fn demo() -> Runtime<App> {
        rune::App::new(crate::spec(|| crate::demo_app(false)))
            .headless_runtime((1280.0, 820.0), rune::Env::new(true, 1.0))
    }

    fn key_titled(rt: &Runtime<App>, title: &str) -> ConversationKey {
        rt.state
            .catalog
            .entries()
            .find(|entry| entry.title.contains(title))
            .map(|entry| entry.key())
            .unwrap_or_else(|| panic!("no demo conversation titled {title:?}"))
    }

    fn act(rt: &mut Runtime<App>, key: &ConversationKey, action: &str) {
        let (key, action) = (key.clone(), action.to_string());
        rt.update(move |s, tx| perform(s, &key, &action, tx));
    }

    fn starred_keys(rt: &Runtime<App>) -> Vec<ConversationKey> {
        let items = rt.state.items();
        let header = items.iter().position(
            |item| matches!(item, SidebarItem::Group { title, .. } if title == "Starred"),
        );
        let Some(start) = header else {
            return Vec::new();
        };
        items[start + 1..]
            .iter()
            .map_while(|item| match item {
                SidebarItem::Conversation(key) => Some(key.clone()),
                SidebarItem::Group { .. } => None,
            })
            .collect()
    }

    #[test]
    fn stars_lead_the_list_and_persist_in_the_archive() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry policy");
        assert_eq!(starred_keys(&rt).len(), 2, "the demo stars two");
        assert!(!starred_keys(&rt).contains(&key));

        act(&mut rt, &key, "star");
        assert!(starred_keys(&rt).contains(&key));
        let stars = rt.state.archive().unwrap().stars();
        assert!(stars.is_starred(key.source, &key.id), "kept in stars.json");
        assert_eq!(
            rt.state
                .items()
                .iter()
                .filter(|item| item.key() == key.row_key())
                .count(),
            1,
            "shown once, in the Starred section only"
        );

        act(&mut rt, &key, "star");
        assert!(!starred_keys(&rt).contains(&key));
        assert!(!stars.is_starred(key.source, &key.id));
    }

    #[test]
    fn menus_offer_star_or_remove_star_and_the_source_link() {
        let mut rt = demo();
        let key = key_titled(&rt, "Retry policy");
        let title = |rt: &Runtime<App>, id: &str| {
            conversation_menu(&rt.state, &key)
                .expect("menu")
                .find(id)
                .map(|item| item.title().to_string())
        };
        assert_eq!(title(&rt, "star").as_deref(), Some("Star"));
        assert_eq!(
            title(&rt, "open-source").as_deref(),
            Some("Open in Claude.ai")
        );
        act(&mut rt, &key, "star");
        assert_eq!(title(&rt, "star").as_deref(), Some("Remove star"));

        act(&mut rt, &key, "open-source");
        assert_eq!(
            rt.take_url_requests(),
            [format!("https://claude.ai/chat/{}", key.id)]
        );
        let chatgpt = key_titled(&rt, "Python script");
        assert_eq!(
            source_url(&chatgpt),
            format!("https://chatgpt.com/c/{}", chatgpt.id)
        );
    }

    #[test]
    fn the_readable_copy_and_folder_open_from_the_menu() {
        let mut rt = demo();
        let key = key_titled(&rt, "Kanelbullar");
        act(&mut rt, &key, "open-readable");
        act(&mut rt, &key, "reveal");
        let paths: Vec<_> = rt
            .take_path_requests()
            .into_iter()
            .map(|request| request.path)
            .collect();
        assert_eq!(paths.len(), 2, "{paths:?}");
        assert!(paths[0].ends_with("conversation.md") && paths[0].is_file());
        assert!(paths[1].join("meta.json").is_file());
    }
}
