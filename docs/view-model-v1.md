# View model v1

Status: draft, matches `src/view.rs`. The Rust types are the source of truth.
Clients in C/C++ must match this document and `schema/examples/hub-view.json`.

## Envelope

`GET /v1/panels/{id}/view` returns:

| Field | Type | Notes |
|---|---|---|
| `schema` | string | Must be `"v1"`. |
| `panel` | string | Panel ID. Must not be empty. |
| `generated_at` | int | Unix seconds, set by the hub. |
| `root` | node | Root of the view tree. |

## Common rules

- Every node has a `type` field. Known types are listed below.
- Every node except `Unknown` has an `id`. IDs must be unique within a view. They are used for WebSocket diffs.
- Unknown `type` values render as a placeholder. Known types with missing or wrong fields are a parse error.
- Strings are capped at 512 bytes. Sparklines hold at most 1440 points.
- Nesting is capped at 8 levels.
- Status values are `ok`, `warn`, `crit`, `unknown`, `neutral`.
- Numbers are formatted by the hub. Panels do not format values.

## Primitives

| `type` | Fields | Notes |
|---|---|---|
| `card` | `id`, `title`, `children[]`, `footer?` | Container with a title. |
| `stat` | `id`, `label`, `value` (string), `unit?`, `status` | Preformatted value. |
| `gauge` | `id`, `label`, `value`, `min`, `max`, `thresholds[]` | `thresholds` is `{at, status}`, sorted by `at`. A value at or above `at` takes that status. `min` must be less than `max`. |
| `sparkline` | `id`, `label`, `range_secs`, `points[]` | `points` is `{t, v}`. `t` is strictly increasing. |
| `toggle` | `id`, `label`, `entity_id`, `state`, `command_id` | `state` is `on`, `off` or `unavailable`. Panels act through `command_id`. |
| `button` | `id`, `label`, `command_id`, `enabled` | |
| `checklist` | `id`, `title?`, `command_id`, `items[]` | Each item is `{id, label, checked}`. Checking an item sends `command_id` with the item ID in `args`. |
| `text` | `id`, `text`, `size?`, `weight?` | `size`: `small`, `body` (default), `title`, `display`. `weight`: `normal` (default), `bold`. |
| `grid` | `id`, `columns`, `children[]` | `columns` is 1 to 12. |
| `stack` | `id`, `direction`, `gap?`, `children[]` | `direction`: `vertical` or `horizontal`. `gap` is in layout units. |

## Commands

`POST /v1/commands` takes:

```json
{ "request_id": "client-chosen-id", "command_id": "todo.check", "args": { "item_id": "i1", "checked": true } }
```

- `request_id` makes retries idempotent.
- `command_id` must be on the panel's allowlist. The hub rejects anything else.
- Panels never send PromQL or entity IDs.

`validate(view, allowed_commands)` checks that every `command_id` in a view is on the panel's allowlist, so a bad view is caught before it is published.

## Choices made in this pass

These go beyond the draft's outline. Change them if they are wrong.

1. **Toggles carry both `entity_id` and `command_id`.** `entity_id` is for display only. The action goes through an allowlisted command, so a panel cannot name an arbitrary entity.
2. **Checklist uses one `command_id` for all items.** The item ID goes in `args`. This avoids one command per item.
3. **Every node has an `id`.** The draft only required IDs for diffs. Requiring them everywhere keeps diffing simple and lets validation catch duplicates.
4. **Known types with bad fields fail to parse.** Only unknown types become placeholders. A typo in a known primitive is caught, not hidden.
5. **Gauge thresholds are a list, not colors.** Panels map status to color from their own theme.

## Open items

- JSON Schema file for C clients. Not written yet.
- WebSocket diff format (`/v1/panels/{id}/events`). Not designed yet.
- Protobuf later (draft section 4.4).
- Whether `gap` and `range_secs` should be units or pixels.

## `board`

A fixed grid with explicit placement. Use it when children need spans, or when
some positions should stay empty and show the background.

```json
{
  "type": "board", "id": "main", "rows": 6, "columns": 12, "gap": 1,
  "background": {"color": "#101418", "image": "wall", "fit": "cover"},
  "cells": [
    {"x": 0, "y": 0, "width": 4, "height": 2, "child": {"type": "card", "id": "clock", "...": "..."}},
    {"x": 4, "y": 0, "width": 4, "height": 6, "child": {"type": "checklist", "id": "todo", "...": "..."}}
  ]
}
```

- `rows` and `columns` are 1–24. `cells` holds at most 256 entries.
- A cell's `x`, `y`, `width`, `height` are in board cells, origin top left. `width` and `height` are at least 1, and the cell must fit inside the board.
- Cells may not overlap. Positions no cell covers are transparent, so the background shows through.
- `gap` is in logical units. Renderers choose the scale.
- `background.color` is `#RRGGBB`. `background.image` is an asset ID the hub serves. `fit` is `cover` (default), `contain`, or `stretch`.
- Asset IDs are lowercase letters, digits, `-`, `_` and `.`, up to 64 bytes.
- Validation takes the configured asset IDs as a second list, so a view that names an unknown asset is rejected.

`grid` remains the flow layout for content that should wrap without fixed placement.

## Assets

The hub serves configured files at `GET /v1/assets/{id}` with the configured
`content_type` and an ETag (SHA-256 of the bytes). Panels fetch a background
image once and revalidate with `If-None-Match`. The hub loads every asset at
startup and stops if one is missing. A view that names an asset the hub does
not serve fails validation.
