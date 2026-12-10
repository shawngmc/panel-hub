use std::path::PathBuf;
use std::sync::Arc;

use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use panel_hub::assets::AssetStore;
use panel_hub::config::Config;
use panel_hub::ha::NoHomeAssistant;
use panel_hub::http;
use panel_hub::prometheus::PrometheusClient;
use panel_hub::state::AppState;
use panel_hub::time_source::SystemTimeSource;
use panel_hub::todo::TodoTxt;
use tower::ServiceExt;

const PNG: &[u8] = b"\x89PNG fake bytes";

fn app() -> axum::Router {
    let dir = std::env::temp_dir().join(format!("panel-hub-assets-api-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path: PathBuf = dir.join("wall.png");
    std::fs::write(&path, PNG).unwrap();

    let config: Config = toml::from_str(&format!(
        r#"
        listen = "unused"
        prometheus_url = "http://127.0.0.1:1"
        todo_path = "/nonexistent/todo.txt"
        [[assets]]
        id = "wall"
        path = "{}"
        content_type = "image/png"
        "#,
        path.display()
    ))
    .unwrap();
    config.validate().unwrap();
    let assets = AssetStore::load(&config.assets).unwrap();
    let state = Arc::new(
        AppState::new(
            config,
            Arc::new(PrometheusClient::new("http://127.0.0.1:1".into())),
            Arc::new(TodoTxt::new(PathBuf::from("/nonexistent/todo.txt"))),
            Arc::new(NoHomeAssistant),
            Arc::new(SystemTimeSource),
        )
        .with_assets(assets),
    );
    http::router(state)
}

#[tokio::test]
async fn serves_asset_bytes_with_type_and_etag() {
    let resp = app()
        .oneshot(Request::get("/v1/assets/wall").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(resp.headers()[header::CONTENT_TYPE], "image/png");
    let etag = resp.headers()[header::ETAG].to_str().unwrap().to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'));
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    assert_eq!(&bytes[..], PNG);
}

#[tokio::test]
async fn matching_etag_returns_not_modified() {
    let app = app();
    let first = app
        .clone()
        .oneshot(Request::get("/v1/assets/wall").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let etag = first.headers()[header::ETAG].to_str().unwrap().to_owned();

    let resp = app
        .oneshot(
            Request::get("/v1/assets/wall")
                .header(header::IF_NONE_MATCH, etag)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_MODIFIED);
}

#[tokio::test]
async fn unknown_asset_is_not_found() {
    let resp = app()
        .oneshot(Request::get("/v1/assets/nope").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[test]
fn duplicate_or_invalid_asset_ids_fail_config_validation() {
    let dup: Config = toml::from_str(
        r#"
        listen = "x"
        prometheus_url = "x"
        todo_path = "x"
        [[assets]]
        id = "wall"
        path = "a"
        content_type = "image/png"
        [[assets]]
        id = "wall"
        path = "b"
        content_type = "image/png"
        "#,
    )
    .unwrap();
    assert!(dup
        .validate()
        .unwrap_err()
        .to_string()
        .contains("duplicate asset"));

    let bad: Config = toml::from_str(
        r#"
        listen = "x"
        prometheus_url = "x"
        todo_path = "x"
        [[assets]]
        id = "../etc"
        path = "a"
        content_type = "image/png"
        "#,
    )
    .unwrap();
    assert!(bad.validate().is_err());
}
