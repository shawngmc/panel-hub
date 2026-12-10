# panel-client

Slint client for a wall panel. It polls the hub for one panel's view, lays
the view out, and sends commands when the user taps a toggle, button, or
checklist item.

    cargo run -- http://127.0.0.1:8080 hub-main 1280 824

The window size is fixed at startup. Resizing does not re-layout yet.

## Layout

`src/layout.rs` is pure Rust and has no Slint types. It turns the view tree
into positioned tiles and a list of actions. Board cells are placed by
fraction of the board, and card children stack at fixed heights per
primitive. Anything that would overflow its container is dropped.
`ui/app.slint` only draws the tiles.

## Current coverage

| Primitive | Status |
| --- | --- |
| board, cards, stack, grid | drawn |
| stat, gauge (threshold status) | drawn |
| text (small, body, title, display), bold | drawn |
| toggle, button, checklist | drawn; tap sends the command |
| background color and image (cover, contain, stretch) | drawn |
| sparkline | placeholder, not drawn yet |
| unknown types | placeholder |

## Behavior

- Polls every 5 seconds with `If-None-Match`. An unchanged view costs no body.
- A command wakes the poller at once, so the change shows up without waiting.
- If the hub is unreachable, the last view stays on screen and the status line says it is offline.
- Each background asset is fetched and decoded once per process. A failed fetch is not retried until restart.

## Build

The client is its own Cargo package (`[workspace]` in its manifest), so the
hub's build does not pull in Slint. On Linux the build and run need
`libxkbcommon-x11` and a working GL driver.
