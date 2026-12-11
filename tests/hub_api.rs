use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use axum::body::Body;
use axum::http::{header, Request, StatusCode};
use axum::Router;
use chrono::{DateTime, TimeZone, Utc};
use panel_hub::config::{
    CellConfig, ClockConfig, Config, LayoutConfig, MetricSpec, PanelConfig, ToggleSpec, Widget,
};
use panel_hub::ha::HomeAssistant;
use panel_hub::http;
use panel_hub::prometheus::MetricSource;
use panel_hub::state::AppState;
use panel_hub::time_source::TimeSource;
use panel_hub::todo::{TodoItem, TodoProvider};
use panel_hub::view::{validate, View};
use tower::ServiceExt;

const KITCHEN: &str = "ha.kitchen_light.toggle";
const PANEL_ALLOWED: &[&str] = &["todo.check", KITCHEN];

struct FakeMetrics {
    calls: AtomicUsize,
    /// Keyed by PromQL text.
    values: HashMap<String, f64>,
    fail: Mutex<bool>,
}

#[async_trait]
impl MetricSource for FakeMetrics {
    async fn instant(&self, promql: &str) -> anyhow::Result<Option<f64>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if *self.fail.lock().unwrap() {
            anyhow::bail!("prometheus unreachable");
        }
        Ok(self.values.get(promql).copied())
    }
}

struct FakeTodo {
    items: Mutex<Vec<TodoItem>>,
    fail: Mutex<bool>,
}

#[async_trait]
impl TodoProvider for FakeTodo {
    async fn list(&self) -> anyhow::Result<Vec<TodoItem>> {
        if *self.fail.lock().unwrap() {
            anyhow::bail!("todo file unreadable");
        }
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

struct FakeHa {
    states: Mutex<HashMap<String, String>>,
    calls: Mutex<Vec<(String, String, String)>>,
}

#[async_trait]
impl HomeAssistant for FakeHa {
    fn entity_state(&self, entity_id: &str) -> Option<String> {
        self.states.lock().unwrap().get(entity_id).cloned()
    }
    async fn call_service(
        &self,
        domain: &str,
        service: &str,
        entity_id: &str,
    ) -> anyhow::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((domain.into(), service.into(), entity_id.into()));
        Ok(())
    }
}

struct FixedTime {
    now: Mutex<DateTime<Utc>>,
}

impl TimeSource for FixedTime {
    fn now_utc(&self) -> DateTime<Utc> {
        *self.now.lock().unwrap()
    }
}

struct Harness {
    app: Router,
    state: Arc<AppState>,
    time: Arc<FixedTime>,
    metrics: Arc<FakeMetrics>,
    todo: Arc<FakeTodo>,
    ha: Arc<FakeHa>,
}

fn test_layouts() -> Vec<LayoutConfig> {
    let cell = |widget, x, y, width, height, commands: &[&str]| CellConfig {
        widget,
        x,
        y,
        width,
        height,
        commands: commands.iter().map(|c| c.to_string()).collect(),
    };
    vec![
        LayoutConfig {
            id: "main".into(),
            rows: 6,
            columns: 12,
            gap: 8,
            background_color: None,
            background_image: None,
            cells: vec![
                cell(Widget::Clock, 0, 0, 4, 2, &[]),
                cell(Widget::Homelab, 0, 2, 4, 4, &[]),
                cell(Widget::Todo, 4, 0, 4, 6, &[]),
                cell(Widget::Toggles, 8, 0, 4, 3, &[KITCHEN]),
            ],
        },
        LayoutConfig {
            id: "clock-only".into(),
            rows: 1,
            columns: 1,
            gap: 0,
            background_color: None,
            background_image: None,
            cells: vec![cell(Widget::Clock, 0, 0, 1, 1, &[])],
        },
    ]
}

async fn harness() -> Harness {
    let config = Config {
        listen: "unused".into(),
        prometheus_url: "unused".into(),
        todo_path: PathBuf::new(),
        refresh_secs: 15,
        clock: Some(ClockConfig {
            timezone: "America/Los_Angeles".into(),
            show_seconds: true,
        }),
        ha_url: None,
        ha_token_env: None,
        assets: Vec::new(),
        layouts: test_layouts(),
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
        toggles: vec![ToggleSpec {
            command_id: KITCHEN.into(),
            label: "Kitchen ceiling".into(),
            entity_id: "light.kitchen_ceiling".into(),
        }],
        panels: vec![
            PanelConfig {
                id: "hub-main".into(),
                layout: "main".into(),
            },
            // A layout with no todo or toggle widgets: it has no command access.
            PanelConfig {
                id: "locked".into(),
                layout: "clock-only".into(),
            },
        ],
    };

    let metrics = Arc::new(FakeMetrics {
        values: HashMap::from([("cpu_q".to_string(), 42.0), ("mem_q".to_string(), 71.5)]),
        fail: Mutex::new(false),
        calls: AtomicUsize::new(0),
    });
    let todo = Arc::new(FakeTodo {
        fail: Mutex::new(false),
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
    let ha = Arc::new(FakeHa {
        states: Mutex::new(HashMap::from([(
            "light.kitchen_ceiling".to_string(),
            "on".to_string(),
        )])),
        calls: Mutex::new(Vec::new()),
    });

    // 22:05:33 UTC is 14:05:33 in Los Angeles on Wednesday 9 December 2026.
    let time = Arc::new(FixedTime {
        now: Mutex::new(Utc.with_ymd_and_hms(2026, 12, 9, 22, 5, 33).unwrap()),
    });
    let state = Arc::new(AppState::new(
        config,
        metrics.clone() as Arc<dyn MetricSource>,
        todo.clone() as Arc<dyn TodoProvider>,
        ha.clone() as Arc<dyn HomeAssistant>,
        time.clone() as Arc<dyn TimeSource>,
    ));
    state.refresh_metrics().await;
    Harness {
        app: http::router(state.clone()),
        state,
        time,
        metrics,
        todo,
        ha,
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

async fn body_text(resp: axum::response::Response) -> String {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

fn etag_of(resp: &axum::response::Response) -> String {
    resp.headers()
        .get(header::ETAG)
        .expect("etag header")
        .to_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn serves_a_valid_view_with_etag() {
    let h = harness().await;
    let resp = get_view(&h.app, "hub-main", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let etag = etag_of(&resp);
    assert!(etag.starts_with('"') && etag.ends_with('"'));

    let view: View = serde_json::from_str(&body_text(resp).await).unwrap();
    validate(&view, PANEL_ALLOWED, &[]).expect("served view validates");
    assert_eq!(view.panel, "hub-main");
}

#[tokio::test]
async fn toggle_reflects_ha_state() {
    let h = harness().await;
    let text = body_text(get_view(&h.app, "hub-main", None).await).await;
    assert!(
        text.contains("\"state\":\"on\""),
        "toggle should be on: {text}"
    );
    assert!(text.contains(KITCHEN));
}

#[tokio::test]
async fn unchanged_view_returns_304() {
    let h = harness().await;
    let first = get_view(&h.app, "hub-main", None).await;
    let etag = etag_of(&first);

    let second = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(second.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(etag_of(&second), etag);
}

#[tokio::test]
async fn changed_todo_changes_etag() {
    let h = harness().await;
    let first = get_view(&h.app, "hub-main", None).await;
    let etag = etag_of(&first);

    h.todo.set_done("todo-0", true).await.unwrap();
    let second = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert_ne!(etag_of(&second), etag);
}

#[tokio::test]
async fn changed_ha_state_changes_etag() {
    let h = harness().await;
    let first = get_view(&h.app, "hub-main", None).await;
    let etag = etag_of(&first);

    h.ha.states
        .lock()
        .unwrap()
        .insert("light.kitchen_ceiling".into(), "off".into());
    let second = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(second.status(), StatusCode::OK);
    assert!(body_text(second).await.contains("\"state\":\"off\""));
}

#[tokio::test]
async fn unknown_panel_is_not_found() {
    let h = harness().await;
    let resp = get_view(&h.app, "nope", None).await;
    assert_eq!(resp.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn checking_a_todo_updates_the_list() {
    let h = harness().await;
    let body = r#"{"request_id":"r1","command_id":"todo.check","args":{"item_id":"todo-0","checked":true}}"#;
    let resp = post_command(&h.app, Some("hub-main"), body).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    assert!(h.todo.items.lock().unwrap()[0].checked);
}

#[tokio::test]
async fn toggle_command_calls_ha_toggle_service() {
    let h = harness().await;
    let body = format!(r#"{{"request_id":"r4","command_id":"{KITCHEN}","args":{{}}}}"#);
    let resp = post_command(&h.app, Some("hub-main"), &body).await;
    assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    let calls = h.ha.calls.lock().unwrap();
    assert_eq!(
        calls.as_slice(),
        [(
            "light".to_string(),
            "toggle".to_string(),
            "light.kitchen_ceiling".to_string()
        )]
    );
}

#[tokio::test]
async fn command_outside_allowlist_is_forbidden() {
    let h = harness().await;
    let body = r#"{"request_id":"r2","command_id":"ha.door.unlock","args":{}}"#;
    let resp = post_command(&h.app, Some("locked"), body).await;
    assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    assert!(h.ha.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn command_without_panel_identity_is_unauthorized() {
    let h = harness().await;
    let body = r#"{"request_id":"r3","command_id":"todo.check","args":{"item_id":"todo-0","checked":true}}"#;
    let resp = post_command(&h.app, None, body).await;
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn failed_metric_query_serves_last_good_value_marked_stale() {
    let h = harness().await;
    let first = get_view(&h.app, "hub-main", None).await;
    assert_eq!(first.status(), StatusCode::OK);

    *h.metrics.fail.lock().unwrap() = true;
    h.state.refresh_metrics().await;
    let resp = get_view(&h.app, "hub-main", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    assert!(
        text.contains("42 (stale)"),
        "expected stale marker in {text}"
    );
}

#[tokio::test]
async fn render_failure_without_previous_render_is_unavailable() {
    let h = harness().await;
    *h.todo.fail.lock().unwrap() = true;
    let resp = get_view(&h.app, "hub-main", None).await;
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn layout_without_todo_does_not_need_the_todo_file() {
    let h = harness().await;
    *h.todo.fail.lock().unwrap() = true;
    let resp = get_view(&h.app, "locked", None).await;
    assert_eq!(resp.status(), StatusCode::OK);
}

#[tokio::test]
async fn requests_do_not_query_prometheus() {
    let h = harness().await;
    let after_startup = h.metrics.calls.load(Ordering::SeqCst);
    assert_eq!(after_startup, 2, "one query per metric at startup");

    for _ in 0..3 {
        assert_eq!(
            get_view(&h.app, "hub-main", None).await.status(),
            StatusCode::OK
        );
    }
    assert_eq!(h.metrics.calls.load(Ordering::SeqCst), after_startup);
}

#[tokio::test]
async fn metrics_recover_after_a_failed_refresh() {
    let h = harness().await;
    *h.metrics.fail.lock().unwrap() = true;
    h.state.refresh_metrics().await;
    let stale = body_text(get_view(&h.app, "hub-main", None).await).await;
    assert!(stale.contains("(stale)"));

    *h.metrics.fail.lock().unwrap() = false;
    h.state.refresh_metrics().await;
    let fresh = body_text(get_view(&h.app, "hub-main", None).await).await;
    assert!(
        !fresh.contains("(stale)"),
        "marker should clear after a good refresh"
    );
    assert!(
        fresh.contains("\"value\":\"42\""),
        "fresh value expected in {fresh}"
    );
}

#[tokio::test]
async fn refresh_changes_etag_only_when_values_change() {
    let h = harness().await;
    let etag = etag_of(&get_view(&h.app, "hub-main", None).await);

    h.state.refresh_metrics().await;
    let same = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(
        same.status(),
        StatusCode::NOT_MODIFIED,
        "unchanged metrics keep the ETag"
    );
}

#[tokio::test]
async fn clock_shows_time_and_date_in_the_panel_zone() {
    let h = harness().await;
    let text = body_text(get_view(&h.app, "hub-main", None).await).await;
    assert!(text.contains("\"text\":\"14:05:33\""), "{text}");
    assert!(
        text.contains("\"text\":\"Wednesday, 9 December 2026\""),
        "{text}"
    );
}

#[tokio::test]
async fn clock_change_changes_the_etag() {
    let h = harness().await;
    let etag = etag_of(&get_view(&h.app, "hub-main", None).await);

    *h.time.now.lock().unwrap() = Utc.with_ymd_and_hms(2026, 12, 9, 22, 5, 34).unwrap();
    let next = get_view(&h.app, "hub-main", Some(&etag)).await;
    assert_eq!(next.status(), StatusCode::OK, "a new second is a new view");
    assert!(body_text(next).await.contains("\"text\":\"14:05:34\""));
}

#[tokio::test]
async fn each_panel_gets_its_own_layout() {
    let h = harness().await;
    let main = body_text(get_view(&h.app, "hub-main", None).await).await;
    let locked = body_text(get_view(&h.app, "locked", None).await).await;
    assert!(main.contains("\"checklist\"") && main.contains("\"rooms\""));
    assert!(!locked.contains("\"checklist\"") && !locked.contains("\"rooms\""));
    assert!(
        locked.contains("\"clock\""),
        "clock-only layout still shows the clock"
    );
}
