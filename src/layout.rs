//! Turns metric readings, todos and entity states into the view tree for the hub panel.

use crate::config::{MetricSpec, ToggleSpec};
use crate::todo::TodoItem;
use crate::view::{CheckItem, Direction, Known, Node, Status, TextSize, ToggleState, Weight};

/// Command ID the todo checklist sends when an item is checked or unchecked.
pub const TODO_COMMAND: &str = "todo.check";

pub fn status_for(value: f64, warn_at: Option<f64>, crit_at: Option<f64>) -> Status {
    if crit_at.is_some_and(|c| value >= c) {
        Status::Crit
    } else if warn_at.is_some_and(|w| value >= w) {
        Status::Warn
    } else {
        Status::Ok
    }
}

fn format_value(value: f64, unit: &str) -> String {
    if unit == "%" {
        format!("{value:.0}")
    } else {
        format!("{value:.1}")
    }
}

/// One stat for a metric. `stale` means the value is the last good reading,
/// shown with a marker and an unknown status.
pub fn metric_stat(spec: &MetricSpec, value: Option<f64>, stale: bool) -> Known {
    let (text, status) = match value {
        None => ("—".to_owned(), Status::Unknown),
        Some(v) if stale => (
            format!("{} (stale)", format_value(v, &spec.unit)),
            Status::Unknown,
        ),
        Some(v) => (
            format_value(v, &spec.unit),
            status_for(v, spec.warn_at, spec.crit_at),
        ),
    };
    Known::Stat {
        id: format!("metric-{}", spec.id),
        label: spec.label.clone(),
        value: text,
        unit: (!spec.unit.is_empty()).then(|| spec.unit.clone()),
        status,
    }
}

/// One toggle. `entity_state` is the HA state string, or `None` when unknown.
pub fn toggle(spec: &ToggleSpec, entity_state: Option<&str>) -> Known {
    let state = match entity_state {
        Some("on") => ToggleState::On,
        Some("off") => ToggleState::Off,
        _ => ToggleState::Unavailable,
    };
    Known::Toggle {
        id: format!("toggle-{}", spec.command_id),
        label: spec.label.clone(),
        entity_id: spec.entity_id.clone(),
        state,
        command_id: spec.command_id.clone(),
    }
}

fn card(id: &str, title: &str, children: Vec<Node>) -> Node {
    Node::Known(Known::Card {
        id: id.into(),
        title: title.into(),
        children,
        footer: None,
    })
}

pub fn build_root(
    clock: Option<Node>,
    stats: Vec<Known>,
    todos: &[TodoItem],
    toggles: Vec<Known>,
) -> Node {
    let homelab = card(
        "homelab",
        "Homelab",
        vec![Node::Known(Known::Stack {
            id: "homelab-stats".into(),
            direction: Direction::Vertical,
            gap: 8,
            children: stats.into_iter().map(Node::Known).collect(),
        })],
    );

    let todo = card(
        "todo",
        "Todo",
        vec![Node::Known(Known::Checklist {
            id: "todo-list".into(),
            title: None,
            command_id: TODO_COMMAND.into(),
            items: todos
                .iter()
                .map(|t| CheckItem {
                    id: t.id.clone(),
                    label: t.label.clone(),
                    checked: t.checked,
                })
                .collect(),
        })],
    );

    let mut cards: Vec<Node> = clock.into_iter().chain([homelab, todo]).collect();
    if !toggles.is_empty() {
        cards.push(card(
            "rooms",
            "Rooms",
            vec![Node::Known(Known::Stack {
                id: "rooms-controls".into(),
                direction: Direction::Vertical,
                gap: 8,
                children: toggles.into_iter().map(Node::Known).collect(),
            })],
        ));
    }

    Node::Known(Known::Grid {
        id: "root".into(),
        columns: 2,
        children: cards,
    })
}

/// Clock card. `time` and `date` are already formatted in the panel's time zone.
pub fn clock_card(time: String, date: String) -> Node {
    card(
        "clock",
        "Time",
        vec![
            Node::Known(Known::Text {
                id: "clock-time".into(),
                text: time,
                size: TextSize::Display,
                weight: Weight::Bold,
            }),
            Node::Known(Known::Text {
                id: "clock-date".into(),
                text: date,
                size: TextSize::Body,
                weight: Weight::Normal,
            }),
        ],
    )
}
