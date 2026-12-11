//! Hub configuration. Panels never supply queries or entity IDs; everything they
//! can show or change is defined here.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use serde::Deserialize;

use crate::layout::TODO_COMMAND;
use crate::view::{is_hex_color, is_valid_asset_id, Background, Fit, MAX_BOARD_DIM};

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
    /// Clock settings, used by the `clock` widget.
    #[serde(default)]
    pub clock: Option<ClockConfig>,
    #[serde(default)]
    pub panels: Vec<PanelConfig>,
    /// Static files served at `/v1/assets/{id}`, such as background images.
    #[serde(default)]
    pub assets: Vec<AssetSpec>,
    /// Board layouts. Each panel shows one of these.
    #[serde(default)]
    pub layouts: Vec<LayoutConfig>,
}

/// A file the hub serves to panels. Panels refer to it by `id`.
#[derive(Debug, Clone, Deserialize)]
pub struct AssetSpec {
    pub id: String,
    pub path: PathBuf,
    pub content_type: String,
}

/// A fixed PromQL query shown as a stat by the `homelab` widget.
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

/// Clock settings. The time zone is an IANA name, e.g. "America/Los_Angeles".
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

/// A panel the hub serves. Its layout decides what it shows and which commands
/// it may send.
#[derive(Debug, Clone, Deserialize)]
pub struct PanelConfig {
    pub id: String,
    /// ID of an entry in `layouts`.
    pub layout: String,
}

/// A board a panel can show. Cells place widgets on a fixed grid, the same
/// grid the view's board uses.
#[derive(Debug, Clone, Deserialize)]
pub struct LayoutConfig {
    pub id: String,
    pub rows: u8,
    pub columns: u8,
    /// Space between cells, in logical units.
    #[serde(default)]
    pub gap: u8,
    /// `#RRGGBB`.
    #[serde(default)]
    pub background_color: Option<String>,
    /// Must name an entry in `assets`.
    #[serde(default)]
    pub background_image: Option<String>,
    #[serde(default)]
    pub cells: Vec<CellConfig>,
}

impl LayoutConfig {
    /// The view background, or `None` when nothing is configured.
    pub fn background(&self) -> Option<Background> {
        if self.background_color.is_none() && self.background_image.is_none() {
            return None;
        }
        Some(Background {
            color: self.background_color.clone(),
            image: self.background_image.clone(),
            fit: Fit::Cover,
        })
    }

    /// Commands a panel showing this layout may send: exactly those its widgets use.
    pub fn commands(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut add = |c: &str| {
            if !out.iter().any(|x| x == c) {
                out.push(c.to_owned());
            }
        };
        for cell in &self.cells {
            match cell.widget {
                Widget::Todo => add(TODO_COMMAND),
                Widget::Toggles => cell.commands.iter().for_each(|c| add(c)),
                Widget::Clock | Widget::Homelab => {}
            }
        }
        out
    }
}

/// One widget placed on a layout's board.
#[derive(Debug, Clone, Deserialize)]
pub struct CellConfig {
    pub widget: Widget,
    pub x: u8,
    pub y: u8,
    pub width: u8,
    pub height: u8,
    /// `toggles` widget only: the toggles to show, by `command_id`.
    #[serde(default)]
    pub commands: Vec<String>,
}

/// The widgets a layout can place. Each may appear once per layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Widget {
    /// Current time and date. Needs a `[clock]` section.
    Clock,
    /// Every configured metric, as stats.
    Homelab,
    /// The todo list. Its items can be checked.
    Todo,
    /// Toggles named in the cell's `commands`.
    Toggles,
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

    /// Check what serde cannot: IDs, time zones, entity IDs, and that every
    /// layout is a valid board whose widgets have what they need.
    pub fn validate(&self) -> anyhow::Result<()> {
        if let Some(clock) = &self.clock {
            clock
                .timezone
                .parse::<chrono_tz::Tz>()
                .map_err(|_| anyhow!("unknown time zone {}", clock.timezone))?;
        }
        if self.refresh_secs == 0 {
            bail!("refresh_secs must be at least 1");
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

        let mut toggle_ids: Vec<&str> = Vec::new();
        for toggle in &self.toggles {
            if !toggle.entity_id.contains('.') {
                bail!(
                    "toggle {} entity_id must look like domain.name",
                    toggle.command_id
                );
            }
            if toggle_ids.contains(&toggle.command_id.as_str()) {
                bail!("duplicate command_id {}", toggle.command_id);
            }
            toggle_ids.push(&toggle.command_id);
        }

        let mut layout_ids: HashSet<&str> = HashSet::new();
        for layout in &self.layouts {
            if !layout_ids.insert(layout.id.as_str()) {
                bail!("duplicate layout id {}", layout.id);
            }
            self.validate_layout(layout, &asset_ids, &toggle_ids)?;
        }

        let mut panel_ids: HashSet<&str> = HashSet::new();
        for panel in &self.panels {
            if !panel_ids.insert(panel.id.as_str()) {
                bail!("duplicate panel id {}", panel.id);
            }
            if !layout_ids.contains(panel.layout.as_str()) {
                bail!("panel {} uses unknown layout {}", panel.id, panel.layout);
            }
        }
        Ok(())
    }

    fn validate_layout(
        &self,
        layout: &LayoutConfig,
        asset_ids: &[&str],
        toggle_ids: &[&str],
    ) -> anyhow::Result<()> {
        let id = &layout.id;
        if layout.rows == 0
            || layout.rows > MAX_BOARD_DIM
            || layout.columns == 0
            || layout.columns > MAX_BOARD_DIM
        {
            bail!("layout {id}: rows and columns must be 1..={MAX_BOARD_DIM}");
        }
        if let Some(color) = &layout.background_color {
            if !is_hex_color(color) {
                bail!("layout {id}: background_color {color} must look like #RRGGBB");
            }
        }
        if let Some(image) = &layout.background_image {
            if !asset_ids.contains(&image.as_str()) {
                bail!("layout {id}: background_image {image} is not a configured asset");
            }
        }

        let (rows, columns) = (layout.rows as usize, layout.columns as usize);
        let mut occupied = vec![false; rows * columns];
        let mut widgets: HashSet<Widget> = HashSet::new();
        for cell in &layout.cells {
            let at = format!("layout {id} {:?} cell", cell.widget);
            if cell.width == 0 || cell.height == 0 {
                bail!("{at}: width and height must be at least 1");
            }
            let (x, y) = (cell.x as usize, cell.y as usize);
            let (w, h) = (cell.width as usize, cell.height as usize);
            if x + w > columns || y + h > rows {
                bail!("{at}: lies outside the {rows}x{columns} board");
            }
            for row in y..y + h {
                for col in x..x + w {
                    let slot = &mut occupied[row * columns + col];
                    if *slot {
                        bail!("{at}: overlaps another cell");
                    }
                    *slot = true;
                }
            }
            if !widgets.insert(cell.widget) {
                bail!("layout {id}: {:?} appears more than once", cell.widget);
            }
            match cell.widget {
                Widget::Clock if self.clock.is_none() => {
                    bail!("{at} needs a [clock] section");
                }
                Widget::Toggles => {
                    if cell.commands.is_empty() {
                        bail!("{at} needs commands");
                    }
                    for command in &cell.commands {
                        if !toggle_ids.contains(&command.as_str()) {
                            bail!("{at} uses unknown toggle command {command}");
                        }
                    }
                }
                Widget::Clock | Widget::Homelab | Widget::Todo => {
                    if !cell.commands.is_empty() {
                        bail!("{at} takes no commands");
                    }
                }
            }
        }
        Ok(())
    }

    pub fn panel(&self, id: &str) -> Option<&PanelConfig> {
        self.panels.iter().find(|p| p.id == id)
    }

    pub fn layout(&self, id: &str) -> Option<&LayoutConfig> {
        self.layouts.iter().find(|l| l.id == id)
    }

    pub fn toggle(&self, command_id: &str) -> Option<&ToggleSpec> {
        self.toggles.iter().find(|t| t.command_id == command_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "listen = \"x\"\nprometheus_url = \"x\"\ntodo_path = \"x\"\n";
    const CLOCK: &str = "[clock]\ntimezone = \"America/Los_Angeles\"\n";
    const LIGHT: &str = "[[toggles]]\ncommand_id = \"ha.light\"\nlabel = \"Light\"\nentity_id = \"light.kitchen\"\n";

    fn parse(text: &str) -> Config {
        toml::from_str(&format!("{HEAD}{text}")).expect("config parses")
    }

    #[test]
    fn panel_must_name_a_layout() {
        let config = parse("[[panels]]\nid = \"p\"\nlayout = \"nope\"\n");
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("unknown layout"));
    }

    #[test]
    fn layout_commands_come_from_its_widgets() {
        let config = parse(&format!(
            "{LIGHT}\n[[layouts]]\nid = \"main\"\nrows = 2\ncolumns = 2\n\
             [[layouts.cells]]\nwidget = \"todo\"\nx = 0\ny = 0\nwidth = 1\nheight = 2\n\
             [[layouts.cells]]\nwidget = \"toggles\"\nx = 1\ny = 0\nwidth = 1\nheight = 1\n\
             commands = [\"ha.light\"]\n\
             [[panels]]\nid = \"p\"\nlayout = \"main\"\n"
        ));
        config.validate().unwrap();
        let layout = config.layout("main").unwrap();
        assert_eq!(layout.commands(), vec![TODO_COMMAND, "ha.light"]);
    }

    #[test]
    fn toggles_widget_rejects_unknown_command() {
        let config = parse(&format!(
            "{LIGHT}\n[[layouts]]\nid = \"main\"\nrows = 1\ncolumns = 1\n\
             [[layouts.cells]]\nwidget = \"toggles\"\nx = 0\ny = 0\nwidth = 1\nheight = 1\n\
             commands = [\"ha.door.unlock\"]\n"
        ));
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("unknown toggle"));
    }

    #[test]
    fn clock_widget_needs_clock_config() {
        let config = parse(
            "[[layouts]]\nid = \"main\"\nrows = 1\ncolumns = 1\n\
             [[layouts.cells]]\nwidget = \"clock\"\nx = 0\ny = 0\nwidth = 1\nheight = 1\n",
        );
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("[clock]"));
    }

    #[test]
    fn overlapping_and_outside_cells_are_rejected() {
        let overlap = parse(&format!(
            "{CLOCK}[[layouts]]\nid = \"a\"\nrows = 2\ncolumns = 2\n\
             [[layouts.cells]]\nwidget = \"clock\"\nx = 0\ny = 0\nwidth = 2\nheight = 1\n\
             [[layouts.cells]]\nwidget = \"homelab\"\nx = 1\ny = 0\nwidth = 1\nheight = 1\n"
        ));
        assert!(overlap
            .validate()
            .unwrap_err()
            .to_string()
            .contains("overlaps"));

        let outside = parse(&format!(
            "{CLOCK}[[layouts]]\nid = \"a\"\nrows = 2\ncolumns = 2\n\
             [[layouts.cells]]\nwidget = \"clock\"\nx = 1\ny = 0\nwidth = 2\nheight = 1\n"
        ));
        assert!(outside
            .validate()
            .unwrap_err()
            .to_string()
            .contains("outside"));
    }

    #[test]
    fn widget_may_appear_only_once_per_layout() {
        let config = parse(
            "[[layouts]]\nid = \"a\"\nrows = 1\ncolumns = 2\n\
             [[layouts.cells]]\nwidget = \"homelab\"\nx = 0\ny = 0\nwidth = 1\nheight = 1\n\
             [[layouts.cells]]\nwidget = \"homelab\"\nx = 1\ny = 0\nwidth = 1\nheight = 1\n",
        );
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("more than once"));
    }

    #[test]
    fn layout_background_must_be_valid() {
        let bad_color =
            parse("[[layouts]]\nid = \"a\"\nrows = 1\ncolumns = 1\nbackground_color = \"navy\"\n");
        assert!(bad_color
            .validate()
            .unwrap_err()
            .to_string()
            .contains("#RRGGBB"));

        let bad_image =
            parse("[[layouts]]\nid = \"a\"\nrows = 1\ncolumns = 1\nbackground_image = \"wall\"\n");
        assert!(bad_image
            .validate()
            .unwrap_err()
            .to_string()
            .contains("not a configured asset"));

        let good = parse(
            "[[assets]]\nid = \"wall\"\npath = \"a\"\ncontent_type = \"image/png\"\n\
             [[layouts]]\nid = \"a\"\nrows = 1\ncolumns = 1\nbackground_image = \"wall\"\n\
             background_color = \"#101418\"\n",
        );
        good.validate().unwrap();
        let bg = good.layout("a").unwrap().background().unwrap();
        assert_eq!(bg.image.as_deref(), Some("wall"));
        assert_eq!(bg.color.as_deref(), Some("#101418"));
    }

    #[test]
    fn rejects_unknown_time_zone() {
        let config = parse("[clock]\ntimezone = \"Mars/Olympus\"\n");
        assert!(config
            .validate()
            .unwrap_err()
            .to_string()
            .contains("Mars/Olympus"));
    }

    #[test]
    fn rejects_entity_without_domain() {
        let config =
            parse("[[toggles]]\ncommand_id = \"ha.x\"\nlabel = \"X\"\nentity_id = \"kitchen\"\n");
        assert!(config.validate().is_err());
    }

    #[test]
    fn example_config_is_valid() {
        let example = include_str!("../config/hub.example.toml");
        let config: Config = toml::from_str(example).expect("example parses");
        config.validate().expect("example validates");
    }
}
