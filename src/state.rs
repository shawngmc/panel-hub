//! Per-panel rendering. Metrics come from a background cache refreshed on a
//! timer, so panel requests never trigger Prometheus queries. Also holds the
//! last good render for ETags and validation fallback.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use futures_util::future::join_all;
use sha2::{Digest, Sha256};

use crate::assets::AssetStore;
use crate::config::{ClockConfig, Config, PanelConfig, Widget};
use crate::ha::HomeAssistant;
use crate::layout;
use crate::prometheus::MetricSource;
use crate::time_source::TimeSource;
use crate::todo::TodoProvider;
use crate::view::{self, Known, View, SCHEMA_VERSION};

/// Upper bound on one Prometheus query, so a hung server can't stall a refresh.
const QUERY_TIMEOUT: Duration = Duration::from_secs(5);

/// A rendered view ready to serve.
#[derive(Debug, Clone)]
pub struct Rendered {
    /// Hash of the view tree, without the envelope. Changes only when content changes.
    pub etag: String,
    pub generated_at: i64,
    pub body: Vec<u8>,
}

#[derive(Default)]
struct MetricCache {
    /// Last successful value per metric ID, with when it was read.
    good: HashMap<String, (f64, Instant)>,
    /// Metrics whose most recent refresh failed.
    failing: HashSet<String>,
}

pub struct AppState {
    pub config: Config,
    metrics: Arc<dyn MetricSource>,
    pub todo: Arc<dyn TodoProvider>,
    pub ha: Arc<dyn HomeAssistant>,
    pub time: Arc<dyn TimeSource>,
    pub assets: AssetStore,
    cache: Mutex<MetricCache>,
    /// Last served render per panel ID.
    rendered: Mutex<HashMap<String, Rendered>>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

impl AppState {
    pub fn new(
        config: Config,
        metrics: Arc<dyn MetricSource>,
        todo: Arc<dyn TodoProvider>,
        ha: Arc<dyn HomeAssistant>,
        time: Arc<dyn TimeSource>,
    ) -> Self {
        Self {
            config,
            metrics,
            todo,
            ha,
            time,
            assets: AssetStore::default(),
            cache: Mutex::new(MetricCache::default()),
            rendered: Mutex::new(HashMap::new()),
        }
    }

    /// Attach the loaded assets. Views may only reference IDs in this store.
    pub fn with_assets(mut self, assets: AssetStore) -> Self {
        self.assets = assets;
        self
    }

    fn refresh_interval(&self) -> Duration {
        Duration::from_secs(self.config.refresh_secs)
    }

    /// A reading older than this is shown as stale even if the last refresh didn't fail.
    fn stale_after(&self) -> Duration {
        self.refresh_interval() * 3
    }

    /// Query every metric once, in parallel, and update the cache.
    ///
    /// A failed query keeps the last good value and marks it failing. A query that
    /// returns no series clears the value, so the panel shows "—".
    pub async fn refresh_metrics(&self) {
        let queries = self.config.metrics.iter().map(|spec| async move {
            let outcome =
                match tokio::time::timeout(QUERY_TIMEOUT, self.metrics.instant(&spec.promql)).await
                {
                    Ok(result) => result,
                    Err(_) => Err(anyhow!(
                        "query timed out after {}s",
                        QUERY_TIMEOUT.as_secs()
                    )),
                };
            (spec.id.as_str(), outcome)
        });
        let results = join_all(queries).await;

        let mut cache = self.cache.lock().unwrap();
        for (id, outcome) in results {
            match outcome {
                Ok(Some(value)) => {
                    cache.good.insert(id.to_owned(), (value, Instant::now()));
                    cache.failing.remove(id);
                }
                Ok(None) => {
                    cache.good.remove(id);
                    cache.failing.remove(id);
                }
                Err(e) => {
                    tracing::warn!(metric = %id, error = %e, "metric query failed");
                    cache.failing.insert(id.to_owned());
                }
            }
        }
    }

    /// Run `refresh_metrics` on a timer. The first refresh happens one interval from now;
    /// call `refresh_metrics` once before serving to have data at startup.
    pub fn spawn_refresh(self: Arc<Self>) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let period = self.refresh_interval();
            let mut ticker = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticker.tick().await;
                self.refresh_metrics().await;
            }
        })
    }

    /// One stat per configured metric, from the cache. Never queries Prometheus.
    fn metric_stats(&self) -> Vec<Known> {
        let cache = self.cache.lock().unwrap();
        let stale_after = self.stale_after();
        self.config
            .metrics
            .iter()
            .map(|spec| {
                let (value, stale) = match cache.good.get(&spec.id) {
                    Some((value, read_at)) => (
                        Some(*value),
                        cache.failing.contains(&spec.id) || read_at.elapsed() > stale_after,
                    ),
                    None => (None, false),
                };
                layout::metric_stat(spec, value, stale)
            })
            .collect()
    }

    /// Render the view for one panel.
    ///
    /// - Metrics come from the cache. Stale readings are marked as such.
    /// - If the todo source fails, the error is returned and the route answers 503.
    /// - If the new view fails validation, the last good render is served instead.
    pub async fn render(&self, panel: &PanelConfig) -> anyhow::Result<Rendered> {
        let layout = self
            .config
            .layout(&panel.layout)
            .ok_or_else(|| anyhow!("panel {} has no layout {}", panel.id, panel.layout))?;
        let stats = self.metric_stats();

        // Only read the todo file when the layout shows it.
        let todos = if layout.cells.iter().any(|c| c.widget == Widget::Todo) {
            self.todo.list().await?
        } else {
            Vec::new()
        };
        let toggles: Vec<Known> = self
            .config
            .toggles
            .iter()
            .map(|t| layout::toggle(t, self.ha.entity_state(&t.entity_id).as_deref()))
            .collect();
        let clock = self.config.clock.as_ref().map(|c| self.clock_card(c));
        let root = layout::build_layout(layout, clock, stats, &todos, toggles);

        // The panel may send exactly the commands its layout's widgets use.
        let commands = layout.commands();
        let allowed: Vec<&str> = commands.iter().map(String::as_str).collect();
        let draft = View {
            schema: SCHEMA_VERSION.into(),
            panel: panel.id.clone(),
            generated_at: 0,
            root,
        };
        let asset_ids = self.assets.ids();
        if let Err(errs) = view::validate(&draft, &allowed, &asset_ids) {
            tracing::error!(panel = %panel.id, errors = ?errs, "view failed validation");
            return self
                .last_served(&panel.id)
                .ok_or_else(|| anyhow!("view invalid and no previous view: {}", errs.join("; ")));
        }

        let etag = format!("{:x}", Sha256::digest(serde_json::to_vec(&draft.root)?));
        let mut served = self.rendered.lock().unwrap();
        // Keep the old timestamp when content is unchanged, so 304 responses stay valid.
        let generated_at = match served.get(&panel.id) {
            Some(prev) if prev.etag == etag => prev.generated_at,
            _ => now_unix(),
        };
        let view = View {
            generated_at,
            ..draft
        };
        let out = Rendered {
            etag,
            generated_at,
            body: serde_json::to_vec(&view)?,
        };
        served.insert(panel.id.clone(), out.clone());
        Ok(out)
    }

    /// Clock card with the time formatted in the configured zone.
    fn clock_card(&self, cfg: &ClockConfig) -> crate::view::Node {
        let zone: chrono_tz::Tz = cfg.timezone.parse().unwrap_or(chrono_tz::UTC);
        let local = self.time.now_utc().with_timezone(&zone);
        let time_format = if cfg.show_seconds {
            "%H:%M:%S"
        } else {
            "%H:%M"
        };
        layout::clock_card(
            local.format(time_format).to_string(),
            local.format("%A, %-d %B %Y").to_string(),
        )
    }

    fn last_served(&self, panel_id: &str) -> Option<Rendered> {
        self.rendered.lock().unwrap().get(panel_id).cloned()
    }
}
