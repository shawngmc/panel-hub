//! Metric source. The hub runs fixed PromQL from config; panels never send queries.

use anyhow::{anyhow, Context};
use async_trait::async_trait;
use serde::Deserialize;

#[async_trait]
pub trait MetricSource: Send + Sync {
    /// Instant query. `Ok(None)` means the query returned no series.
    async fn instant(&self, promql: &str) -> anyhow::Result<Option<f64>>;
}

pub struct PrometheusClient {
    base: String,
    http: reqwest::Client,
}

impl PrometheusClient {
    pub fn new(base_url: String) -> Self {
        Self {
            base: base_url.trim_end_matches('/').to_owned(),
            http: reqwest::Client::new(),
        }
    }
}

#[derive(Deserialize)]
struct QueryResponse {
    status: String,
    data: Option<QueryData>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct QueryData {
    result: Vec<Sample>,
}

#[derive(Deserialize)]
struct Sample {
    /// `[unix_timestamp, "value-as-string"]` per the Prometheus HTTP API.
    value: (f64, String),
}

#[async_trait]
impl MetricSource for PrometheusClient {
    async fn instant(&self, promql: &str) -> anyhow::Result<Option<f64>> {
        let resp: QueryResponse = self
            .http
            .get(format!("{}/api/v1/query", self.base))
            .query(&[("query", promql)])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
            .context("decoding prometheus response")?;

        if resp.status != "success" {
            return Err(anyhow!(
                "prometheus error: {}",
                resp.error.unwrap_or_else(|| resp.status.clone())
            ));
        }
        let data = resp
            .data
            .ok_or_else(|| anyhow!("prometheus response has no data"))?;
        let Some(sample) = data.result.first() else {
            return Ok(None);
        };
        let value: f64 = sample.value.1.parse().context("parsing sample value")?;
        Ok(value.is_finite().then_some(value))
    }
}
