//! Turns metric readings, todos and entity states into the view tree for the hub panel.

use crate::config::{MetricSpec, ToggleSpec};
use crate::todo::TodoItem;
use crate::view::{
    Background, Cell, CheckItem, Direction, Known, Node, Status, TextSize, ToggleState, Weight,
};

/// Hub board size. Cards are placed on it in `build_root`.
const BOARD_ROWS: u8 = 6;
const BOARD_COLUMNS: u8 = 12;
const BOARD_GAP: u8 = 8;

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

/// Place the hub cards on a 12x6 board:
///
/// ```text
/// | clock   | todo (4x6)   | rooms |
/// | homelab |              |       |
/// |         |              |       |
/// ```
///
/// Without a clock, homelab takes the full left column. Without toggles, the
/// rooms cell is left out and its space shows the background.
pub fn build_root(
    clock: Option<Node>,
    stats: Vec<Known>,
    todos: &[TodoItem],
    toggles: Vec<Known>,
    background: Option<Background>,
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

    let (homelab_y, homelab_h) = if clock.is_some() { (2, 4) } else { (0, 6) };
    let mut cells = Vec::new();
    if let Some(clock) = clock {
        cells.push(Cell {
            x: 0,
            y: 0,
            width: 4,
            height: 2,
            child: clock,
        });
    }
    cells.push(Cell {
        x: 0,
        y: homelab_y,
        width: 4,
        height: homelab_h,
        child: homelab,
    });
    cells.push(Cell {
        x: 4,
        y: 0,
        width: 4,
        height: 6,
        child: todo,
    });
    if !toggles.is_empty() {
        cells.push(Cell {
            x: 8,
            y: 0,
            width: 4,
            height: 3,
            child: card(
                "rooms",
                "Rooms",
                vec![Node::Known(Known::Stack {
                    id: "rooms-controls".into(),
                    direction: Direction::Vertical,
                    gap: 8,
                    children: toggles.into_iter().map(Node::Known).collect(),
                })],
            ),
        });
    }

    Node::Known(Known::Board {
        id: "root".into(),
        rows: BOARD_ROWS,
        columns: BOARD_COLUMNS,
        gap: BOARD_GAP,
        background,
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
    use crate::view::{validate, View};

    fn cells_of(node: &Node) -> Vec<(u8, u8, u8, u8, String)> {
        let Node::Known(Known::Board { cells, .. }) = node else {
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

    fn toggle_spec() -> ToggleSpec {
        ToggleSpec {
            command_id: "ha.kitchen_light.toggle".into(),
            label: "Kitchen".into(),
            entity_id: "light.kitchen".into(),
        }
    }

    fn valid(root: Node) {
        let view = View {
            schema: "v1".into(),
            panel: "hub-main".into(),
            generated_at: 0,
            root,
        };
        validate(&view, &[TODO_COMMAND, "ha.kitchen_light.toggle"], &[])
            .expect("hub layout is valid");
    }

    #[test]
    fn full_layout_places_cards_on_the_board() {
        let clock = clock_card("14:05".into(), "Wed".into());
        let root = build_root(
            Some(clock),
            vec![],
            &[],
            vec![toggle(&toggle_spec(), Some("on"))],
            None,
        );
        assert_eq!(
            cells_of(&root),
            vec![
                (0, 0, 4, 2, "clock".into()),
                (0, 2, 4, 4, "homelab".into()),
                (4, 0, 4, 6, "todo".into()),
                (8, 0, 4, 3, "rooms".into()),
            ]
        );
        valid(root);
    }

    #[test]
    fn homelab_takes_full_column_without_clock() {
        let root = build_root(None, vec![], &[], vec![], None);
        assert_eq!(
            cells_of(&root),
            vec![(0, 0, 4, 6, "homelab".into()), (4, 0, 4, 6, "todo".into())]
        );
        valid(root);
    }

    #[test]
    fn background_is_passed_through() {
        let bg = Background {
            color: Some("#101418".into()),
            image: None,
            fit: crate::view::Fit::Cover,
        };
        let root = build_root(None, vec![], &[], vec![], Some(bg.clone()));
        let Node::Known(Known::Board { background, .. }) = root else {
            panic!("not a board");
        };
        assert_eq!(background, Some(bg));
    }
}
