//! Per-panel rendering: query metrics, read todos and entity states, build and
//! validate the view, and keep the last good render for ETags and fallback.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use sha2::{Digest, Sha256};

use crate::config::{Config, PanelConfig};
use crate::ha::HomeAssistant;
use crate::layout;
use crate::prometheus::MetricSource;
use crate::todo::TodoProvider;
use crate::view::{self, Known, View, SCHEMA_VERSION};

/// A rendered view ready to serve.
#[derive(Debug, Clone)]
pub struct Rendered {
    /// Hash of the view tree, without the envelope. Changes only when content changes.
    pub etag: String,
    pub generated_at: i64,
    pub body: Vec<u8>,
}

pub struct AppState {
    pub config: Config,
    metrics: Arc<dyn MetricSource>,
    pub todo: Arc<dyn TodoProvider>,
    pub ha: Arc<dyn HomeAssistant>,
    /// Last successful reading per metric ID, used when a query fails.
    last_good: Mutex<HashMap<String, f64>>,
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
    ) -> Self {
        Self {
            config,
            metrics,
            todo,
            ha,
            last_good: Mutex::new(HashMap::new()),
            rendered: Mutex::new(HashMap::new()),
        }
    }

    /// Render the view for one panel.
    ///
    /// - A failed metric query falls back to its last good value, marked stale.
    /// - If the todo source fails, the error is returned and the route answers 503.
    /// - If the new view fails validation, the last good render is served instead.
    pub async fn render(&self, panel: &PanelConfig) -> anyhow::Result<Rendered> {
        let mut stats: Vec<Known> = Vec::with_capacity(self.config.metrics.len());
        for spec in &self.config.metrics {
            let (value, stale) = match self.metrics.instant(&spec.promql).await {
                Ok(Some(v)) => {
                    self.last_good.lock().unwrap().insert(spec.id.clone(), v);
                    (Some(v), false)
                }
                Ok(None) => (None, false),
                Err(e) => {
                    tracing::warn!(metric = %spec.id, error = %e, "metric query failed");
                    let last = self.last_good.lock().unwrap().get(&spec.id).copied();
                    (last, last.is_some())
                }
            };
            stats.push(layout::metric_stat(spec, value, stale));
        }

        let todos = self.todo.list().await?;
        let toggles: Vec<Known> = self
            .config
            .toggles
            .iter()
            .map(|t| layout::toggle(t, self.ha.entity_state(&t.entity_id).as_deref()))
            .collect();
        let root = layout::build_root(stats, &todos, toggles);

        let allowed: Vec<&str> = panel.allowed_commands.iter().map(String::as_str).collect();
        let draft = View {
            schema: SCHEMA_VERSION.into(),
            panel: panel.id.clone(),
            generated_at: 0,
            root,
        };
        if let Err(errs) = view::validate(&draft, &allowed) {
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

    fn last_served(&self, panel_id: &str) -> Option<Rendered> {
        self.rendered.lock().unwrap().get(panel_id).cloned()
    }
}
