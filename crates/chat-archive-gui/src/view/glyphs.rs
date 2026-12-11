//! Icons the OpenCode theme lacks, drawn on its 16 pt grid with the same
//! rounded 1 pt strokes so they sit beside its own.

use rune::Icon;

pub static STAR: Icon = Icon {
    name: "chat-archive-star",
    view: 16.0,
    body: r#"<path d="M8 2L9.62 6.38L14.28 6.56L10.62 9.45L11.88 13.94L8 11.35L4.12 13.94L5.38 9.45L1.72 6.56L6.38 6.38Z" stroke-linejoin="round" stroke="currentColor"/>"#,
};

pub static STAR_FILLED: Icon = Icon {
    name: "chat-archive-star-filled",
    view: 16.0,
    body: r#"<path d="M8 2L9.62 6.38L14.28 6.56L10.62 9.45L11.88 13.94L8 11.35L4.12 13.94L5.38 9.45L1.72 6.56L6.38 6.38Z" stroke-linejoin="round" stroke="currentColor" fill="currentColor"/>"#,
};

/// A price tag, for Labels.
pub static TAG: Icon = Icon {
    name: "chat-archive-tag",
    view: 16.0,
    body: r#"<path d="M2.5 2.5H7.9L13.5 8.1L8.1 13.5L2.5 7.9Z" stroke-linejoin="round" stroke="currentColor"/><circle cx="5.5" cy="5.5" r="1" fill="currentColor"/>"#,
};
