use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextTone {
    Heading,
    Subheading,
    Body,
    Muted,
    Mono,
    Accent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BadgeTone {
    Neutral,
    Accent,
    Success,
    Warning,
    Danger,
}

/// Declarative, serializable UI tree returned by sandboxed plugins and rendered
/// natively by `doc_ui` using Rune and the active `EditorTheme`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum UiNode {
    Col {
        #[serde(default)]
        gap: Option<f32>,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Row {
        #[serde(default)]
        gap: Option<f32>,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Card {
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        accent: Option<BadgeTone>,
        #[serde(default)]
        children: Vec<UiNode>,
    },
    Text {
        text: String,
        #[serde(default)]
        tone: Option<TextTone>,
    },
    Badge {
        label: String,
        #[serde(default)]
        tone: Option<BadgeTone>,
    },
    KeyValue {
        label: String,
        value: String,
    },
    Progress {
        /// Normalized `0.0..=1.0`.
        value: f32,
        #[serde(default)]
        label: Option<String>,
    },
    Divider,
    Markdown {
        content: String,
    },
    Button {
        label: String,
        action_id: String,
        #[serde(default)]
        payload: Option<String>,
        #[serde(default)]
        primary: Option<bool>,
    },
    ListItem {
        title: String,
        #[serde(default)]
        subtitle: Option<String>,
        action_id: String,
        #[serde(default)]
        payload: Option<String>,
    },
}

impl UiNode {
    pub fn col(children: Vec<UiNode>) -> Self {
        UiNode::Col {
            gap: None,
            children,
        }
    }

    pub fn row(children: Vec<UiNode>) -> Self {
        UiNode::Row {
            gap: None,
            children,
        }
    }

    pub fn text(text: impl Into<String>, tone: TextTone) -> Self {
        UiNode::Text {
            text: text.into(),
            tone: Some(tone),
        }
    }

    pub fn badge(label: impl Into<String>, tone: BadgeTone) -> Self {
        UiNode::Badge {
            label: label.into(),
            tone: Some(tone),
        }
    }

    pub fn kv(label: impl Into<String>, value: impl Into<String>) -> Self {
        UiNode::KeyValue {
            label: label.into(),
            value: value.into(),
        }
    }
}
