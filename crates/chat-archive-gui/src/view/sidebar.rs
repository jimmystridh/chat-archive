//! The sidebar: search, the Source filter and sort order, the Conversation
//! list grouped by date (Starred first), Labels and Settings.

use std::borrow::Cow;

use chat_archive_lib::Source;
use rune::Shadow;
use rune::{Cursor, El, PopupMenu, Tx, col, icon, row, text};
use rune_kit::shell::{Sidebar, SidebarHeader, SidebarRow};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, Kit};
use rune_theme_opencode::icons;

use crate::catalog::{ConversationKey, Entry, RecentOrder, SidebarItem, relative_time};
use crate::state::App;
use crate::view::{glyphs, labels, source_mark};

const ROW_HEIGHT: f32 = 46.0;

pub fn view(s: &App, k: &'static Kit) -> El {
    let items = s.items();
    let search = SidebarRow::new("Search conversations")
        .icon(&icons::MAGNIFYING_GLASS)
        .detail("⌘K")
        .height(32.0)
        .on_select(|s: &mut App, _| s.open_palette())
        .build(k)
        .key("sidebar-search");
    let order = row()
        .key("recent-order-row")
        .w_full()
        .pl(8.0)
        .gap(2.0)
        .center_y()
        .child(text("Sort by").font(k.ty.small).color(k.c.text_faint))
        .child(
            menu_button(s.recent_order.label(), "Sort conversations by", k)
                .key("recent-order")
                .on_press(open_order_menu),
        );
    let settings = SidebarRow::new("Settings")
        .icon(&icons::SETTINGS_GEAR)
        .detail("⌘,")
        .height(32.0)
        .on_select(|s: &mut App, _| s.open_settings())
        .build(k)
        .key("sidebar-settings");

    let mut sidebar = Sidebar::new()
        .label("Conversations")
        .inset(0.0)
        .header_gap(6.0)
        .header_padding(0.0, 10.0)
        .row_gap(2.0)
        .header(search)
        .header(source_filter(s.filter, k))
        .header(order);
    if let Some(label_filter) = labels::filter_bar(s, k) {
        sidebar = sidebar.header(label_filter);
    }
    if let Some(labels_section) = labels::section(s, k) {
        sidebar = sidebar.footer(labels_section);
    }
    sidebar = sidebar.footer(settings);
    let body = if items.is_empty() {
        let message = if s.archive().is_none() {
            "No archive chosen"
        } else if !s.catalog.is_loaded() {
            "Loading…"
        } else if s.label_filter.is_active() {
            "No conversations with these labels"
        } else if s.filter.is_some() && s.catalog.len() > 0 {
            "No conversations from this source"
        } else {
            "No conversations"
        };
        sidebar
            .body(
                col()
                    .pt(24.0)
                    .items_center()
                    .child(text(message).font(k.ty.ui).color(k.c.text_faint)),
            )
            .build(k)
    } else {
        sidebar
            .row_height(ROW_HEIGHT)
            .virtual_rows(
                items.len(),
                |s: &App, i| Cow::Owned(s.items().get(i).map(SidebarItem::key).unwrap_or_default()),
                move |s: &App, i| item_row(s, i, k),
            )
            .build(k)
    };
    body.on_hover_change(|s: &mut App, inside, tx: &mut Tx| s.hover_sidebar(inside, tx.t()))
}

fn item_row(s: &App, i: usize, k: &'static Kit) -> El {
    match s.items().get(i) {
        Some(SidebarItem::Group {
            key,
            title,
            count,
            collapsed,
        }) => {
            let group = key.clone();
            SidebarHeader::new(title.clone())
                .count(*count)
                .collapsed(*collapsed)
                .on_toggle(move |s: &mut App, _| s.toggle_group(&group))
                .build(k)
        }
        Some(SidebarItem::Conversation(key)) => {
            let Some(entry) = s.catalog.get(key) else {
                return rune::el();
            };
            let select_key = key.clone();
            let menu_key = key.clone();
            SidebarRow::new(entry.title.clone())
                .height(ROW_HEIGHT)
                .avatar(source_mark(key.source, 16.0, k))
                .subtitle(entry.subtitle())
                .trailing(row_actions(s, key, entry, k))
                .selected(s.selected.as_ref() == Some(key))
                .on_select(move |s: &mut App, tx| {
                    s.touch_sidebar(tx.t());
                    s.select(select_key.clone());
                })
                .build(k)
                .on_secondary_press(move |s: &mut App, press, tx: &mut Tx| {
                    crate::actions::open_conversation_menu(s, &menu_key, press.into(), tx);
                })
        }
        None => rune::el(),
    }
}

/// The row's time (after its Labels' dots, and a filled star when Starred),
/// which gives way under the pointer to a star toggle in the same width, so
/// the row never reflows.
fn row_actions(s: &App, key: &ConversationKey, entry: &Entry, k: &'static Kit) -> El {
    const WIDTH: f32 = 48.0;
    let starred = s.is_starred(key);
    let conversation_labels = s.conversation_labels(key);
    let dots = labels::row_dots(&conversation_labels, k);
    let width = WIDTH + conversation_labels.len().min(labels::ROW_DOTS) as f32 * 10.0;
    let time = relative_time(entry.time_ms(s.catalog.order_by()), s.now_ms());
    let at_rest = row()
        .key("at-rest")
        .w(width)
        .h_full()
        .gap(4.0)
        .center_y()
        .justify_end()
        .children(dots)
        .children(starred.then(|| {
            icon(&glyphs::STAR_FILLED, 11.0)
                .color(k.c.warning.icon)
                .a11y_hidden()
        }))
        .child(
            text(time)
                .font(k.ty.small)
                .color(k.c.text_faint)
                .a11y_hidden(),
        )
        .group_opacity(1.0, 0.0);

    let star_key = key.clone();
    let star = IconButton::from_el_with(move |ink| {
        if starred {
            icon(&glyphs::STAR_FILLED, 14.0).color(k.c.warning.icon)
        } else {
            icon(&glyphs::STAR, 14.0).color(ink)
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
    .key("star")
    .focusable(false);

    let hovered = row()
        .key("on-hover")
        .w(width)
        .h_full()
        .gap(2.0)
        .center_y()
        .justify_end()
        .absolute(0.0, 0.0)
        .group_opacity(0.0, 1.0)
        .child(star);
    row()
        .key("row-actions")
        .w(width)
        .h_full()
        .child(at_rest)
        .child(hovered)
}

fn open_order_menu(s: &mut App, tx: &mut Tx) {
    let options = RecentOrder::ALL
        .iter()
        .map(|order| (order.setting().to_string(), order.label().to_string()));
    let menu = PopupMenu::picker(options, s.recent_order.setting());
    tx.popup_menu(menu, "recent-order", |s: &mut App, picked, _| {
        if let Some(picked) = picked {
            s.set_recent_order(RecentOrder::from_setting(picked));
        }
    });
}

/// A compact label-and-chevron button that opens a picker menu.
fn menu_button(label: &str, accessible: &'static str, k: &Kit) -> El {
    row()
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(k.radius.md)
        .hover_fill(k.c.surface_hover)
        .cursor(Cursor::Pointer)
        .role("button")
        .label(accessible)
        .child(
            text(label.to_string())
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
        )
        .child(icon(&icons::CHEVRON_DOWN, 12.0).color(k.c.icon_faint))
}

/// All · Claude · ChatGPT: equal segments with the chosen one raised inside
/// an inset groove, sized by the sidebar rather than a fixed width.
fn source_filter(current: Option<Source>, k: &Kit) -> El {
    const HEIGHT: f32 = 30.0;
    const INSET: f32 = 3.0;
    // The theme's raised surfaces are darker than its groove in dark mode, so
    // the chosen segment would read as pressed in; pick tones that lift it.
    let (groove, raised) = if k.dark {
        (k.c.surface_base, k.c.surface_weak)
    } else {
        (k.c.surface_weak, k.c.surface_raised)
    };
    let segment = |label: &'static str, key: &'static str, source: Option<Source>| {
        let on = current == source;
        let segment = row()
            .key(key)
            .grow(1.0)
            .min_w(0.0)
            .h(HEIGHT - 2.0 * INSET)
            .center()
            .radius(k.radius.md - INSET / 2.0)
            .cursor(Cursor::Pointer)
            .role("radio")
            .checked(on)
            .label(label)
            .on_press(move |s: &mut App| s.set_filter(source))
            .child(text(label).font(k.ty.small_medium).truncate().color(if on {
                k.c.text_strong
            } else {
                k.c.text_muted
            }));
        if on {
            segment.fill(raised).box_shadow(Shadow {
                spread: 0.5,
                color: k.c.border_base,
                ..Default::default()
            })
        } else {
            segment.hover_fill(k.c.surface_hover)
        }
    };
    row()
        .key("source-filter")
        .role("radiogroup")
        .label("Show conversations from")
        .w_full()
        .min_w(0.0)
        .h(HEIGHT)
        .padding(INSET)
        .gap(2.0)
        .radius(k.radius.md + INSET / 2.0)
        .fill(groove)
        .box_shadow(Shadow {
            spread: 0.5,
            color: k.c.border_weak,
            ..Default::default()
        })
        .child(segment("All", "all", None))
        .child(segment("Claude", "claude", Some(Source::Claude)))
        .child(segment("ChatGPT", "chatgpt", Some(Source::ChatGpt)))
        .child(segment("Gemini", "gemini", Some(Source::Gemini)))
}
