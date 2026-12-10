use panel_hub::view::{validate, Known, Node, View};
use serde_json::json;

const SAMPLE: &str = include_str!("../schema/examples/hub-view.json");
const ALLOWED: &[&str] = &[
    "ha.kitchen_light.toggle",
    "ha.scene.movie_night",
    "todo.check",
];

fn sample() -> View {
    serde_json::from_str(SAMPLE).expect("sample parses")
}

fn view_with_root(root: serde_json::Value) -> View {
    View {
        schema: "v1".into(),
        panel: "test".into(),
        generated_at: 0,
        root: serde_json::from_value(root).expect("root parses"),
    }
}

#[test]
fn sample_parses_and_validates() {
    validate(&sample(), ALLOWED, &[]).expect("sample is valid");
}

#[test]
fn sample_roundtrips_without_loss() {
    let view = sample();
    let text = serde_json::to_string(&view).unwrap();
    let back: View = serde_json::from_str(&text).unwrap();
    assert_eq!(view, back);
}

#[test]
fn sample_root_is_a_grid_of_cards() {
    let view = sample();
    match &view.root {
        Node::Known(Known::Grid {
            columns, children, ..
        }) => {
            assert_eq!(*columns, 2);
            assert_eq!(children.len(), 4);
            assert!(children.iter().all(|c| c.kind() == "card"));
        }
        other => panic!("expected grid, got {other:?}"),
    }
}

#[test]
fn unknown_primitive_is_kept_and_validates() {
    let view = view_with_root(json!({"type": "tabs", "id": "t1", "tabs": []}));
    assert!(matches!(view.root, Node::Unknown(_)));
    assert_eq!(view.root.kind(), "tabs");
    validate(&view, ALLOWED, &[]).expect("unknown primitive is allowed");

    let text = serde_json::to_string(&view.root).unwrap();
    assert!(text.contains("\"tabs\""), "raw JSON must survive: {text}");
}

#[test]
fn known_primitive_with_missing_field_is_a_parse_error() {
    // Gauge without `min` / `max`.
    let result: Result<Node, _> = serde_json::from_value(json!({
        "type": "gauge", "id": "g", "label": "x", "value": 1.0
    }));
    assert!(result.is_err());
}

#[test]
fn duplicate_ids_are_rejected() {
    let view = view_with_root(json!({
        "type": "stack", "id": "same", "direction": "vertical",
        "children": [
            {"type": "text", "id": "same", "text": "a"}
        ]
    }));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("duplicate id `same`")),
        "{errs:?}"
    );
}

#[test]
fn disallowed_command_is_rejected() {
    let view = view_with_root(json!({
        "type": "button", "id": "b", "label": "Unlock", "command_id": "ha.door.unlock", "enabled": true
    }));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("ha.door.unlock")),
        "{errs:?}"
    );
}

#[test]
fn nesting_deeper_than_limit_is_rejected() {
    let mut node = json!({"type": "text", "id": "leaf", "text": "x"});
    for i in 0..10 {
        node = json!({
            "type": "stack", "id": format!("s{i}"), "direction": "vertical",
            "children": [node]
        });
    }
    let errs = validate(&view_with_root(node), ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("nesting deeper")),
        "{errs:?}"
    );
}

#[test]
fn grid_columns_out_of_range_are_rejected() {
    let view = view_with_root(json!({"type": "grid", "id": "g", "columns": 13, "children": []}));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("columns")), "{errs:?}");
}

#[test]
fn gauge_with_min_not_below_max_is_rejected() {
    let view = view_with_root(json!({
        "type": "gauge", "id": "g", "label": "x", "value": 1.0, "min": 5, "max": 5
    }));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("min must be less than max")),
        "{errs:?}"
    );
}

#[test]
fn sparkline_timestamps_must_increase() {
    let view = view_with_root(json!({
        "type": "sparkline", "id": "s", "label": "x", "range_secs": 60,
        "points": [{"t": 10, "v": 1.0}, {"t": 10, "v": 2.0}]
    }));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("strictly increasing")),
        "{errs:?}"
    );
}

#[test]
fn wrong_schema_version_is_rejected() {
    let mut view = sample();
    view.schema = "v2".into();
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("schema must be")),
        "{errs:?}"
    );
}

#[test]
fn all_problems_are_reported_together() {
    let view = view_with_root(json!({
        "type": "stack", "id": "s", "direction": "vertical",
        "children": [
            {"type": "button", "id": "s", "label": "a", "command_id": "nope", "enabled": true}
        ]
    }));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert_eq!(errs.len(), 2, "{errs:?}");
}

// ---- board ----------------------------------------------------------------

fn text_cell(x: u8, y: u8, w: u8, h: u8, id: &str) -> serde_json::Value {
    json!({
        "x": x, "y": y, "width": w, "height": h,
        "child": {"type": "text", "id": id, "text": "hi"}
    })
}

fn board(rows: u8, columns: u8, cells: Vec<serde_json::Value>) -> serde_json::Value {
    json!({
        "type": "board", "id": "b", "rows": rows, "columns": columns, "cells": cells
    })
}

#[test]
fn valid_board_with_spans_and_gaps_is_accepted() {
    let view = view_with_root(board(
        6,
        12,
        vec![
            text_cell(0, 0, 4, 2, "a"),
            text_cell(4, 0, 4, 6, "b2"),
            text_cell(8, 0, 4, 3, "c"),
        ],
    ));
    validate(&view, ALLOWED, &[]).expect("unused cells are transparent, so this is valid");
}

#[test]
fn board_cell_outside_bounds_is_rejected() {
    let view = view_with_root(board(2, 2, vec![text_cell(1, 0, 2, 1, "a")]));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("outside")), "{errs:?}");
}

#[test]
fn board_cell_with_zero_size_is_rejected() {
    let view = view_with_root(board(2, 2, vec![text_cell(0, 0, 0, 1, "a")]));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("at least 1")), "{errs:?}");
}

#[test]
fn overlapping_board_cells_are_rejected() {
    let view = view_with_root(board(
        4,
        4,
        vec![text_cell(0, 0, 2, 2, "a"), text_cell(1, 1, 2, 2, "b")],
    ));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("overlaps")), "{errs:?}");
}

#[test]
fn board_dimensions_are_bounded() {
    let view = view_with_root(board(0, 12, vec![]));
    assert!(validate(&view, ALLOWED, &[]).is_err());
    let view = view_with_root(board(25, 12, vec![]));
    assert!(validate(&view, ALLOWED, &[]).is_err());
}

#[test]
fn board_background_color_must_be_hex() {
    let mut root = board(2, 2, vec![]);
    root["background"] = json!({"color": "navy"});
    let errs = validate(&view_with_root(root), ALLOWED, &[]).unwrap_err();
    assert!(errs.iter().any(|e| e.contains("#RRGGBB")), "{errs:?}");

    let mut root = board(2, 2, vec![]);
    root["background"] = json!({"color": "#1a2b3c"});
    validate(&view_with_root(root), ALLOWED, &[]).expect("hex color is fine");
}

#[test]
fn board_background_image_must_be_a_known_asset() {
    let mut root = board(2, 2, vec![]);
    root["background"] = json!({"image": "wall", "fit": "contain"});
    let view = view_with_root(root);
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("not a known asset")),
        "{errs:?}"
    );
    validate(&view, ALLOWED, &["wall"]).expect("configured asset is fine");
}

#[test]
fn board_cell_children_are_validated() {
    let view = view_with_root(board(
        2,
        2,
        vec![json!({
            "x": 0, "y": 0, "width": 1, "height": 1,
            "child": {"type": "button", "id": "btn", "label": "x", "command_id": "ha.door.unlock", "enabled": true}
        })],
    ));
    let errs = validate(&view, ALLOWED, &[]).unwrap_err();
    assert!(
        errs.iter().any(|e| e.contains("ha.door.unlock")),
        "{errs:?}"
    );
}

#[test]
fn asset_id_rules() {
    use panel_hub::view::is_valid_asset_id;
    assert!(is_valid_asset_id("wall-bg.v2_dark"));
    assert!(!is_valid_asset_id(""));
    assert!(!is_valid_asset_id("../etc/passwd"));
    assert!(!is_valid_asset_id("Wall"));
    assert!(!is_valid_asset_id(&"a".repeat(65)));
}
