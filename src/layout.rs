//! Turns metric readings, todos and entity states into the view tree for a panel.
//! Each layout places widgets on its own board; see `build_layout`.

use crate::config::{LayoutConfig, MetricSpec, ToggleSpec, Widget};
use crate::todo::TodoItem;
use crate::view::{Cell, CheckItem, Direction, Known, Node, Status, TextSize, ToggleState, Weight};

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

fn homelab_card(stats: Vec<Known>) -> Node {
    card(
        "homelab",
        "Homelab",
        vec![Node::Known(Known::Stack {
            id: "homelab-stats".into(),
            direction: Direction::Vertical,
            gap: 8,
            children: stats.into_iter().map(Node::Known).collect(),
        })],
    )
}

fn todo_card(todos: &[TodoItem]) -> Node {
    card(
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
    )
}

fn rooms_card(toggles: Vec<Node>) -> Node {
    card(
        "rooms",
        "Rooms",
        vec![Node::Known(Known::Stack {
            id: "rooms-controls".into(),
            direction: Direction::Vertical,
            gap: 8,
            children: toggles,
        })],
    )
}

/// Place a layout's widgets on its board. A `toggles` cell shows only the
/// toggles it names. A `clock` cell is skipped when no clock is available.
pub fn build_layout(
    layout: &LayoutConfig,
    clock: Option<Node>,
    stats: Vec<Known>,
    todos: &[TodoItem],
    toggles: Vec<Known>,
) -> Node {
    // Each widget appears at most once per layout, so each input is used once.
    let mut clock = clock;
    let mut stats = Some(stats);
    let mut toggles = Some(toggles);
    let mut cells = Vec::new();
    for cell in &layout.cells {
        let child = match cell.widget {
            Widget::Clock => match clock.take() {
                Some(node) => node,
                None => continue,
            },
            Widget::Homelab => homelab_card(stats.take().unwrap_or_default()),
            Widget::Todo => todo_card(todos),
            Widget::Toggles => {
                let shown: Vec<Node> = toggles
                    .take()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|t| {
                        matches!(t, Known::Toggle { command_id, .. } if cell.commands.contains(command_id))
                    })
                    .map(Node::Known)
                    .collect();
                rooms_card(shown)
            }
        };
        cells.push(Cell {
            x: cell.x,
            y: cell.y,
            width: cell.width,
            height: cell.height,
            child,
        });
    }
    Node::Known(Known::Board {
        id: "root".into(),
        rows: layout.rows,
        columns: layout.columns,
        gap: layout.gap,
        background: layout.background(),
        cells,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::Background;

    fn layout(text: &str) -> LayoutConfig {
        toml::from_str(text).expect("layout parses")
    }

    fn light(command: &str) -> Known {
        toggle(
            &ToggleSpec {
                command_id: command.into(),
                label: command.into(),
                entity_id: "light.x".into(),
            },
            Some("on"),
        )
    }

    fn cell_ids(root: &Node) -> Vec<(u8, u8, u8, u8, String)> {
        let Node::Known(Known::Board { cells, .. }) = root else {
            panic!("root is not a board");
        };
        cells
            .iter()
            .map(|c| {
                let id = match &c.child {
                    Node::Known(Known::Card { id, .. }) => id.clone(),
                    _ => String::new(),
                };
                (c.x, c.y, c.width, c.height, id)
            })
            .collect()
    }

    #[test]
    fn places_each_widget_at_its_cell() {
        let spec = layout(
            r#"
            id = "main"
            rows = 6
            columns = 12
            gap = 8
            [[cells]]
            widget = "clock"
            x = 0
            y = 0
            width = 4
            height = 2
            [[cells]]
            widget = "homelab"
            x = 0
            y = 2
            width = 4
            height = 4
            [[cells]]
            widget = "todo"
            x = 4
            y = 0
            width = 4
            height = 6
            [[cells]]
            widget = "toggles"
            x = 8
            y = 0
            width = 4
            height = 3
            commands = ["ha.kitchen"]
            "#,
        );
        let root = build_layout(
            &spec,
            Some(clock_card("14:05".into(), "Wed".into())),
            vec![],
            &[],
            vec![light("ha.kitchen"), light("ha.hall")],
        );
        assert_eq!(
            cell_ids(&root),
            vec![
                (0, 0, 4, 2, "clock".into()),
                (0, 2, 4, 4, "homelab".into()),
                (4, 0, 4, 6, "todo".into()),
                (8, 0, 4, 3, "rooms".into()),
            ]
        );
        // Only the named toggle appears in the rooms card.
        let Node::Known(Known::Board { cells, .. }) = &root else {
            panic!("root is not a board");
        };
        let Node::Known(Known::Card { children, .. }) = &cells[3].child else {
            panic!("rooms is not a card");
        };
        let Node::Known(Known::Stack {
            children: shown, ..
        }) = &children[0]
        else {
            panic!("rooms has no stack");
        };
        assert_eq!(shown.len(), 1);
    }

    #[test]
    fn clock_cell_is_skipped_without_a_clock() {
        let spec = layout(
            r#"
            id = "main"
            rows = 1
            columns = 2
            [[cells]]
            widget = "clock"
            x = 0
            y = 0
            width = 1
            height = 1
            [[cells]]
            widget = "todo"
            x = 1
            y = 0
            width = 1
            height = 1
            "#,
        );
        let root = build_layout(&spec, None, vec![], &[], vec![]);
        assert_eq!(cell_ids(&root), vec![(1, 0, 1, 1, "todo".into())]);
    }

    #[test]
    fn background_comes_from_the_layout() {
        let spec = layout(
            r##"
            id = "main"
            rows = 1
            columns = 1
            background_color = "#101418"
            "##,
        );
        let root = build_layout(&spec, None, vec![], &[], vec![]);
        let Node::Known(Known::Board { background, .. }) = root else {
            panic!("root is not a board");
        };
        assert_eq!(
            background,
            Some(Background {
                color: Some("#101418".into()),
                image: None,
                fit: crate::view::Fit::Cover,
            })
        );
    }
}
