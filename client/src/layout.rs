//! Turns a v1 view into positioned tiles for the UI. Pure Rust with no Slint
//! types, so geometry and action mapping can be tested without a display.
//!
//! Heights for list-like content are fixed per primitive, so a card's children
//! stack from the top. Items that would overflow their container are dropped
//! rather than drawn half-clipped.

use panel_hub::view::{
    is_hex_color, Background, Cell, Direction, Fit, Known, Node, Status, TextSize, ToggleState,
    View, Weight,
};
use serde_json::{json, Value};

pub const KIND_CARD: i32 = 0;
pub const KIND_STAT: i32 = 1;
pub const KIND_TEXT: i32 = 2;
pub const KIND_TOGGLE: i32 = 3;
pub const KIND_BUTTON: i32 = 4;
pub const KIND_CHECK: i32 = 5;
pub const KIND_PLACEHOLDER: i32 = 6;
pub const KIND_UNKNOWN: i32 = 7;
pub const KIND_BACKGROUND: i32 = 8;

/// Status codes the UI maps to colors.
pub const STATUS_OK: i32 = 0;
pub const STATUS_WARN: i32 = 1;
pub const STATUS_CRIT: i32 = 2;
pub const STATUS_UNKNOWN: i32 = 3;

/// Image fit codes for BACKGROUND tiles.
pub const FIT_COVER: i32 = 0;
pub const FIT_CONTAIN: i32 = 1;
pub const FIT_STRETCH: i32 = 2;

/// Text size codes for TEXT tiles.
pub const SIZE_SMALL: i32 = 0;
pub const SIZE_BODY: i32 = 1;
pub const SIZE_TITLE: i32 = 2;
pub const SIZE_DISPLAY: i32 = 3;

const PAD: f32 = 12.0;
const CARD_TITLE_H: f32 = 36.0;
const CARD_GAP: f32 = 8.0;
const STAT_H: f32 = 56.0;
const BUTTON_H: f32 = 44.0;
const CHECK_ROW_H: f32 = 32.0;
const UNKNOWN_H: f32 = 40.0;
const ROW_MIN_H: f32 = 96.0;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Tile {
    pub kind: i32,
    pub rect: Rect,
    /// `0xRRGGBB`, used by BACKGROUND tiles.
    pub color: Option<u32>,
    /// Asset ID to draw over the color, used by BACKGROUND tiles.
    pub image: Option<String>,
    /// `FIT_*`, used by BACKGROUND tiles.
    pub fit: i32,
    pub title: String,
    pub value: String,
    pub size: i32,
    pub status: i32,
    pub on: bool,
    pub bold: bool,
    /// Index into `Frame::actions`, or -1.
    pub action: i32,
}

/// A command a tile sends when activated.
#[derive(Debug, Clone, PartialEq)]
pub struct Action {
    pub command_id: String,
    pub args: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    pub tiles: Vec<Tile>,
    pub actions: Vec<Action>,
}

/// Lay out a whole view inside `width` x `height` logical pixels.
pub fn layout(view: &View, width: f32, height: f32) -> Frame {
    let mut frame = Frame::default();
    place(
        &view.root,
        Rect {
            x: 0.0,
            y: 0.0,
            w: width,
            h: height,
        },
        &mut frame,
    );
    frame
}

fn tile(kind: i32, rect: Rect) -> Tile {
    Tile {
        kind,
        rect,
        action: -1,
        ..Tile::default()
    }
}

fn push_action(frame: &mut Frame, command_id: &str, args: Value) -> i32 {
    frame.actions.push(Action {
        command_id: command_id.to_owned(),
        args,
    });
    (frame.actions.len() - 1) as i32
}

fn status_code(status: Status) -> i32 {
    match status {
        Status::Ok | Status::Neutral => STATUS_OK,
        Status::Warn => STATUS_WARN,
        Status::Crit => STATUS_CRIT,
        Status::Unknown => STATUS_UNKNOWN,
    }
}

/// Rank used to pick the worst of several thresholds.
fn severity(status: Status) -> i32 {
    match status {
        Status::Ok | Status::Neutral => 0,
        Status::Warn => 1,
        Status::Crit => 2,
        Status::Unknown => -1,
    }
}

fn fit_code(fit: Fit) -> i32 {
    match fit {
        Fit::Cover => FIT_COVER,
        Fit::Contain => FIT_CONTAIN,
        Fit::Stretch => FIT_STRETCH,
    }
}

fn parse_color(s: &str) -> Option<u32> {
    is_hex_color(s).then(|| u32::from_str_radix(&s[1..], 16).ok())?
}

fn content_rect(card: Rect) -> Rect {
    Rect {
        x: card.x + PAD,
        y: card.y + CARD_TITLE_H,
        w: (card.w - 2.0 * PAD).max(0.0),
        h: (card.h - CARD_TITLE_H - PAD).max(0.0),
    }
}

fn place(node: &Node, rect: Rect, frame: &mut Frame) {
    match node {
        Node::Unknown(raw) => {
            let mut t = tile(KIND_UNKNOWN, rect);
            t.title = raw
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_owned();
            frame.tiles.push(t);
        }
        Node::Known(known) => place_known(known, rect, frame),
    }
}

fn place_known(known: &Known, rect: Rect, frame: &mut Frame) {
    match known {
        Known::Board {
            rows,
            columns,
            gap,
            background,
            cells,
            ..
        } => place_board(
            *rows,
            *columns,
            *gap,
            background.as_ref(),
            cells,
            rect,
            frame,
        ),
        Known::Card {
            title, children, ..
        } => {
            let mut t = tile(KIND_CARD, rect);
            t.title = title.clone();
            frame.tiles.push(t);
            flow_vertical(children, content_rect(rect), CARD_GAP, frame);
        }
        Known::Stack {
            direction: Direction::Vertical,
            gap,
            children,
            ..
        } => flow_vertical(children, rect, f32::from(*gap), frame),
        Known::Stack {
            direction: Direction::Horizontal,
            gap,
            children,
            ..
        } => {
            let n = children.len();
            if n == 0 {
                return;
            }
            let g = f32::from(*gap);
            let cw = ((rect.w - g * (n as f32 - 1.0)) / n as f32).max(0.0);
            for (i, child) in children.iter().enumerate() {
                let r = Rect {
                    x: rect.x + i as f32 * (cw + g),
                    y: rect.y,
                    w: cw,
                    h: rect.h,
                };
                place(child, r, frame);
            }
        }
        Known::Grid {
            columns, children, ..
        } => place_grid(*columns, children, rect, frame),
        Known::Stat {
            label,
            value,
            unit,
            status,
            ..
        } => {
            let mut t = tile(KIND_STAT, rect);
            t.title = label.clone();
            t.value = match unit {
                Some(u) => format!("{value} {u}"),
                None => value.clone(),
            };
            t.status = status_code(*status);
            frame.tiles.push(t);
        }
        Known::Gauge {
            label,
            value,
            thresholds,
            ..
        } => {
            // The hub sends thresholds; the worst one the value reaches wins.
            let status = thresholds
                .iter()
                .filter(|t| *value >= t.at)
                .map(|t| t.status)
                .max_by_key(|s| severity(*s))
                .unwrap_or(Status::Ok);
            let mut t = tile(KIND_STAT, rect);
            t.title = label.clone();
            t.value = format!("{value:.1}");
            t.status = status_code(status);
            frame.tiles.push(t);
        }
        Known::Sparkline { label, points, .. } => {
            let mut t = tile(KIND_PLACEHOLDER, rect);
            t.title = label.clone();
            t.value = format!("{} points, not drawn yet", points.len());
            frame.tiles.push(t);
        }
        Known::Toggle {
            label,
            state,
            command_id,
            ..
        } => {
            let (text, on) = match state {
                ToggleState::On => ("On", true),
                ToggleState::Off => ("Off", false),
                ToggleState::Unavailable => ("Unavailable", false),
            };
            let mut t = tile(KIND_TOGGLE, rect);
            t.title = label.clone();
            t.value = text.to_owned();
            t.on = on;
            t.action = push_action(frame, command_id, json!({}));
            frame.tiles.push(t);
        }
        Known::Button {
            label,
            command_id,
            enabled,
            ..
        } => {
            let mut t = tile(KIND_BUTTON, rect);
            t.title = label.clone();
            if *enabled {
                t.action = push_action(frame, command_id, json!({}));
            }
            frame.tiles.push(t);
        }
        Known::Checklist {
            title,
            command_id,
            items,
            ..
        } => place_checklist(title.as_deref(), command_id, items, rect, frame),
        Known::Text {
            text, size, weight, ..
        } => {
            let mut t = tile(KIND_TEXT, rect);
            t.value = text.clone();
            t.size = match size {
                TextSize::Small => SIZE_SMALL,
                TextSize::Body => SIZE_BODY,
                TextSize::Title => SIZE_TITLE,
                TextSize::Display => SIZE_DISPLAY,
            };
            t.bold = matches!(weight, Weight::Bold);
            frame.tiles.push(t);
        }
    }
}

fn place_board(
    rows: u8,
    columns: u8,
    gap: u8,
    background: Option<&Background>,
    cells: &[Cell],
    rect: Rect,
    frame: &mut Frame,
) {
    let color = background
        .and_then(|b| b.color.as_deref())
        .and_then(parse_color);
    let image = background.and_then(|b| b.image.clone());
    if color.is_some() || image.is_some() {
        let mut t = tile(KIND_BACKGROUND, rect);
        t.color = color;
        t.image = image;
        t.fit = background.map_or(FIT_COVER, |b| fit_code(b.fit));
        frame.tiles.push(t);
    }
    if rows == 0 || columns == 0 {
        return;
    }
    let g = f32::from(gap);
    let cw = ((rect.w - g * f32::from(columns - 1)) / f32::from(columns)).max(0.0);
    let ch = ((rect.h - g * f32::from(rows - 1)) / f32::from(rows)).max(0.0);
    for cell in cells {
        let r = Rect {
            x: rect.x + f32::from(cell.x) * (cw + g),
            y: rect.y + f32::from(cell.y) * (ch + g),
            w: f32::from(cell.width) * cw + f32::from(cell.width.saturating_sub(1)) * g,
            h: f32::from(cell.height) * ch + f32::from(cell.height.saturating_sub(1)) * g,
        };
        place(&cell.child, r, frame);
    }
}

fn place_grid(columns: u8, children: &[Node], rect: Rect, frame: &mut Frame) {
    let per_row = columns.max(1) as usize;
    let cw = rect.w / per_row as f32;
    let mut y = rect.y;
    for row in children.chunks(per_row) {
        let row_h = row.iter().map(|c| measure(c, cw)).fold(0.0_f32, f32::max);
        if y + row_h > rect.y + rect.h {
            break;
        }
        for (i, child) in row.iter().enumerate() {
            let r = Rect {
                x: rect.x + i as f32 * cw,
                y,
                w: cw,
                h: row_h,
            };
            place(child, r, frame);
        }
        y += row_h;
    }
}

fn place_checklist(
    title: Option<&str>,
    command_id: &str,
    items: &[panel_hub::view::CheckItem],
    rect: Rect,
    frame: &mut Frame,
) {
    let mut y = rect.y;
    if let Some(title) = title {
        if y + CHECK_ROW_H <= rect.y + rect.h {
            let mut t = tile(
                KIND_TEXT,
                Rect {
                    x: rect.x,
                    y,
                    w: rect.w,
                    h: CHECK_ROW_H,
                },
            );
            t.value = title.to_owned();
            t.size = SIZE_SMALL;
            frame.tiles.push(t);
        }
        y += CHECK_ROW_H;
    }
    for item in items {
        if y + CHECK_ROW_H > rect.y + rect.h {
            break;
        }
        let mut t = tile(
            KIND_CHECK,
            Rect {
                x: rect.x,
                y,
                w: rect.w,
                h: CHECK_ROW_H,
            },
        );
        t.title = item.label.clone();
        t.on = item.checked;
        // The hub's todo.check command takes the item ID and the new state.
        t.action = push_action(
            frame,
            command_id,
            json!({"item_id": item.id, "checked": !item.checked}),
        );
        frame.tiles.push(t);
        y += CHECK_ROW_H;
    }
}

/// Stack children top to bottom. Children that would overflow are skipped.
fn flow_vertical(children: &[Node], rect: Rect, gap: f32, frame: &mut Frame) {
    let mut y = rect.y;
    for child in children {
        let h = measure(child, rect.w);
        if y + h > rect.y + rect.h {
            break;
        }
        place(
            child,
            Rect {
                x: rect.x,
                y,
                w: rect.w,
                h,
            },
            frame,
        );
        y += h + gap;
    }
}

fn measure_vertical(children: &[Node], w: f32, gap: f32) -> f32 {
    if children.is_empty() {
        return 0.0;
    }
    let heights: f32 = children.iter().map(|c| measure(c, w)).sum();
    heights + gap * (children.len() as f32 - 1.0)
}

/// Height a node wants when given `w` logical pixels of width.
fn measure(node: &Node, w: f32) -> f32 {
    match node {
        Node::Unknown(_) => UNKNOWN_H,
        Node::Known(known) => match known {
            Known::Card { children, .. } => {
                CARD_TITLE_H + measure_vertical(children, (w - 2.0 * PAD).max(0.0), CARD_GAP) + PAD
            }
            Known::Stat { .. } | Known::Gauge { .. } | Known::Sparkline { .. } => STAT_H,
            Known::Toggle { .. } | Known::Button { .. } => BUTTON_H,
            Known::Checklist { title, items, .. } => {
                let title_h = if title.is_some() { CHECK_ROW_H } else { 0.0 };
                title_h + items.len() as f32 * CHECK_ROW_H
            }
            Known::Text { size, .. } => match size {
                TextSize::Small => 22.0,
                TextSize::Body => 28.0,
                TextSize::Title => 52.0,
                TextSize::Display => 72.0,
            },
            Known::Stack {
                direction: Direction::Vertical,
                gap,
                children,
                ..
            } => measure_vertical(children, w, f32::from(*gap)),
            Known::Stack {
                direction: Direction::Horizontal,
                children,
                ..
            } => {
                let n = children.len().max(1) as f32;
                children
                    .iter()
                    .map(|c| measure(c, w / n))
                    .fold(0.0_f32, f32::max)
            }
            Known::Grid {
                columns, children, ..
            } => {
                let per_row = (*columns).max(1) as usize;
                let cw = w / per_row as f32;
                children
                    .chunks(per_row)
                    .map(|row| row.iter().map(|c| measure(c, cw)).fold(0.0_f32, f32::max))
                    .sum()
            }
            Known::Board { rows, gap, .. } => {
                let rows = f32::from(*rows);
                rows * ROW_MIN_H + (rows - 1.0).max(0.0) * f32::from(*gap)
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn view(root: Value) -> View {
        View {
            schema: "v1".into(),
            panel: "test".into(),
            generated_at: 0,
            root: serde_json::from_value(root).expect("root parses"),
        }
    }

    fn rect_of(frame: &Frame, kind: i32) -> Vec<Rect> {
        frame
            .tiles
            .iter()
            .filter(|t| t.kind == kind)
            .map(|t| t.rect)
            .collect()
    }

    #[test]
    fn board_cells_get_span_geometry() {
        // 2x2 board, 10 px gap, in a 210x210 box: cells are 100 px square.
        let v = view(json!({
            "type": "board", "id": "b", "rows": 2, "columns": 2, "gap": 10,
            "cells": [
                {"x": 0, "y": 0, "width": 1, "height": 1,
                 "child": {"type": "text", "id": "a", "text": "a"}},
                {"x": 1, "y": 0, "width": 1, "height": 2,
                 "child": {"type": "text", "id": "b", "text": "b"}}
            ]
        }));
        let frame = layout(&v, 210.0, 210.0);
        let texts = rect_of(&frame, KIND_TEXT);
        assert_eq!(
            texts[0],
            Rect {
                x: 0.0,
                y: 0.0,
                w: 100.0,
                h: 100.0
            }
        );
        assert_eq!(
            texts[1],
            Rect {
                x: 110.0,
                y: 0.0,
                w: 100.0,
                h: 210.0
            }
        );
    }

    #[test]
    fn board_background_becomes_a_tile() {
        let v = view(json!({
            "type": "board", "id": "b", "rows": 1, "columns": 1,
            "background": {"color": "#101418"},
            "cells": []
        }));
        let frame = layout(&v, 100.0, 100.0);
        assert_eq!(frame.tiles.len(), 1);
        assert_eq!(frame.tiles[0].kind, KIND_BACKGROUND);
        assert_eq!(frame.tiles[0].color, Some(0x101418));
        assert_eq!(frame.tiles[0].image, None);
    }

    #[test]
    fn background_image_and_fit_are_carried() {
        let v = view(json!({
            "type": "board", "id": "b", "rows": 1, "columns": 1,
            "background": {"image": "wall", "fit": "contain"},
            "cells": []
        }));
        let frame = layout(&v, 100.0, 100.0);
        assert_eq!(frame.tiles[0].color, None);
        assert_eq!(frame.tiles[0].image.as_deref(), Some("wall"));
        assert_eq!(frame.tiles[0].fit, FIT_CONTAIN);
    }

    #[test]
    fn toggle_tile_carries_its_command() {
        let v = view(json!({
            "type": "toggle", "id": "t", "label": "Kitchen", "entity_id": "light.k",
            "state": "on", "command_id": "ha.kitchen_light.toggle"
        }));
        let frame = layout(&v, 300.0, 300.0);
        let t = &frame.tiles[0];
        assert_eq!(t.kind, KIND_TOGGLE);
        assert!(t.on);
        assert_eq!(
            frame.actions[t.action as usize].command_id,
            "ha.kitchen_light.toggle"
        );
    }

    #[test]
    fn checklist_item_action_sends_the_new_state() {
        let v = view(json!({
            "type": "checklist", "id": "c", "command_id": "todo.check",
            "items": [
                {"id": "todo-0", "label": "Replace battery", "checked": false},
                {"id": "todo-1", "label": "Rotate tokens", "checked": true}
            ]
        }));
        let frame = layout(&v, 300.0, 300.0);
        let checks: Vec<&Tile> = frame
            .tiles
            .iter()
            .filter(|t| t.kind == KIND_CHECK)
            .collect();
        assert_eq!(checks.len(), 2);
        assert_eq!(
            frame.actions[checks[0].action as usize].args,
            json!({"item_id": "todo-0", "checked": true})
        );
        assert_eq!(
            frame.actions[checks[1].action as usize].args,
            json!({"item_id": "todo-1", "checked": false})
        );
    }

    #[test]
    fn overflowing_children_are_dropped() {
        // Card of 120 px: title 36 + pad 12 leaves 72 px, so one 56 px stat fits and a second does not.
        let v = view(json!({
            "type": "card", "id": "c", "title": "Homelab",
            "children": [
                {"type": "stat", "id": "s1", "label": "CPU", "value": "1", "status": "ok"},
                {"type": "stat", "id": "s2", "label": "Mem", "value": "2", "status": "ok"}
            ]
        }));
        let frame = layout(&v, 300.0, 120.0);
        assert_eq!(rect_of(&frame, KIND_STAT).len(), 1);
    }

    #[test]
    fn stat_shows_unit_and_stale_status() {
        let v = view(json!({
            "type": "stat", "id": "s", "label": "CPU", "value": "42 (stale)",
            "unit": "%", "status": "unknown"
        }));
        let frame = layout(&v, 300.0, 300.0);
        assert_eq!(frame.tiles[0].value, "42 (stale) %");
        assert_eq!(frame.tiles[0].status, STATUS_UNKNOWN);
    }

    #[test]
    fn gauge_uses_worst_threshold_reached() {
        let v = view(json!({
            "type": "gauge", "id": "g", "label": "Disk", "value": 96.0,
            "min": 0.0, "max": 100.0,
            "thresholds": [
                {"at": 80.0, "status": "warn"},
                {"at": 95.0, "status": "crit"}
            ]
        }));
        let frame = layout(&v, 300.0, 300.0);
        assert_eq!(frame.tiles[0].status, STATUS_CRIT);
    }

    #[test]
    fn unknown_primitive_becomes_placeholder_tile() {
        let v = view(json!({"type": "chart3d", "id": "x"}));
        let frame = layout(&v, 300.0, 300.0);
        assert_eq!(frame.tiles[0].kind, KIND_UNKNOWN);
        assert_eq!(frame.tiles[0].title, "chart3d");
    }

    #[test]
    fn disabled_button_has_no_action() {
        let v = view(json!({
            "type": "button", "id": "b", "label": "Go", "command_id": "todo.check", "enabled": false
        }));
        let frame = layout(&v, 300.0, 300.0);
        assert_eq!(frame.tiles[0].action, -1);
        assert!(frame.actions.is_empty());
    }
}
