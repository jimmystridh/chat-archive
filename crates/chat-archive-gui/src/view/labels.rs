//! How Labels look: dots on rows, chips in the header and the sidebar's
//! filter bar, the sidebar's Labels section and the label picker.

use chat_archive_lib::{Label, LabelColor};
use rune::{Color, Cursor, El, Key, KeyEvent, Tx, col, icon, row, text};
use rune_kit::shell::{SidebarHeader, SidebarRow};
use rune_kit::{
    Button, ButtonVariant, ControlSize, Dialog as KitDialog, IconButton, IconButtonVariant, Kit,
    TextInput,
};
use rune_theme_opencode::icons;

use crate::catalog::ConversationKey;
use crate::labeling::PickerOption;
use crate::state::{App, Dialog, SettingsForm};
use crate::view::glyphs;

/// The sidebar shows this many Labels before its section scrolls.
const SECTION_ROWS: f32 = 6.0;
const SECTION_ROW_HEIGHT: f32 = 28.0;
/// A row shows at most this many dots.
pub const ROW_DOTS: usize = 3;

pub struct Tones {
    pub dot: Color,
    pub fill: Color,
    pub ink: Color,
}

pub fn tones(color: LabelColor, k: &Kit) -> Tones {
    let (hue, chroma) = match color {
        LabelColor::Orange => (55.0, 1.0),
        LabelColor::Blue => (255.0, 1.0),
        LabelColor::Green => (150.0, 0.9),
        LabelColor::Purple => (295.0, 1.0),
        LabelColor::Teal => (195.0, 0.8),
        LabelColor::Pink => (350.0, 1.0),
        LabelColor::Gray => (0.0, 0.0),
    };
    if k.dark {
        Tones {
            dot: rune::oklch_mapped(0.74, 0.14 * chroma, hue),
            fill: rune::oklch_mapped(0.32, 0.05 * chroma, hue),
            ink: rune::oklch_mapped(0.88, 0.07 * chroma, hue),
        }
    } else {
        Tones {
            dot: rune::oklch_mapped(0.68, 0.16 * chroma, hue),
            fill: rune::oklch_mapped(0.95, 0.03 * chroma, hue),
            ink: rune::oklch_mapped(0.44, 0.12 * chroma, hue),
        }
    }
}

pub fn dot(color: LabelColor, size: f32, k: &Kit) -> El {
    rune::el()
        .w(size)
        .h(size)
        .radius(size / 2.0)
        .fill(tones(color, k).dot)
        .a11y_hidden()
}

/// The dots a row shows for its Conversation's Labels.
pub fn row_dots(labels: &[&Label], k: &Kit) -> Option<El> {
    if labels.is_empty() {
        return None;
    }
    let names: Vec<&str> = labels.iter().map(|label| label.name.as_str()).collect();
    Some(
        row()
            .key("label-dots")
            .gap(3.0)
            .center_y()
            .help(names.join(", "))
            .children(labels.iter().take(ROW_DOTS).map(|l| dot(l.color, 7.0, k))),
    )
}

/// A chip's remove button: what it says before the Label's name, and what
/// it does.
pub type Remove = (&'static str, Box<dyn Fn(&mut App) + 'static>);

/// A Label as a tinted pill, with a remove button when `remove` is given.
pub fn chip(label: &Label, remove: Option<Remove>, k: &'static Kit) -> El {
    let tones = tones(label.color, k);
    let mut chip = row()
        .key(format!("chip/{}", label.name))
        .h(22.0)
        .pl(8.0)
        .pr(if remove.is_some() { 3.0 } else { 9.0 })
        .gap(5.0)
        .center_y()
        .radius(11.0)
        .fill(tones.fill)
        .child(dot(label.color, 7.0, k))
        .child(
            text(label.name.clone())
                .font(k.ty.small_medium)
                .color(tones.ink),
        );
    if let Some((verb, remove)) = remove {
        let ink = tones.ink;
        chip = chip.child(
            row()
                .key("chip-remove")
                .w(16.0)
                .h(16.0)
                .center()
                .radius(8.0)
                .hover_fill(k.c.surface_hover)
                .cursor(Cursor::Pointer)
                .role("button")
                .label(format!("{verb} {}", label.name))
                .on_press(move |s: &mut App| remove(s))
                .child(icon(&icons::CLOSE_SMALL, 12.0).color(ink)),
        );
    }
    chip
}

/// The selected Conversation's Labels after its title, and a button to change
/// them (also `L`).
pub fn header_labels(s: &App, key: &ConversationKey, k: &'static Kit) -> El {
    let chips = s.conversation_labels(key).into_iter().map(|label| {
        let (key, name) = (key.clone(), label.name.clone());
        chip(
            label,
            Some((
                "Remove label",
                Box::new(move |s: &mut App| s.set_label(&key, &name, false)),
            )),
            k,
        )
    });
    let picker_key = key.clone();
    let add = IconButton::new(&glyphs::TAG)
        .control_size(ControlSize::Small)
        .variant(IconButtonVariant::GhostMuted)
        .label("Labels")
        .help("Labels (L)")
        .on_press(move |s: &mut App| s.open_label_picker(&picker_key))
        .build(k)
        .key("header-labels");
    row()
        .key("header-label-chips")
        .gap(4.0)
        .center_y()
        .children(chips)
        .child(add)
}

/// The active label filter, under the view controls.
pub fn filter_bar(s: &App, k: &'static Kit) -> Option<El> {
    if !s.label_filter.is_active() {
        return None;
    }
    let chips = s.label_filter.names.iter().filter_map(|name| {
        let label = s.labels.label(name)?;
        let name = name.clone();
        Some(chip(
            label,
            Some((
                "Stop filtering by",
                Box::new(move |s: &mut App| s.toggle_label_filter(&name)),
            )),
            k,
        ))
    });
    let quiet_button = |key: &'static str, label: &str, accessible: &'static str| {
        row()
            .key(key)
            .h(22.0)
            .px(6.0)
            .gap(3.0)
            .center_y()
            .radius(k.radius.sm)
            .hover_fill(k.c.surface_hover)
            .cursor(Cursor::Pointer)
            .role("button")
            .label(accessible)
            .child(
                text(label.to_string())
                    .font(k.ty.small_medium)
                    .color(k.c.text_muted),
            )
    };
    let matching = quiet_button(
        "label-match",
        s.label_filter.matching.label(),
        "Match any or all of these labels",
    )
    .help("Show conversations with any of these labels, or with all of them")
    .on_press(|s: &mut App| s.toggle_label_match());
    let clear = quiet_button("label-filter-clear", "Clear", "Clear the label filter")
        .on_press(|s: &mut App| s.clear_label_filter());
    Some(
        row()
            .key("label-filter")
            .w_full()
            .flex_wrap()
            .gap(4.0)
            .padding(6.0)
            .center_y()
            .radius(k.radius.md)
            .fill(k.c.surface_raised)
            .border(1.0, k.c.border_weak)
            .child(matching)
            .children(chips)
            .child(rune::el().grow(1.0))
            .child(clear),
    )
}

/// Every Label with how many Conversations in the list have it; a click filters
/// the list by it, another click stops.
pub fn section(s: &App, k: &'static Kit) -> Option<El> {
    let labels = s.labels.labels();
    if labels.is_empty() {
        return None;
    }
    let header = SidebarHeader::new("Labels")
        .count(labels.len())
        .collapsed(!s.labels_open)
        .on_toggle(|s: &mut App, _| s.toggle_labels_section())
        .build(k)
        .key("labels-header");
    let mut section = col()
        .key("labels-section")
        .w_full()
        .gap(2.0)
        .pt(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(header);
    if s.labels_open {
        let rows = labels.iter().map(|label| {
            let active = s.label_filter.names.contains(&label.name);
            let name = label.name.clone();
            SidebarRow::new(label.name.clone())
                .height(SECTION_ROW_HEIGHT)
                .avatar(dot(label.color, 9.0, k))
                .detail(s.label_count(&label.name).to_string())
                .selected(active)
                .on_select(move |s: &mut App, _| s.toggle_label_filter(&name))
                .build(k)
                .key(format!("label/{}", label.name))
        });
        section = section.child(
            col()
                .key("labels-list")
                .w_full()
                .gap(2.0)
                .max_h(SECTION_ROWS * (SECTION_ROW_HEIGHT + 2.0))
                .scroll(Default::default())
                .children(rows),
        );
    }
    Some(section)
}

/// The label picker: type to narrow the Labels or to name a new one; Enter
/// ticks the highlighted one.
pub fn picker(s: &App, k: &'static Kit, layer: &mut Vec<El>) {
    let Some(picker) = &s.label_picker else {
        return;
    };
    let title = s
        .catalog
        .get(&picker.key)
        .map(|entry| entry.title.clone())
        .unwrap_or_default();
    let input = TextInput::new(&picker.edit)
        .placeholder("Filter or create a label")
        .leading_icon(&glyphs::TAG)
        .plain()
        .on_edit_opt(|s: &mut App| s.label_picker.as_mut().map(|p| &mut p.edit))
        .on_change(|s: &mut App, _| s.picker_typed())
        .on_key(picker_key)
        .on_submit(|s: &mut App, _| {
            let index = s.label_picker.as_ref().map_or(0, |p| p.selected);
            s.pick_label_option(index);
        })
        .build(k)
        .key("label-picker-input");
    let options = s.picker_options();
    let rows: Vec<El> = options
        .iter()
        .enumerate()
        .map(|(i, option)| option_row(s, i, option, i == picker.selected, k))
        .collect();
    let list = if rows.is_empty() {
        col().w_full().py(16.0).items_center().child(
            text("Type a name to create your first label")
                .font(k.ty.small)
                .color(k.c.text_faint),
        )
    } else {
        col()
            .key("label-options")
            .w_full()
            .max_h(300.0)
            .scroll(Default::default())
            .px(6.0)
            .gap(1.0)
            .children(rows)
    };
    KitDialog::new("label-picker", "Labels")
        .header(false)
        .width(340.0)
        .fit()
        .body_padded(false)
        .open(true)
        .on_close(|s: &mut App| s.label_picker = None)
        .child(
            col().w_full().px(14.0).pt(12.0).gap(2.0).child(
                text(format!("Labels for “{title}”"))
                    .font(k.ty.small)
                    .color(k.c.text_faint)
                    .truncate(),
            ),
        )
        .child(col().w_full().px(8.0).pt(4.0).pb(4.0).child(input))
        .child(list)
        .child(
            row()
                .w_full()
                .px(14.0)
                .py(8.0)
                .gap(12.0)
                .child(
                    text("↵ tick or create · esc close")
                        .font(k.ty.small)
                        .color(k.c.text_faint),
                )
                .child(rune::el().grow(1.0))
                .child(
                    text("Manage in Settings")
                        .font(k.ty.small)
                        .color(k.c.text_faint),
                ),
        )
        .build(k, layer);
}

fn option_row(s: &App, index: usize, option: &PickerOption, selected: bool, k: &'static Kit) -> El {
    let base = row()
        .w_full()
        .h(32.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(k.radius.md)
        .fill(if selected {
            k.c.surface_raised_hover
        } else {
            Color::TRANSPARENT
        })
        .hover_fill(k.c.surface_hover)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut App| s.pick_label_option(index));
    match option {
        PickerOption::Label { label, checked } => base
            .key(format!("label-option/{}", label.name))
            .role("checkbox")
            .checked(*checked)
            .label(label.name.clone())
            .child(check_box(*checked, k))
            .child(dot(label.color, 8.0, k))
            .child(
                text(label.name.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .grow(1.0)
                    .truncate(),
            )
            .child(
                text(s.label_count(&label.name).to_string())
                    .font(k.ty.small)
                    .color(k.c.text_faint),
            ),
        PickerOption::Create(name) => base
            .key("label-option-create")
            .role("button")
            .label(format!("Create label {name}"))
            .child(icon(&icons::PLUS_SMALL, 16.0).color(k.c.icon_base))
            .child(text("Create").font(k.ty.ui).color(k.c.text_base))
            .child(
                text(format!("“{name}”"))
                    .font(k.ty.ui_medium)
                    .color(k.c.text_strong)
                    .truncate(),
            ),
    }
}

fn check_box(checked: bool, k: &Kit) -> El {
    let frame = row().w(16.0).h(16.0).center().radius(4.0);
    if checked {
        frame
            .fill(k.c.text_strong)
            .child(icon(&icons::CHECK_SMALL, 14.0).color(k.c.surface_base))
    } else {
        frame.border(1.0, k.c.border_base)
    }
}

fn picker_key(s: &mut App, event: &KeyEvent, _: &mut Tx) -> bool {
    match event.key {
        Key::Down => {
            s.move_picker_selection(true);
            true
        }
        Key::Up => {
            s.move_picker_selection(false);
            true
        }
        Key::Escape => {
            s.label_picker = None;
            true
        }
        _ => false,
    }
}

/// Settings › Labels: rename (Enter), recolour (the dot) or delete each Label
/// everywhere at once. Deleting asks first and never touches the Conversations.
pub fn settings_list(s: &App, form: &SettingsForm, k: &'static Kit) -> El {
    const VISIBLE_ROWS: f32 = 5.0;
    const ROW_HEIGHT: f32 = 38.0;
    if form.labels.is_empty() {
        return text("Labels you create from a conversation appear here.")
            .font(k.ty.small)
            .color(k.c.text_faint)
            .key("settings-no-labels");
    }
    col()
        .key("settings-labels")
        .w_full()
        .gap(6.0)
        .max_h(VISIBLE_ROWS * ROW_HEIGHT)
        .scroll(Default::default())
        .children(settings_rows(s, form, k))
}

fn settings_rows(s: &App, form: &SettingsForm, k: &'static Kit) -> Vec<El> {
    form.labels
        .iter()
        .filter_map(|(name, edit)| {
            let label = s.labels.label(name)?;
            let count = s.labels.count(name);
            let conversations = if count == 1 {
                "1 conversation".to_string()
            } else {
                format!("{count} conversations")
            };
            if form.confirm_delete.as_deref() == Some(name.as_str()) {
                let delete = name.clone();
                return Some(
                    row()
                        .key(format!("settings-label/{name}"))
                        .w_full()
                        .h(32.0)
                        .gap(10.0)
                        .center_y()
                        .child(dot(label.color, 10.0, k))
                        .child(
                            text(format!("Delete “{name}” from {conversations}?"))
                                .font(k.ty.ui)
                                .color(k.c.text_base)
                                .grow(1.0)
                                .truncate(),
                        )
                        .child(
                            Button::new("Cancel")
                                .variant(ButtonVariant::Ghost)
                                .on_press(|s: &mut App| s.ask_delete_label(None))
                                .build(k)
                                .key("label-delete-cancel"),
                        )
                        .child(
                            Button::new("Delete")
                                .on_press(move |s: &mut App| s.delete_label(&delete))
                                .build(k)
                                .key("label-delete-confirm"),
                        ),
                );
            }
            let (field, colour, trash) = (name.clone(), name.clone(), name.clone());
            let anchor = format!("label-color/{name}");
            let menu_anchor = anchor.clone();
            let swatch = row()
                .key(anchor)
                .w(24.0)
                .h(24.0)
                .center()
                .radius(12.0)
                .hover_fill(k.c.surface_hover)
                .cursor(Cursor::Pointer)
                .role("button")
                .label(format!("Colour of {name}"))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    open_color_menu(s, &colour, menu_anchor.clone(), tx)
                })
                .child(dot(label.color, 12.0, k));
            let input = TextInput::new(edit)
                .on_edit_opt(move |s: &mut App| match &mut s.dialog {
                    Some(Dialog::Settings(form)) => form
                        .labels
                        .iter_mut()
                        .find(|(stored, _)| *stored == field)
                        .map(|(_, edit)| edit),
                    _ => None,
                })
                .on_submit({
                    let name = name.clone();
                    move |s: &mut App, _| s.commit_label_name(&name)
                })
                .build(k)
                .key(format!("label-name/{name}"))
                .grow(1.0);
            let delete = IconButton::new(&icons::TRASH)
                .control_size(ControlSize::Small)
                .variant(IconButtonVariant::GhostMuted)
                .label(format!("Delete {name}"))
                .on_press(move |s: &mut App| s.ask_delete_label(Some(&trash)))
                .build(k)
                .key(format!("label-delete/{name}"));
            Some(
                row()
                    .key(format!("settings-label/{name}"))
                    .w_full()
                    .gap(10.0)
                    .center_y()
                    .child(swatch)
                    .child(input)
                    .child(
                        text(conversations)
                            .font(k.ty.small)
                            .color(k.c.text_faint)
                            .w(80.0),
                    )
                    .child(delete),
            )
        })
        .collect()
}

fn open_color_menu(s: &mut App, name: &str, anchor: String, tx: &mut Tx) {
    let current = s
        .labels
        .label(name)
        .map(|label| label.color.name())
        .unwrap_or_default();
    let options = LabelColor::ALL.iter().map(|color| {
        let title = color.name();
        let mut label = title.to_string();
        label[..1].make_ascii_uppercase();
        (title.to_string(), label)
    });
    let menu = rune::PopupMenu::picker(options, current);
    let name = name.to_string();
    tx.popup_menu(menu, anchor, move |s: &mut App, picked, _| {
        if let Some(color) = picked.and_then(LabelColor::from_name) {
            s.recolor_label(&name, color);
        }
    });
}
