//! The window: sidebar, the open Conversation (header, Thread, footer) and
//! the overlays (search palette, Settings, label picker, toasts).

mod glyphs;
pub mod labels;
mod overlays;
pub mod sidebar;
pub mod thread;

use chat_archive_lib::Source;
use rune::{Cx, El, FileDialogOptions, Spring, Tx, col, icon, row, text};
use rune_kit::shell::{PaneMotion, SidebarToggle, SplitView, Toolbar};
use rune_kit::{Badge, ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::{icons, provider_icons};

use crate::state::App;

pub fn view(s: &App, cx: &mut Cx<App>) -> El {
    let k: &'static Kit = rune_theme_opencode::kit(s.theme.is_dark(cx.system_dark()));
    let mut layer = Vec::new();
    let main = col()
        .key("main")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(overlays::find_bar(s, k))
        .child(thread::view(s, k))
        .child(footer(s, k));
    let shell = SplitView::new(main)
        .sidebar(
            &s.sidebar,
            |s: &mut App| &mut s.sidebar,
            sidebar::view(s, k),
        )
        .toolbar(toolbar(s, k))
        .titlebar_inset(cx.titlebar_inset())
        .frame_inset(8.0)
        .toolbar_in_panel()
        .sidebar_padding(18.0, 10.0)
        .sidebar_toggle(
            SidebarToggle::new()
                .size(ControlSize::Large)
                .past_lights(16.0)
                .edge(18.0)
                .gap(4.0)
                .in_header(),
        )
        .pane_motion(PaneMotion::new().spring(Spring::new(0.3, 0.0)))
        .reduced_motion(cx.is_reduced_motion())
        .build(k);
    overlays::palette(s, k, &mut layer);
    overlays::dialog(s, k, &mut layer);
    labels::picker(s, k, &mut layer);
    overlays::toasts(s, k, &mut layer);
    rune_kit::root(shell, layer)
}

fn toolbar(s: &App, k: &'static Kit) -> Toolbar {
    let Some(entry) = s.selected_entry() else {
        return Toolbar::new().title("Chat Archive");
    };
    let key = entry.key();
    let starred = s.is_starred(&key);
    let star_key = key.clone();
    let star = IconButton::from_el_with(move |ink| {
        if starred {
            icon(&glyphs::STAR_FILLED, 13.0).color(k.c.warning.icon)
        } else {
            icon(&glyphs::STAR, 13.0).color(ink)
        }
    })
    .control_size(ControlSize::Small)
    .variant(IconButtonVariant::GhostMuted)
    .label(if starred { "Remove star" } else { "Star" })
    .help(if starred {
        "Remove star (⌘D)"
    } else {
        "Star (⌘D)"
    })
    .on_press(move |s: &mut App| s.toggle_star(&star_key))
    .build(k)
    .key("header-star");
    let title = row()
        .key("header-title")
        .gap(6.0)
        .center_y()
        .shrink()
        .child(
            text(entry.title.clone())
                .font(k.ty.ui_medium)
                .color(k.c.text_base)
                .truncate(),
        )
        .child(star)
        .child(labels::header_labels(s, &key, k));
    let menu_key = key.clone();
    let menu = IconButton::new(&icons::OUTLINE_DOTS)
        .variant(IconButtonVariant::GhostMuted)
        .label("Conversation actions")
        .on_press(move |s: &mut App, tx: &mut Tx| {
            crate::actions::open_conversation_menu(
                s,
                &menu_key,
                crate::actions::MENU_ANCHOR.into(),
                tx,
            )
        })
        .build(k)
        .key(crate::actions::MENU_ANCHOR);
    let badge = Badge::new(key.source.display_name())
        .leading(source_mark(key.source, 12.0, k))
        .build(k);
    Toolbar::new()
        .leading(title)
        .trailing(row().gap(6.0).center_y().child(badge).child(menu))
}

fn footer(s: &App, k: &'static Kit) -> El {
    let Some(open) = &s.open else {
        return rune::el();
    };
    let left = row()
        .gap(6.0)
        .center_y()
        .shrink()
        .child(icon(&icons::FOLDER, 12.0).color(k.c.icon_faint))
        .child(
            text(s.relative_to_archive(&open.entry.dir))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .truncate_head(),
        );
    let mut models: Vec<&str> = Vec::new();
    for model in open
        .thread
        .iter()
        .flat_map(|thread| &thread.messages)
        .filter_map(|message| message.model.as_deref())
    {
        if !models.contains(&model) {
            models.push(model);
        }
    }
    let right = row()
        .gap(10.0)
        .center_y()
        .children((!models.is_empty()).then(|| {
            text(models.join(" · "))
                .font(k.ty.small)
                .color(k.c.text_faint)
                .key("footer-models")
        }));
    row()
        .key("footer")
        .w_full()
        .h(30.0)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .justify_between()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(left)
        .child(right)
}

/// The Source's mark: Anthropic's, OpenAI's or Google's logo.
pub fn source_mark(source: Source, size: f32, k: &Kit) -> El {
    let provider = match source {
        Source::Claude => "anthropic",
        Source::ChatGpt => "openai",
        Source::Gemini => "google",
    };
    match provider_icons::named(provider) {
        Some(mark) => icon(mark, size).color(k.c.icon_base),
        None => rune::el().size(size, size),
    }
}

/// Asks for the Archive's folder and switches to it.
pub fn choose_archive_folder(_: &mut App, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose your Chat Archive folder".into(),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |s: &mut App, result, _: &mut Tx| match result {
        Ok(Some(path)) => s.choose_archive(&path),
        Ok(None) => {}
        Err(error) => s.toast(
            "Couldn't show the folder dialog",
            Some(error.0.clone()),
            true,
        ),
    });
}
