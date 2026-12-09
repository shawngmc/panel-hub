//! Hub-side library for the wall-panel system.
//!
//! - [`view`]: the v1 view model (contract with panels; see docs/view-model-v1.md)
//! - [`config`]: hub config file
//! - [`prometheus`]: fixed PromQL queries against Prometheus
//! - [`todo`]: pluggable todo provider (first implementation: todo.txt)
//! - [`layout`]: turns metric readings and todos into a view tree
//! - [`state`]: per-panel rendering, last-known-good cache, ETags
//! - [`http`]: axum routes

pub mod config;
pub mod http;
pub mod layout;
pub mod prometheus;
pub mod state;
pub mod todo;
pub mod view;
