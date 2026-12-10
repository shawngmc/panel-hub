//! Hub configuration. Panels never supply queries or entity IDs; everything they
//! can show or change is defined here.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use serde::Deserialize;

use crate::layout::TODO_COMMAND;
use crate::view::is_valid_asset_id;

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    /// Address the HTTP server binds to, e.g. "0.0.0.0:8080".
    pub listen: String,
    /// Base URL of the Prometheus server, e.g. "http://prometheus:9090".
    pub prometheus_url: String,
    /// Path to the todo.txt file used by the todo provider.
    pub todo_path: PathBuf,
    /// How often the hub queries Prometheus. Panels never trigger queries.
    #[serde(default = "default_refresh_secs")]
    pub refresh_secs: u64,
    /// Home Assistant WebSocket endpoint. Omit to run without Home Assistant.
    #[serde(default)]
    pub ha_url: Option<String>,
    /// Name of the environment variable that holds the HA long-lived token.
    /// The token itself never goes in this file.
    #[serde(default)]
    pub ha_token_env: Option<String>,
    #[serde(default)]
    pub metrics: Vec<MetricSpec>,
    #[serde(default)]
    pub toggles: Vec<ToggleSpec>,
    /// Optional clock card, computed per request.
    #[serde(default)]
    pub clock: Option<ClockConfig>,
    #[serde(default)]
    pub panels: Vec<PanelConfig>,
    /// Static files served at `/v1/assets/{id}`, such as background images.
    #[serde(default)]
    pub assets: Vec<AssetSpec>,
}

/// A file the hub serves to panels. Panels refer to it by `id`.
#[derive(Debug, Clone, Deserialize)]
pub struct AssetSpec {
    pub id: String,
    pub path: PathBuf,
    pub content_type: String,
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

/// A switchable entity shown as a toggle. Panels act on it only through `command_id`.
#[derive(Debug, Clone, Deserialize)]
pub struct ToggleSpec {
    pub command_id: String,
    pub label: String,
    /// Home Assistant entity, e.g. "light.kitchen_ceiling". The domain must support `toggle`.
    pub entity_id: String,
}

/// Clock card settings. The time zone is an IANA name, e.g. "America/Los_Angeles".
#[derive(Debug, Clone, Deserialize)]
pub struct ClockConfig {
    pub timezone: String,
    /// With seconds, the clock changes every second. Handy for checking update timing.
    #[serde(default = "default_true")]
    pub show_seconds: bool,
}

fn default_true() -> bool {
    true
}

/// Per-panel settings. `allowed_commands` is the panel's command allowlist.
#[derive(Debug, Clone, Deserialize)]
pub struct PanelConfig {
    pub id: String,
    #[serde(default)]
    pub allowed_commands: Vec<String>,
}

fn default_refresh_secs() -> u64 {
    15
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let config: Config = toml::from_str(&text).context("parsing config")?;
        config.validate()?;
        Ok(config)
    }

    /// Check settings that serde cannot: entity IDs, duplicate commands, and
    /// panel allowlists that name commands which don't exist.
    pub fn validate(&self) -> anyhow::Result<()> {
        if let Some(clock) = &self.clock {
            clock
                .timezone
                .parse::<chrono_tz::Tz>()
                .map_err(|_| anyhow!("unknown time zone {}", clock.timezone))?;
        }
        let mut asset_ids: Vec<&str> = Vec::new();
        for asset in &self.assets {
            if !is_valid_asset_id(&asset.id) {
                bail!("asset id {:?} is not valid", asset.id);
            }
            if asset_ids.contains(&asset.id.as_str()) {
                bail!("duplicate asset id {}", asset.id);
            }
            asset_ids.push(&asset.id);
        }
        if self.refresh_secs == 0 {
            bail!("refresh_secs must be at least 1");
        }
        let mut known: Vec<&str> = vec![TODO_COMMAND];
        for toggle in &self.toggles {
            if !toggle.entity_id.contains('.') {
                bail!(
                    "toggle {} entity_id must look like domain.name",
                    toggle.command_id
                );
            }
            if known.contains(&toggle.command_id.as_str()) {
                bail!("duplicate command_id {}", toggle.command_id);
            }
            known.push(&toggle.command_id);
        }
        for panel in &self.panels {
            for command in &panel.allowed_commands {
                if !known.contains(&command.as_str()) {
                    bail!("panel {} allows unknown command {command}", panel.id);
                }
            }
        }
        Ok(())
    }

    pub fn panel(&self, id: &str) -> Option<&PanelConfig> {
        self.panels.iter().find(|p| p.id == id)
    }

    pub fn toggle(&self, command_id: &str) -> Option<&ToggleSpec> {
        self.toggles.iter().find(|t| t.command_id == command_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(panels: &str, toggles: &str) -> String {
        format!("listen = \"x\"\nprometheus_url = \"x\"\ntodo_path = \"x\"\n{toggles}\n{panels}")
    }

    #[test]
    fn rejects_panel_allowing_unknown_command() {
        let text = base(
            "[[panels]]\nid = \"p\"\nallowed_commands = [\"ha.door.unlock\"]\n",
            "",
        );
        let config: Config = toml::from_str(&text).unwrap();
        let err = config.validate().unwrap_err().to_string();
        assert!(err.contains("ha.door.unlock"), "{err}");
    }

    #[test]
    fn accepts_toggle_and_todo_commands() {
        let text = base(
            "[[panels]]\nid = \"p\"\nallowed_commands = [\"todo.check\", \"ha.light.toggle\"]\n",
            "[[toggles]]\ncommand_id = \"ha.light.toggle\"\nlabel = \"Light\"\nentity_id = \"light.kitchen\"\n",
        );
        let config: Config = toml::from_str(&text).unwrap();
        config.validate().unwrap();
    }

    #[test]
    fn rejects_unknown_time_zone() {
        let text = format!("{}\n[clock]\ntimezone = \"Mars/Olympus\"\n", base("", ""));
        let config: Config = toml::from_str(&text).unwrap();
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("Mars/Olympus"));
    }

    #[test]
    fn rejects_entity_without_domain() {
        let text = base(
            "",
            "[[toggles]]\ncommand_id = \"ha.x\"\nlabel = \"X\"\nentity_id = \"kitchen\"\n",
        );
        let config: Config = toml::from_str(&text).unwrap();
        assert!(config.validate().is_err());
    }
}
