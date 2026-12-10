//! Talks to the hub over HTTP. Blocking calls; run them off the UI thread.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Context};
use panel_hub::view::View;
use serde_json::{json, Value};

#[derive(Clone)]
pub struct Hub {
    base: String,
    panel: String,
    agent: ureq::Agent,
}

pub enum Fetched {
    /// The hub's ETag matched what we already have.
    Unchanged,
    Updated {
        view: View,
        etag: Option<String>,
    },
}

impl Hub {
    pub fn new(base: String, panel: String) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(5))
            .build();
        Self {
            base: base.trim_end_matches('/').to_owned(),
            panel,
            agent,
        }
    }

    /// Fetch the panel's view, sending the last ETag so an unchanged view costs no body.
    pub fn fetch(&self, etag: Option<&str>) -> anyhow::Result<Fetched> {
        let url = format!("{}/v1/panels/{}/view", self.base, self.panel);
        let mut req = self.agent.get(&url);
        if let Some(tag) = etag {
            req = req.set("If-None-Match", tag);
        }
        match req.call() {
            Ok(resp) if resp.status() == 304 => Ok(Fetched::Unchanged),
            Ok(resp) => {
                let etag = resp.header("ETag").map(str::to_owned);
                let view: View = resp.into_json().context("parsing view JSON")?;
                Ok(Fetched::Updated { view, etag })
            }
            Err(ureq::Error::Status(304, _)) => Ok(Fetched::Unchanged),
            Err(ureq::Error::Status(code, _)) => Err(anyhow!("hub returned HTTP {code}")),
            Err(e) => Err(anyhow!("cannot reach hub: {e}")),
        }
    }

    /// Download an asset's bytes. Assets are fixed for the hub's lifetime, so callers cache them.
    pub fn fetch_asset(&self, id: &str) -> anyhow::Result<Vec<u8>> {
        let url = format!("{}/v1/assets/{}", self.base, id);
        let resp = self
            .agent
            .get(&url)
            .call()
            .map_err(|e| anyhow!("fetching asset {id}: {e}"))?;
        let mut bytes = Vec::new();
        std::io::Read::read_to_end(&mut resp.into_reader(), &mut bytes)
            .context("reading asset body")?;
        Ok(bytes)
    }

    /// Send a command. The hub checks it against this panel's allowlist.
    pub fn send(&self, command_id: &str, args: Value) -> anyhow::Result<()> {
        let url = format!("{}/v1/commands", self.base);
        let body = json!({
            "request_id": next_request_id(),
            "command_id": command_id,
            "args": args,
        });
        self.agent
            .post(&url)
            .set("X-Panel-Id", &self.panel)
            .send_json(body)
            .map(|_| ())
            .map_err(|e| anyhow!("command {command_id} failed: {e}"))
    }
}

fn next_request_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{millis}-{}", COUNTER.fetch_add(1, Ordering::Relaxed))
}
