//! Runs the real HA client against a mock Home Assistant WebSocket server.

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use panel_hub::ha::{HaClient, HomeAssistant};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::WebSocketStream;

type ServerWs = WebSocketStream<TcpStream>;

async fn recv(ws: &mut ServerWs) -> Value {
    loop {
        match ws
            .next()
            .await
            .expect("client closed")
            .expect("websocket error")
        {
            Message::Text(text) => return serde_json::from_str(&text).unwrap(),
            _ => continue,
        }
    }
}

async fn send(ws: &mut ServerWs, value: Value) {
    ws.send(Message::Text(value.to_string())).await.unwrap();
}

async fn wait_for(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition not met within 5s");
}

#[tokio::test]
async fn authenticates_syncs_states_follows_events_and_calls_services() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();

        send(
            &mut ws,
            json!({"type": "auth_required", "ha_version": "test"}),
        )
        .await;
        let auth = recv(&mut ws).await;
        assert_eq!(auth["type"], "auth");
        assert_eq!(auth["access_token"], "test-token");
        send(&mut ws, json!({"type": "auth_ok", "ha_version": "test"})).await;

        let states = recv(&mut ws).await;
        assert_eq!(states["type"], "get_states");
        send(
            &mut ws,
            json!({
                "id": states["id"], "type": "result", "success": true,
                "result": [
                    {"entity_id": "light.kitchen_ceiling", "state": "on"},
                    {"entity_id": "light.hall", "state": "on"}
                ]
            }),
        )
        .await;

        let sub = recv(&mut ws).await;
        assert_eq!(sub["type"], "subscribe_events");
        assert_eq!(sub["event_type"], "state_changed");
        send(
            &mut ws,
            json!({"id": sub["id"], "type": "result", "success": true, "result": null}),
        )
        .await;

        // A state change for the kitchen light only.
        send(
            &mut ws,
            json!({
                "id": sub["id"], "type": "event",
                "event": {
                    "event_type": "state_changed",
                    "data": {
                        "entity_id": "light.kitchen_ceiling",
                        "new_state": {"entity_id": "light.kitchen_ceiling", "state": "off"}
                    }
                }
            }),
        )
        .await;

        let call = recv(&mut ws).await;
        assert_eq!(call["type"], "call_service");
        assert_eq!(call["domain"], "light");
        assert_eq!(call["service"], "toggle");
        assert_eq!(call["target"]["entity_id"], "light.kitchen_ceiling");
        send(
            &mut ws,
            json!({"id": call["id"], "type": "result", "success": true, "result": null}),
        )
        .await;

        // Hold the socket until the client shuts down.
        let _ = ws.next().await;
    });

    let ha = HaClient::connect(format!("ws://{addr}/api/websocket"), "test-token".into());

    wait_for(|| ha.entity_state("light.kitchen_ceiling").as_deref() == Some("off")).await;
    assert_eq!(
        ha.entity_state("light.hall").as_deref(),
        Some("on"),
        "initial sync should load entities the event never touched"
    );

    ha.call_service("light", "toggle", "light.kitchen_ceiling")
        .await
        .expect("service call succeeds");

    drop(ha);
    server.await.unwrap();
}

#[tokio::test]
async fn rejected_token_is_reported_not_retried_forever() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        send(&mut ws, json!({"type": "auth_required"})).await;
        let _auth = recv(&mut ws).await;
        send(
            &mut ws,
            json!({"type": "auth_invalid", "message": "Invalid access token"}),
        )
        .await;
    });

    let ha = HaClient::connect(format!("ws://{addr}/api/websocket"), "bad".into());
    // The first session fails; the client waits before reconnecting, so the state stays empty.
    server.await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(ha.entity_state("light.anything"), None);
    let err = ha
        .call_service("light", "toggle", "light.anything")
        .await
        .unwrap_err();
    assert!(
        err.to_string().contains("not connected"),
        "unexpected error: {err}"
    );
}
