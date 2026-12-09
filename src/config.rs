//! Hub configuration. Panels never supply queries; everything they can see is defined here.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Address the HTTP server binds to, e.g. "0.0.0.0:8080".
    pub listen: String,
    /// Base URL of the Prometheus server, e.g. "http://prometheus:9090".
    pub prometheus_url: String,
    /// Path to the todo.txt file used by the todo provider.
    pub todo_path: PathBuf,
    #[serde(default)]
    pub metrics: Vec<MetricSpec>,
    #[serde(default)]
    pub panels: Vec<PanelConfig>,
}

/// A fixed PromQL query shown as a stat on the homelab card.
#[derive(Debug, Clone, Deserialize)]
pub struct MetricSpec {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub unit: String,
    pub promql: String,
    #[serde(default)]
    pub warn_at: Option<f64>,
    #[serde(default)]
    pub crit_at: Option<f64>,
}

/// Per-panel settings. `allowed_commands` is the panel's command allowlist.
#[derive(Debug, Clone, Deserialize)]
pub struct PanelConfig {
    pub id: String,
    #[serde(default)]
    pub allowed_commands: Vec<String>,
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        toml::from_str(&text).context("parsing config")
    }

    pub fn panel(&self, id: &str) -> Option<&PanelConfig> {
        self.panels.iter().find(|p| p.id == id)
    }
}
