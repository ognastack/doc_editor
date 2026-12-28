use rune::Icon;

pub static SIDEBAR_LEFT: Icon = Icon {
    name: "doc-sidebar-left",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M6 2.5V13.5" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static SIDEBAR_RIGHT: Icon = Icon {
    name: "doc-sidebar-right",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M10 2.5V13.5" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static FILE_PLUS: Icon = Icon {
    name: "doc-file-plus",
    view: 16.0,
    body: r#"<path d="M9 2H4.5A1.5 1.5 0 0 0 3 3.5v9A1.5 1.5 0 0 0 4.5 14h7a1.5 1.5 0 0 0 1.5-1.5V6L9 2Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M9 2v4h4M8 8v3.5M6.25 9.75h3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static FOLDER_PLUS: Icon = Icon {
    name: "doc-folder-plus",
    view: 16.0,
    body: r#"<path d="M2.25 4.25A1.25 1.25 0 0 1 3.5 3h2.6l1.35 1.5h5.05a1.25 1.25 0 0 1 1.25 1.25v6a1.25 1.25 0 0 1-1.25 1.25h-9a1.25 1.25 0 0 1-1.25-1.25v-7.5Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M8 7v3.5M6.25 8.75h3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static FOLDER_OPEN: Icon = Icon {
    name: "doc-folder-open",
    view: 16.0,
    body: r#"<path d="M2.25 4.25A1.25 1.25 0 0 1 3.5 3h2.5l1.3 1.5h5.2A1.25 1.25 0 0 1 13.75 5.75V7H4.2a1.2 1.2 0 0 0-1.15.86L2.25 12V4.25Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M2.4 12.2 3.6 7.8a1 1 0 0 1 .96-.73h9.06a.8.8 0 0 1 .77 1.02l-1.15 4.15a1 1 0 0 1-.96.76H3.35a.95.95 0 0 1-.95-.8Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};

pub static FILE_TEXT: Icon = Icon {
    name: "doc-file-text",
    view: 16.0,
    body: r#"<path d="M9 2H4.5A1.5 1.5 0 0 0 3 3.5v9A1.5 1.5 0 0 0 4.5 14h7a1.5 1.5 0 0 0 1.5-1.5V6L9 2Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M9 2v4h4M5.5 8.5h5M5.5 11h3.5" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LINK: Icon = Icon {
    name: "doc-link",
    view: 16.0,
    body: r#"<path d="M6.8 9.2a2.75 2.75 0 0 0 3.89 0l2-2a2.75 2.75 0 0 0-3.89-3.89L7.6 4.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/><path d="M9.2 6.8a2.75 2.75 0 0 0-3.89 0l-2 2a2.75 2.75 0 0 0 3.89 3.89l1.2-1.2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/>"#,
};

pub static SUN: Icon = Icon {
    name: "doc-sun",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="2.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M8 2v1.5M8 12.5V14M2 8h1.5M12.5 8H14M3.76 3.76l1.06 1.06M11.18 11.18l1.06 1.06M12.24 3.76l-1.06 1.06M4.82 11.18l-1.06 1.06" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static MOON: Icon = Icon {
    name: "doc-moon",
    view: 16.0,
    body: r#"<path d="M12.8 9.7A5.25 5.25 0 0 1 6.3 3.2 5.25 5.25 0 1 0 12.8 9.7Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/>"#,
};

/// The appearance follows the system: a circle half light, half dark.
pub static SYSTEM_MODE: Icon = Icon {
    name: "doc-system-mode",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="5.5" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M8 2.5a5.5 5.5 0 0 1 0 11Z" fill="currentColor"/>"#,
};

pub static COMMAND: Icon = Icon {
    name: "doc-command",
    view: 16.0,
    body: r#"<path d="M6 6V4.5A1.5 1.5 0 1 0 4.5 6H6Zm4 0V4.5A1.5 1.5 0 1 1 11.5 6H10ZM6 10v1.5A1.5 1.5 0 1 1 4.5 10H6Zm4 0v1.5a1.5 1.5 0 1 0 1.5-1.5H10ZM6 6h4v4H6V6Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};

pub static CODE: Icon = Icon {
    name: "doc-code",
    view: 16.0,
    body: r#"<path d="M5.5 4.5 2.25 8 5.5 11.5M10.5 4.5 13.75 8 10.5 11.5M9 3.5 7 12.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static SPLIT: Icon = Icon {
    name: "doc-split",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M8 2.5V13.5" stroke="currentColor" stroke-width="1.25"/>"#,
};

pub static SEARCH: Icon = Icon {
    name: "doc-search",
    view: 16.0,
    body: r#"<circle cx="7" cy="7" r="4.25" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M10.25 10.25 13.5 13.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static PLUS: Icon = Icon {
    name: "doc-plus",
    view: 16.0,
    body: r#"<path d="M8 3.25v9.5M3.25 8h9.5" stroke="currentColor" stroke-width="1.35" stroke-linecap="round"/>"#,
};

pub static TRASH: Icon = Icon {
    name: "doc-trash",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M6 4.5V3.25A.75.75 0 0 1 6.75 2.5h2.5a.75.75 0 0 1 .75.75V4.5M4.5 4.5l.6 8.2a1 1 0 0 0 1 .93h3.8a1 1 0 0 0 1-.93l.6-8.2" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static REFRESH: Icon = Icon {
    name: "doc-refresh",
    view: 16.0,
    body: r#"<path d="M13 8a5 5 0 1 1-1.3-3.35M13 3v2.5h-2.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static REPLACE: Icon = Icon {
    name: "doc-replace",
    view: 16.0,
    body: r#"<path d="M3 5.5h8.5M9 3l2.5 2.5L9 8M13 10.5H4.5M7 8l-2.5 2.5L7 13" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static PLUG: Icon = Icon {
    name: "doc-plug",
    view: 16.0,
    body: r#"<path d="M6 2.5v3M10 2.5v3M4.5 5.5h7v2.75a3.5 3.5 0 0 1-7 0V5.5ZM8 11.75V14" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static SPARKLE: Icon = Icon {
    name: "doc-sparkle",
    view: 16.0,
    body: r#"<path d="M8 2.25l1.35 3.4 3.4 1.35-3.4 1.35L8 11.75 6.65 8.35 3.25 7l3.4-1.35L8 2.25Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M12.5 10.5l.55 1.45 1.45.55-1.45.55-.55 1.45-.55-1.45-1.45-.55 1.45-.55.55-1.45Z" fill="currentColor"/>"#,
};

pub static IMAGE: Icon = Icon {
    name: "doc-image",
    view: 16.0,
    body: r#"<rect x="2.25" y="3" width="11.5" height="10" rx="1.5" stroke="currentColor" stroke-width="1.2" fill="none"/><circle cx="5.75" cy="6.25" r="1.1" stroke="currentColor" stroke-width="1.1" fill="none"/><path d="m2.5 11.5 3.2-3 2.3 2 2.2-2.4 3.3 3.4" stroke="currentColor" stroke-width="1.2" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static TABLE: Icon = Icon {
    name: "doc-table",
    view: 16.0,
    body: r#"<rect x="2.25" y="3" width="11.5" height="10" rx="1.5" stroke="currentColor" stroke-width="1.2" fill="none"/><path d="M2.25 6.5h11.5M2.25 9.75h11.5M6.5 3v10" stroke="currentColor" stroke-width="1.2" fill="none"/>"#,
};

pub static FILE: Icon = Icon {
    name: "doc-file",
    view: 16.0,
    body: r#"<path d="M9 2H4.5A1.5 1.5 0 0 0 3 3.5v9A1.5 1.5 0 0 0 4.5 14h7a1.5 1.5 0 0 0 1.5-1.5V6L9 2Z" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/><path d="M9 2v4h4" stroke="currentColor" stroke-width="1.2" stroke-linejoin="round" fill="none"/>"#,
};

pub static GRAPH: Icon = Icon {
    name: "doc-graph",
    view: 16.0,
    body: r#"<path d="M5 5.5l5.5-1.5M5.2 6.6l1.9 4.6M11.6 5.4l-3 5.8" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/><circle cx="4" cy="5.5" r="2" stroke="currentColor" stroke-width="1.25" fill="none"/><circle cx="12" cy="4" r="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><circle cx="8" cy="12.25" r="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/>"#,
};

pub static TERMINAL: Icon = Icon {
    name: "doc-terminal",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.75" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M4.75 6.25 6.75 8l-2 1.75M8.25 10.25h3" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CHEVRON_DOWN: Icon = Icon {
    name: "doc-chevron-down",
    view: 16.0,
    body: r#"<path d="M4.5 6.25 8 9.75l3.5-3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LIST_BULLET: Icon = Icon {
    name: "doc-list-bullet",
    view: 16.0,
    body: r#"<circle cx="3.25" cy="4.5" r="0.9" fill="currentColor"/><circle cx="3.25" cy="8" r="0.9" fill="currentColor"/><circle cx="3.25" cy="11.5" r="0.9" fill="currentColor"/><path d="M6 4.5h7.5M6 8h7.5M6 11.5h7.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LIST_NUMBERED: Icon = Icon {
    name: "doc-list-numbered",
    view: 16.0,
    body: r#"<path d="M2.5 3.25h1v3M2.5 6.25h2M2.4 9.6a.95.95 0 0 1 1.85.25c0 .7-1.85 1.4-1.85 2.4h1.9M7 4.5h6.5M7 8h6.5M7 11.5h6.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static LIST_TASK: Icon = Icon {
    name: "doc-list-task",
    view: 16.0,
    body: r#"<rect x="2" y="2.75" width="3.5" height="3.5" rx="0.75" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M2.75 10.75l1 1 1.75-2" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M8 4.5h5.5M8 10.5h5.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static QUOTE: Icon = Icon {
    name: "doc-quote",
    view: 16.0,
    body: r#"<path d="M3 3v10" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" fill="none"/><path d="M6.5 5h7M6.5 8h7M6.5 11h4.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CODE_BLOCK: Icon = Icon {
    name: "doc-code-block",
    view: 16.0,
    body: r#"<rect x="2" y="2.5" width="12" height="11" rx="1.75" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M6.25 6.25L4.5 8l1.75 1.75M9.75 6.25L11.5 8l-1.75 1.75" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DIAGRAM: Icon = Icon {
    name: "doc-diagram",
    view: 16.0,
    body: r#"<rect x="1.75" y="2" width="5" height="3.5" rx="1" stroke="currentColor" stroke-width="1.25" fill="none"/><rect x="9.25" y="10.5" width="5" height="3.5" rx="1" stroke="currentColor" stroke-width="1.25" fill="none"/><path d="M4.25 5.5v3.75a1 1 0 0 0 1 1h4" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DIVIDER: Icon = Icon {
    name: "doc-divider",
    view: 16.0,
    body: r#"<path d="M2 8h12" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M4 4.5h8M4 11.5h8" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none" opacity="0.45"/>"#,
};

pub static DRAWING: Icon = Icon {
    name: "doc-drawing",
    view: 16.0,
    body: r#"<path d="M10.5 2.5l3 3-7.75 7.75H2.75v-3z" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M9 4l3 3" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_PEN: Icon = Icon {
    name: "doc-draw-pen",
    view: 16.0,
    body: r#"<path d="M2.5 11.5c2-4 3.5-6 5-6s.5 4 2 4 2.5-3 4-5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_LINE: Icon = Icon {
    name: "doc-draw-line",
    view: 16.0,
    body: r#"<path d="M3 13L13 3" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_ARROW: Icon = Icon {
    name: "doc-draw-arrow",
    view: 16.0,
    body: r#"<path d="M3 13L13 3M7.5 3H13v5.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_RECT: Icon = Icon {
    name: "doc-draw-rect",
    view: 16.0,
    body: r#"<rect x="2.5" y="3.5" width="11" height="9" rx="1" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_ELLIPSE: Icon = Icon {
    name: "doc-draw-ellipse",
    view: 16.0,
    body: r#"<ellipse cx="8" cy="8" rx="5.75" ry="4.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_ERASER: Icon = Icon {
    name: "doc-draw-eraser",
    view: 16.0,
    body: r#"<path d="M6 13.25h7.5M2.75 9.5l6-6.25 4.5 4.5-5.75 6H5.5z" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M5.5 6.25l4.25 4.25" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static DRAW_FILL: Icon = Icon {
    name: "doc-draw-fill",
    view: 16.0,
    body: r#"<rect x="2.5" y="3.5" width="11" height="9" rx="1" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><rect x="4.5" y="5.5" width="7" height="5" rx=".5" fill="currentColor" opacity="0.45"/>"#,
};

pub static UNDO: Icon = Icon {
    name: "doc-undo",
    view: 16.0,
    body: r#"<path d="M5.5 3.5L2.75 6.25 5.5 9" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M3 6.25h6.25a3.75 3.75 0 0 1 0 7.5H6.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static REDO: Icon = Icon {
    name: "doc-redo",
    view: 16.0,
    body: r#"<path d="M10.5 3.5l2.75 2.75L10.5 9" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M13 6.25H6.75a3.75 3.75 0 0 0 0 7.5H9.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CLEAR: Icon = Icon {
    name: "doc-clear",
    view: 16.0,
    body: r#"<path d="M3 4.5h10M6.5 4.5V3h3v1.5M4.5 4.5l.6 8.5h5.8l.6-8.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};

pub static CALLOUT_INFO: Icon = Icon {
    name: "doc-callout-info",
    view: 16.0,
    body: r#"<circle cx="8" cy="8" r="6" stroke="currentColor" stroke-width="1.3" fill="none"/><path d="M8 7.25v4" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="8" cy="5" r="0.85" fill="currentColor"/>"#,
};

pub static CALLOUT_TIP: Icon = Icon {
    name: "doc-callout-tip",
    view: 16.0,
    body: r#"<path d="M5.5 10.5c-1.1-.9-1.75-2.1-1.75-3.5a4.25 4.25 0 0 1 8.5 0c0 1.4-.65 2.6-1.75 3.5v1.25h-5V10.5Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M6.25 14h3.5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round"/>"#,
};

pub static CALLOUT_IMPORTANT: Icon = Icon {
    name: "doc-callout-important",
    view: 16.0,
    body: r#"<path d="M3 2.75h10a.75.75 0 0 1 .75.75v7a.75.75 0 0 1-.75.75H8l-3 2.5v-2.5H3a.75.75 0 0 1-.75-.75v-7A.75.75 0 0 1 3 2.75Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M8 5v2.75" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="8" cy="9.4" r="0.8" fill="currentColor"/>"#,
};

pub static CALLOUT_WARNING: Icon = Icon {
    name: "doc-callout-warning",
    view: 16.0,
    body: r#"<path d="M7.13 2.75a1 1 0 0 1 1.74 0l5.5 9.75a1 1 0 0 1-.87 1.5H2.5a1 1 0 0 1-.87-1.5l5.5-9.75Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M8 6.25v3" stroke="currentColor" stroke-width="1.4" stroke-linecap="round"/><circle cx="8" cy="11.4" r="0.8" fill="currentColor"/>"#,
};

pub static CALLOUT_DANGER: Icon = Icon {
    name: "doc-callout-danger",
    view: 16.0,
    body: r#"<path d="M5.4 2h5.2L14 5.4v5.2L10.6 14H5.4L2 10.6V5.4L5.4 2Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/><path d="M6 6l4 4M10 6l-4 4" stroke="currentColor" stroke-width="1.3" stroke-linecap="round"/>"#,
};

pub static FOOTNOTE: Icon = Icon {
    name: "doc-footnote",
    view: 16.0,
    body: r#"<path d="M2.5 4h7M2.5 7h7M2.5 10h4" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/><path d="M11.5 3.25 12.75 2.5v4" stroke="currentColor" stroke-width="1.1" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M2.5 13.5h11" stroke="currentColor" stroke-width="1" stroke-linecap="round" opacity="0.5"/>"#,
};

pub static HASH: Icon = Icon {
    name: "doc-hash",
    view: 16.0,
    body: r#"<path d="M6.25 2.5 5 13.5M11 2.5 9.75 13.5M2.75 6h11M2.25 10h11" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/>"#,
};

pub static OUTLINE: Icon = Icon {
    name: "doc-outline",
    view: 16.0,
    body: r#"<path d="M2.5 3.5h11M5 6.5h8.5M5 9.5h8.5M7.5 12.5h6" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/>"#,
};

pub static FOLDER: Icon = Icon {
    name: "doc-folder",
    view: 16.0,
    body: r#"<path d="M2.25 4.25A1.25 1.25 0 0 1 3.5 3h2.6l1.35 1.5h5.05a1.25 1.25 0 0 1 1.25 1.25v6a1.25 1.25 0 0 1-1.25 1.25h-9a1.25 1.25 0 0 1-1.25-1.25v-7.5Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/>"#,
};

/// What agents may do in the vault (the status bar's access indicator).
pub static SHIELD: Icon = Icon {
    name: "doc-shield",
    view: 16.0,
    body: r#"<path d="M8 1.75 13 3.5v4.1c0 3-2.1 5.4-5 6.65-2.9-1.25-5-3.65-5-6.65V3.5L8 1.75Z" stroke="currentColor" stroke-width="1.25" stroke-linejoin="round" fill="none"/>"#,
};

/// A clock with a turning arrow: the agent activity log (a history of what agents did).
pub static ACTIVITY: Icon = Icon {
    name: "doc-activity",
    view: 16.0,
    body: r#"<path d="M2.75 8a5.25 5.25 0 1 0 1.55-3.72" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" fill="none"/><path d="M2.5 2.75v2.5H5" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/><path d="M8 5.25V8l1.9 1.4" stroke="currentColor" stroke-width="1.25" stroke-linecap="round" stroke-linejoin="round" fill="none"/>"#,
};
