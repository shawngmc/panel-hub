# Design assumptions (v0.2)

These replace the open questions in the design doc's §8 where they overlap.

## Panels

- **Scope:** larger screens, 7" to 24", LCD, Linux with Slint. Touch optional per panel.
- **E-ink:** out of scope for the first iteration. The schema should not block it.
- **Platforms:** the panel client builds for linux-arm64, linux-x64, macos-arm64, windows-arm64 and windows-x64. Do not assume a Raspberry Pi. Anything that only works on one target is a bug.
- **Power:** not an explicit constraint. Processing stays on the hub. Panels should avoid unnecessary draw (dim schedules, idle rendering only on change). Sub-2 W is not a goal for v1.

## Schema contract

- The v1 schema is the contract for all clients, including future C/LVGL ones. Clients must not depend on Rust-specific behavior.
- Clients ignore unknown fields. Unknown primitives render as placeholders.
- A JSON Schema file must be published with the hub, so non-Rust clients can generate types and validate against it.
- A conformance suite (sample views in, expected rendering or parse outcome out) should run against every client build.

## Auth

- mTLS for every panel, using client certificates from step-ca. Per-device tokens are not needed for v1.
- Panel credentials are scoped to that panel's views and commands. Allowlists are enforced on the hub.

## Hub

- Runs as a container. The image must work under Docker, Podman, Quadlet, Kubernetes and TrueNAS apps. Avoid anything that only works under one of them.
- Config is a file mounted into the container, under version control.
- Hub is stateless except for its config and any todo provider data.

## Todo

- Todo is a pluggable provider behind one trait on the hub.
- First provider: a local `todo.txt` file on the server.
- Other providers (Vikunja, Tasks.org, HA todo) come later. They must not change the view model.
