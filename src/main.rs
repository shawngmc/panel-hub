use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context};
use panel_hub::assets::AssetStore;
use panel_hub::config::Config;
use panel_hub::ha::{HaClient, HomeAssistant, NoHomeAssistant};
use panel_hub::http;
use panel_hub::prometheus::PrometheusClient;
use panel_hub::state::AppState;
use panel_hub::time_source::SystemTimeSource;
use panel_hub::todo::TodoTxt;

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
    let assets = AssetStore::load(&config.assets)?;

    let ha: Arc<dyn HomeAssistant> = match (&config.ha_url, &config.ha_token_env) {
        (Some(url), Some(var)) => {
            let token = std::env::var(var).with_context(|| format!("env var {var} is not set"))?;
            HaClient::connect(url.clone(), token)
        }
        (None, _) => Arc::new(NoHomeAssistant),
        (Some(_), None) => bail!("ha_url is set but ha_token_env is not"),
    };

    let metrics = Arc::new(PrometheusClient::new(config.prometheus_url.clone()));
    let todo = Arc::new(TodoTxt::new(config.todo_path.clone()));
    let state = Arc::new(
        AppState::new(config, metrics, todo, ha, Arc::new(SystemTimeSource)).with_assets(assets),
    );
    // Load metrics before serving, so the first panel request has data.
    state.refresh_metrics().await;
    state.clone().spawn_refresh();

    let listener = tokio::net::TcpListener::bind(&listen)
        .await
        .with_context(|| format!("binding {listen}"))?;
    tracing::info!(%listen, "hub listening");
    axum::serve(listener, http::router(state)).await?;
    Ok(())
}
