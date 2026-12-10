//! Hub-side library for the wall-panel system.
//!
//! - [`view`]: the v1 view model (contract with panels; see docs/view-model-v1.md)
//! - [`config`]: hub config file
//! - [`prometheus`]: fixed PromQL queries against Prometheus
//! - [`ha`]: Home Assistant WebSocket client (state sync and service calls)
//! - [`todo`]: pluggable todo provider (first implementation: todo.txt)
//! - [`layout`]: turns readings, todos and entity states into a view tree
//! - [`state`]: per-panel rendering, last-known-good cache, ETags
//! - [`http`]: axum routes

pub mod assets;
pub mod config;
pub mod ha;
pub mod http;
pub mod layout;
pub mod prometheus;
pub mod state;
pub mod time_source;
pub mod todo;
pub mod view;
