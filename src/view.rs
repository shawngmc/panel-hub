//! View model v1: the contract between the hub and panels.
//!
//! The field reference is in docs/view-model-v1.md. This file is the source of
//! truth for the Rust side; clients in other languages must match it.
//!
//! Rules that matter for compatibility:
//! - Unknown `type` values deserialize to [`Node::Unknown`], keep their raw JSON,
//!   and serialize back unchanged. Clients render them as a placeholder.
//! - Known types with malformed fields are a parse error, not a placeholder.
//! - The hub calls [`validate`] before publishing, so one bad config cannot
//!   break every panel.

use std::collections::HashSet;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

pub const SCHEMA_VERSION: &str = "v1";
pub const MAX_DEPTH: usize = 8;
pub const MAX_GRID_COLUMNS: u8 = 12;
pub const MAX_SPARKLINE_POINTS: usize = 1440;
pub const MAX_STRING_BYTES: usize = 512;

/// Primitive types this build knows how to parse. Anything else is `Unknown`.
const KNOWN_TYPES: &[&str] = &[
    "card",
    "stat",
    "gauge",
    "sparkline",
    "toggle",
    "button",
    "checklist",
    "text",
    "grid",
    "stack",
];

/// Top-level document served by `GET /v1/panels/{id}/view`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub schema: String,
    pub panel: String,
    /// Unix seconds when the hub built this view.
    pub generated_at: i64,
    pub root: Node,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Crit,
    Unknown,
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ToggleState {
    On,
    Off,
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TextSize {
    Small,
    #[default]
    Body,
    Title,
    Display,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Weight {
    #[default]
    Normal,
    Bold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Vertical,
    Horizontal,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Threshold {
    /// The status applies when the value is at or above this number.
    pub at: f64,
    pub status: Status,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    /// Unix seconds. Must be strictly increasing within a sparkline.
    pub t: i64,
    pub v: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckItem {
    pub id: String,
    pub label: String,
    pub checked: bool,
}

/// A node in the view tree. Known primitives and opaque unknown ones.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Known(Known),
    /// A primitive this build does not know. Kept as raw JSON.
    Unknown(Value),
}

/// The primitives defined in v1. Each carries a stable `id` for diffing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Known {
    Card {
        id: String,
        title: String,
        #[serde(default)]
        children: Vec<Node>,
        #[serde(default)]
        footer: Option<String>,
    },
    Stat {
        id: String,
        label: String,
        /// Preformatted by the hub. Panels do not format numbers.
        value: String,
        #[serde(default)]
        unit: Option<String>,
        status: Status,
    },
    Gauge {
        id: String,
        label: String,
        value: f64,
        min: f64,
        max: f64,
        #[serde(default)]
        thresholds: Vec<Threshold>,
    },
    Sparkline {
        id: String,
        label: String,
        range_secs: u64,
        points: Vec<Point>,
    },
    Toggle {
        id: String,
        label: String,
        /// Display identity only. Panels act through `command_id`.
        entity_id: String,
        state: ToggleState,
        command_id: String,
    },
    Button {
        id: String,
        label: String,
        command_id: String,
        enabled: bool,
    },
    Checklist {
        id: String,
        #[serde(default)]
        title: Option<String>,
        command_id: String,
        items: Vec<CheckItem>,
    },
    Text {
        id: String,
        text: String,
        #[serde(default)]
        size: TextSize,
        #[serde(default)]
        weight: Weight,
    },
    Grid {
        id: String,
        columns: u8,
        children: Vec<Node>,
    },
    Stack {
        id: String,
        direction: Direction,
        #[serde(default)]
        gap: u8,
        children: Vec<Node>,
    },
}

impl Node {
    /// The `type` string of this node.
    pub fn kind(&self) -> &str {
        match self {
            Node::Known(k) => k.kind(),
            Node::Unknown(raw) => raw.get("type").and_then(Value::as_str).unwrap_or(""),
        }
    }
}

impl Known {
    pub fn kind(&self) -> &'static str {
        match self {
            Known::Card { .. } => "card",
            Known::Stat { .. } => "stat",
            Known::Gauge { .. } => "gauge",
            Known::Sparkline { .. } => "sparkline",
            Known::Toggle { .. } => "toggle",
            Known::Button { .. } => "button",
            Known::Checklist { .. } => "checklist",
            Known::Text { .. } => "text",
            Known::Grid { .. } => "grid",
            Known::Stack { .. } => "stack",
        }
    }
}

impl<'de> Deserialize<'de> for Node {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = Value::deserialize(deserializer)?;
        let kind = raw.get("type").and_then(Value::as_str).unwrap_or("");
        if KNOWN_TYPES.contains(&kind) {
            serde_json::from_value(raw)
                .map(Node::Known)
                .map_err(D::Error::custom)
        } else {
            Ok(Node::Unknown(raw))
        }
    }
}

impl Serialize for Node {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Node::Known(k) => k.serialize(serializer),
            Node::Unknown(raw) => raw.serialize(serializer),
        }
    }
}

/// Client command as sent to `POST /v1/commands`. Panels never send PromQL or entity IDs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    /// Client-chosen ID, used for idempotent retries.
    pub request_id: String,
    pub command_id: String,
    #[serde(default)]
    pub args: Value,
}

/// Validate a view before publishing it.
///
/// `allowed_commands` is the set of command IDs this panel may reference.
/// Returns every problem found, not just the first.
pub fn validate(view: &View, allowed_commands: &[&str]) -> Result<(), Vec<String>> {
    let mut v = Validator {
        allowed: allowed_commands,
        ids: HashSet::new(),
        errors: Vec::new(),
    };
    if view.schema != SCHEMA_VERSION {
        v.err("$", format!("schema must be `{SCHEMA_VERSION}`"));
    }
    if view.panel.is_empty() {
        v.err("$", "panel must not be empty");
    }
    v.node(&view.root, 1, "root");
    if v.errors.is_empty() {
        Ok(())
    } else {
        Err(v.errors)
    }
}

struct Validator<'a> {
    allowed: &'a [&'a str],
    ids: HashSet<String>,
    errors: Vec<String>,
}

impl Validator<'_> {
    fn err(&mut self, path: &str, msg: impl AsRef<str>) {
        self.errors.push(format!("{path}: {}", msg.as_ref()));
    }

    fn check_id(&mut self, id: &str, path: &str) {
        if id.is_empty() {
            self.err(path, "id must not be empty");
        } else if !self.ids.insert(id.to_owned()) {
            self.err(path, format!("duplicate id `{id}`"));
        }
    }

    fn check_str(&mut self, s: &str, path: &str) {
        if s.len() > MAX_STRING_BYTES {
            self.err(path, format!("string longer than {MAX_STRING_BYTES} bytes"));
        }
    }

    fn check_command(&mut self, command_id: &str, path: &str) {
        if !self.allowed.contains(&command_id) {
            self.err(
                path,
                format!("command `{command_id}` is not allowed for this panel"),
            );
        }
    }

    fn node(&mut self, node: &Node, depth: usize, path: &str) {
        if depth > MAX_DEPTH {
            self.err(path, format!("nesting deeper than {MAX_DEPTH}"));
            return;
        }
        let known = match node {
            Node::Unknown(raw) => {
                // Opaque to us, but its ID still has to be unique.
                if let Some(id) = raw.get("id").and_then(Value::as_str) {
                    self.check_id(id, path);
                }
                return;
            }
            Node::Known(known) => known,
        };

        match known {
            Known::Card {
                id,
                title,
                children,
                footer,
            } => {
                self.check_id(id, path);
                self.check_str(title, path);
                if let Some(f) = footer {
                    self.check_str(f, path);
                }
                for (i, child) in children.iter().enumerate() {
                    self.node(child, depth + 1, &format!("{path}.children[{i}]"));
                }
            }
            Known::Stat {
                id,
                label,
                value,
                unit,
                ..
            } => {
                self.check_id(id, path);
                self.check_str(label, path);
                self.check_str(value, path);
                if let Some(u) = unit {
                    self.check_str(u, path);
                }
            }
            Known::Gauge {
                id,
                label,
                value,
                min,
                max,
                thresholds,
            } => {
                self.check_id(id, path);
                self.check_str(label, path);
                if !value.is_finite() {
                    self.err(path, "value must be finite");
                }
                if min.is_nan() || max.is_nan() || min >= max {
                    self.err(path, "min must be less than max");
                }
                if thresholds.windows(2).any(|w| w[0].at > w[1].at) {
                    self.err(path, "thresholds must be sorted by `at`");
                }
            }
            Known::Sparkline {
                id, label, points, ..
            } => {
                self.check_id(id, path);
                self.check_str(label, path);
                if points.len() > MAX_SPARKLINE_POINTS {
                    self.err(path, format!("more than {MAX_SPARKLINE_POINTS} points"));
                }
                if points.windows(2).any(|w| w[0].t >= w[1].t) {
                    self.err(path, "point timestamps must be strictly increasing");
                }
            }
            Known::Toggle {
                id,
                label,
                command_id,
                ..
            }
            | Known::Button {
                id,
                label,
                command_id,
                ..
            } => {
                self.check_id(id, path);
                self.check_str(label, path);
                self.check_command(command_id, path);
            }
            Known::Checklist {
                id,
                title,
                command_id,
                items,
            } => {
                self.check_id(id, path);
                if let Some(t) = title {
                    self.check_str(t, path);
                }
                self.check_command(command_id, path);
                for (i, item) in items.iter().enumerate() {
                    let item_path = format!("{path}.items[{i}]");
                    self.check_id(&item.id, &item_path);
                    self.check_str(&item.label, &item_path);
                }
            }
            Known::Text { id, text, .. } => {
                self.check_id(id, path);
                self.check_str(text, path);
            }
            Known::Grid {
                id,
                columns,
                children,
            } => {
                self.check_id(id, path);
                if *columns == 0 || *columns > MAX_GRID_COLUMNS {
                    self.err(path, format!("columns must be 1..={MAX_GRID_COLUMNS}"));
                }
                for (i, child) in children.iter().enumerate() {
                    self.node(child, depth + 1, &format!("{path}.children[{i}]"));
                }
            }
            Known::Stack { id, children, .. } => {
                self.check_id(id, path);
                for (i, child) in children.iter().enumerate() {
                    self.node(child, depth + 1, &format!("{path}.children[{i}]"));
                }
            }
        }
    }
}
