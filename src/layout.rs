//! Turns metric readings and todos into the view tree for the hub panel.

use crate::config::MetricSpec;
use crate::todo::TodoItem;
use crate::view::{CheckItem, Direction, Known, Node, Status};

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

pub fn build_root(stats: Vec<Known>, todos: &[TodoItem]) -> Node {
    let homelab = Known::Card {
        id: "homelab".into(),
        title: "Homelab".into(),
        children: vec![Node::Known(Known::Stack {
            id: "homelab-stats".into(),
            direction: Direction::Vertical,
            gap: 8,
            children: stats.into_iter().map(Node::Known).collect(),
        })],
        footer: None,
    };

    let todo = Known::Card {
        id: "todo".into(),
        title: "Todo".into(),
        children: vec![Node::Known(Known::Checklist {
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
        footer: None,
    };

    Node::Known(Known::Grid {
        id: "root".into(),
        columns: 2,
        children: vec![Node::Known(homelab), Node::Known(todo)],
    })
}
