use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use panel_hub::{
    config::Config, http, prometheus::PrometheusClient, state::AppState, todo::TodoTxt,
};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .context("usage: panel-hub <config.toml>")?;
    let config = Config::load(&path)?;
    let listen = config.listen.clone();

    let metrics = Arc::new(PrometheusClient::new(config.prometheus_url.clone()));
    let todo = Arc::new(TodoTxt::new(config.todo_path.clone()));
    let state = Arc::new(AppState::new(config, metrics, todo));

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
    tracing::info!(%listen, "hub listening");
    axum::serve(listener, http::router(state)).await?;
    Ok(())
}
