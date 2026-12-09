use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use panel_hub::config::{Config, MetricSpec, PanelConfig};
use panel_hub::http;
use panel_hub::prometheus::MetricSource;
use panel_hub::state::AppState;
use panel_hub::todo::{TodoItem, TodoProvider};
use panel_hub::view::{validate, View};
use tower::ServiceExt;

const ALLOWED: &[&str] = &["todo.check"];

struct FakeMetrics {
    /// Keyed by PromQL text.
    values: HashMap<String, f64>,
    fail: Mutex<bool>,
}

#[async_trait]
impl MetricSource for FakeMetrics {
    async fn instant(&self, promql: &str) -> anyhow::Result<Option<f64>> {
        if *self.fail.lock().unwrap() {
            anyhow::bail!("prometheus unreachable");
        }
        Ok(self.values.get(promql).copied())
    }
}

struct FakeTodo {
    items: Mutex<Vec<TodoItem>>,
}

#[async_trait]
impl TodoProvider for FakeTodo {
    async fn list(&self) -> anyhow::Result<Vec<TodoItem>> {
        Ok(self.items.lock().unwrap().clone())
    }
    async fn set_done(&self, item_id: &str, done: bool) -> anyhow::Result<()> {
        let mut items = self.items.lock().unwrap();
        let item = items
            .iter_mut()
            .find(|i| i.id == item_id)
            .ok_or_else(|| anyhow::anyhow!("no such item"))?;
        item.checked = done;
        Ok(())
    }
}

struct Harness {
    app: Router,
    metrics: Arc<FakeMetrics>,
    todo: Arc<FakeTodo>,
}

fn harness() -> Harness {
    let config = Config {
        listen: "unused".into(),
        prometheus_url: "unused".into(),
        todo_path: PathBuf::new(),
        metrics: vec![
            MetricSpec {
                id: "cpu".into(),
                label: "CPU".into(),
                unit: "%".into(),
                promql: "cpu_q".into(),
                warn_at: Some(80.0),
                crit_at: Some(95.0),
            },
            MetricSpec {
                id: "mem".into(),
                label: "Memory".into(),
                unit: "%".into(),
                promql: "mem_q".into(),
                warn_at: None,
                crit_at: None,
            },
        ],
        panels: vec![
            PanelConfig {
                id: "hub-main".into(),
                allowed_commands: vec!["todo.check".into()],
            },
            // Allowlist empty: the checklist's command is rejected, so the view is invalid.
            PanelConfig {
                id: "locked".into(),
                allowed_commands: vec![],
            },
        ],
    };

    let metrics = Arc::new(FakeMetrics {
        values: HashMap::from([("cpu_q".to_string(), 42.0), ("mem_q".to_string(), 71.5)]),
        fail: Mutex::new(false),
    });
    let todo = Arc::new(FakeTodo {
        items: Mutex::new(vec![
            TodoItem {
                id: "todo-0".into(),
                label: "Replace UPS battery".into(),
                checked: false,
            },
            TodoItem {
                id: "todo-1".into(),
                label: "Rotate API tokens".into(),
                checked: true,
            },
        ]),
    });

    let state = Arc::new(AppState::new(
        config,
        metrics.clone() as Arc<dyn MetricSource>,
        todo.clone() as Arc<dyn TodoProvider>,
    ));
    Harness {
        app: http::router(state),
        metrics,
        todo,
    }
}

async fn get_view(
    app: &Router,
    panel: &str,
    if_none_match: Option<&str>,
) -> axum::response::Response {
    let mut req = Request::builder().uri(format!("/v1/panels/{panel}/view"));
    if let Some(tag) = if_none_match {
        req = req.header(header::IF_NONE_MATCH, tag);
    }
    app.clone()
        .oneshot(req.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

async fn post_command(app: &Router, panel: Option<&str>, body: &str) -> axum::response::Response {
    let mut req = Request::builder()
        .method("POST")
        .uri("/v1/commands")
        .header(header::CONTENT_TYPE, "application/json");
    if let Some(p) = panel {
        req = req.header("x-panel-id", p);
    }
    app.clone()
        .oneshot(req.body(Body::from(body.to_owned())).unwrap())
        .await
        .unwrap()
}

async fn body_bytes(resp: axum::response::Response) -> Vec<u8> {
    axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap()
        .to_vec()
}

#[tokio::test]
async fn serves_a_valid_view_with_etag() {
    let h = harness();
    let resp = get_view(&h.app, "hub-main", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let etag = resp
        .headers()
        .get(header::ETAG)
        .expect("etag header")
        .to_str()
        .unwrap()
        .to_owned();
    assert!(etag.starts_with('"') && etag.ends_with('"'));

    let view: View = serde_json::from_slice(&body_bytes(resp).await).unwrap();
    validate(&view, ALLOWED).expect("served view validates");
    assert_eq!(view.panel, "hub-main");
}

#[tokio::test]
async fn unchanged_view_returns_304() {
    let h = harness();
    let first = get_view(&h.app, "hub-main", None).await;
    let etag = first
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    let second = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        second
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap(),
        etag
    );
}

#[tokio::test]
async fn changed_todo_changes_etag() {
    let h = harness();
    let first = get_view(&h.app, "hub-main", None).await;
    let etag = first
        .headers()
        .get(header::ETAG)
        .unwrap()
        .to_str()
        .unwrap()
        .to_owned();

    h.todo.set_done("todo-0", true).await.unwrap();
    let second = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_ne!(
        second
            .headers()
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap(),
        etag
    );
}

#[tokio::test]
async fn unknown_panel_is_not_found() {
    let h = harness();
    let resp = get_view(&h.app, "nope", None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn checking_a_todo_updates_the_list() {
    let h = harness();
    let body = r#"{"request_id":"r1","command_id":"todo.check","args":{"item_id":"todo-0","checked":true}}"#;
    let resp = post_command(&h.app, Some("hub-main"), body).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(h.todo.items.lock().unwrap()[0].checked);
}

#[tokio::test]
async fn command_outside_allowlist_is_forbidden() {
    let h = harness();
    let body = r#"{"request_id":"r2","command_id":"ha.door.unlock","args":{}}"#;
    let resp = post_command(&h.app, Some("hub-main"), body).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn command_without_panel_identity_is_unauthorized() {
    let h = harness();
    let body = r#"{"request_id":"r3","command_id":"todo.check","args":{"item_id":"todo-0","checked":true}}"#;
    let resp = post_command(&h.app, None, body).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn failed_metric_query_serves_last_good_value_marked_stale() {
    let h = harness();
    let first = get_view(&h.app, "hub-main", None).await;
    assert_eq!(first.status(), StatusCode::OK);

    *h.metrics.fail.lock().unwrap() = true;
    let resp = get_view(&h.app, "hub-main", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let text = String::from_utf8(body_bytes(resp).await).unwrap();
    assert!(
        text.contains("42 (stale)"),
        "expected stale marker in {text}"
    );
}

#[tokio::test]
async fn invalid_view_without_previous_render_is_unavailable() {
    let h = harness();
    // "locked" has an empty allowlist, so its checklist fails validation.
    let resp = get_view(&h.app, "locked", None).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}
