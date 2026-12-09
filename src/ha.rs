//! Home Assistant WebSocket client.
//!
//! One background task owns the connection. It authenticates, loads all states,
//! subscribes to `state_changed`, and applies events to a local cache. Renders
//! read the cache. Service calls go through a channel and wait for the reply.
//!
//! While disconnected the cache is cleared, so toggles show as unavailable
//! instead of a stale value.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context};
use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

type Cache = Arc<RwLock<HashMap<String, String>>>;
type Reply = oneshot::Sender<anyhow::Result<Value>>;
type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// A session that lasted at least this long resets the reconnect backoff.
const HEALTHY_SESSION: Duration = Duration::from_secs(60);

#[async_trait]
pub trait HomeAssistant: Send + Sync {
    /// Last known state string (for example "on"), or `None` if unknown or disconnected.
    fn entity_state(&self, entity_id: &str) -> Option<String>;

    /// Call `domain.service` on one entity and wait for Home Assistant to accept it.
    async fn call_service(
        &self,
        domain: &str,
        service: &str,
        entity_id: &str,
    ) -> anyhow::Result<()>;
}

/// Used when no Home Assistant is configured: nothing is known and calls fail.
pub struct NoHomeAssistant;

#[async_trait]
impl HomeAssistant for NoHomeAssistant {
    fn entity_state(&self, _entity_id: &str) -> Option<String> {
        None
    }

    async fn call_service(
        &self,
        _domain: &str,
        _service: &str,
        _entity_id: &str,
    ) -> anyhow::Result<()> {
        bail!("Home Assistant is not configured")
    }
}

struct Request {
    payload: Value,
    reply: Reply,
}

pub struct HaClient {
    cache: Cache,
    connected: Arc<AtomicBool>,
    tx: mpsc::Sender<Request>,
}

impl HaClient {
    /// Start the background connection task. Must be called inside a Tokio runtime.
    /// `url` is the WebSocket endpoint, for example `ws://ha.internal:8123/api/websocket`.
    pub fn connect(url: String, token: String) -> Arc<Self> {
        let cache: Cache = Arc::default();
        let connected = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::channel(32);
        tokio::spawn(run(url, token, cache.clone(), connected.clone(), rx));
        Arc::new(Self {
            cache,
            connected,
            tx,
        })
    }
}

#[async_trait]
impl HomeAssistant for HaClient {
    fn entity_state(&self, entity_id: &str) -> Option<String> {
        self.cache.read().unwrap().get(entity_id).cloned()
    }

    async fn call_service(
        &self,
        domain: &str,
        service: &str,
        entity_id: &str,
    ) -> anyhow::Result<()> {
        // Fail fast while disconnected. Queuing here would wait for a reconnect that may never come.
        if !self.connected.load(Ordering::Acquire) {
            bail!("Home Assistant is not connected");
        }
        let (reply, outcome) = oneshot::channel();
        let payload = json!({
            "type": "call_service",
            "domain": domain,
            "service": service,
            "target": { "entity_id": entity_id },
        });
        self.tx
            .send(Request { payload, reply })
            .await
            .map_err(|_| anyhow!("Home Assistant client has stopped"))?;
        outcome
            .await
            .map_err(|_| anyhow!("Home Assistant connection lost before the call finished"))??;
        Ok(())
    }
}

async fn run(
    url: String,
    token: String,
    cache: Cache,
    connected: Arc<AtomicBool>,
    mut rx: mpsc::Receiver<Request>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        let started = Instant::now();
        let outcome = session(&url, &token, &cache, &connected, &mut rx).await;
        connected.store(false, Ordering::Release);
        match outcome {
            Ok(()) => {
                tracing::info!("Home Assistant client stopped");
                return;
            }
            Err(e) => tracing::warn!(error = %e, "Home Assistant session ended"),
        }

        cache.write().unwrap().clear();
        if started.elapsed() >= HEALTHY_SESSION {
            backoff = Duration::from_secs(1);
        }
        tracing::info!(
            seconds = backoff.as_secs(),
            "reconnecting to Home Assistant"
        );
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(MAX_BACKOFF);
    }
}

/// One connection, from auth to loss. `Ok` means every client handle was dropped.
async fn session(
    url: &str,
    token: &str,
    cache: &Cache,
    connected: &AtomicBool,
    rx: &mut mpsc::Receiver<Request>,
) -> anyhow::Result<()> {
    let (mut ws, _) = tokio_tungstenite::connect_async(url)
        .await
        .context("connecting to Home Assistant")?;

    let hello = recv_json(&mut ws).await?;
    if hello["type"] != "auth_required" {
        bail!("expected auth_required, got {}", hello["type"]);
    }
    send_json(&mut ws, &json!({ "type": "auth", "access_token": token })).await?;
    match recv_json(&mut ws).await?["type"].as_str() {
        Some("auth_ok") => {}
        Some("auth_invalid") => bail!("Home Assistant rejected the access token"),
        other => bail!("unexpected reply to auth: {other:?}"),
    }
    tracing::info!("connected to Home Assistant");
    connected.store(true, Ordering::Release);

    let mut next_id: u64 = 1;
    let states_id = next_id;
    next_id += 1;
    let sub_id = next_id;
    next_id += 1;
    send_json(&mut ws, &json!({ "id": states_id, "type": "get_states" })).await?;
    send_json(
        &mut ws,
        &json!({ "id": sub_id, "type": "subscribe_events", "event_type": "state_changed" }),
    )
    .await?;

    let mut pending: HashMap<u64, Reply> = HashMap::new();
    loop {
        tokio::select! {
            incoming = ws.next() => {
                let msg = incoming.ok_or_else(|| anyhow!("connection closed"))??;
                let text = match msg {
                    Message::Text(text) => text,
                    Message::Close(_) => bail!("server closed the connection"),
                    _ => continue,
                };
                let value: Value = serde_json::from_str(&text).context("parsing message")?;
                match value["type"].as_str() {
                    Some("result") => {
                        let id = value["id"].as_u64().unwrap_or(0);
                        if id == states_id {
                            apply_states(cache, &value);
                        } else if id == sub_id {
                            if value["success"] != true {
                                bail!("subscribe_events failed: {}", value["error"]);
                            }
                        } else if let Some(reply) = pending.remove(&id) {
                            let outcome = if value["success"] == true {
                                Ok(value["result"].clone())
                            } else {
                                Err(anyhow!(
                                    "Home Assistant error: {}",
                                    value["error"]["message"].as_str().unwrap_or("unknown")
                                ))
                            };
                            let _ = reply.send(outcome);
                        }
                    }
                    Some("event") => apply_event(cache, &value),
                    _ => {}
                }
            }
            request = rx.recv() => {
                let Some(Request { mut payload, reply }) = request else {
                    return Ok(());
                };
                let id = next_id;
                next_id += 1;
                payload["id"] = json!(id);
                pending.insert(id, reply);
                send_json(&mut ws, &payload).await?;
            }
        }
    }
}

fn apply_states(cache: &Cache, result: &Value) {
    let mut map = cache.write().unwrap();
    map.clear();
    for state in result["result"].as_array().into_iter().flatten() {
        if let (Some(id), Some(value)) = (state["entity_id"].as_str(), state["state"].as_str()) {
            map.insert(id.to_owned(), value.to_owned());
        }
    }
}

fn apply_event(cache: &Cache, message: &Value) {
    let event = &message["event"];
    if event["event_type"] != "state_changed" {
        return;
    }
    let data = &event["data"];
    let Some(entity) = data["entity_id"].as_str() else {
        return;
    };
    let mut map = cache.write().unwrap();
    match data["new_state"]["state"].as_str() {
        Some(value) => {
            map.insert(entity.to_owned(), value.to_owned());
        }
        // A removed entity arrives with new_state = null.
        None => {
            map.remove(entity);
        }
    }
}

async fn recv_json(ws: &mut Ws) -> anyhow::Result<Value> {
    loop {
        let msg = ws
            .next()
            .await
            .ok_or_else(|| anyhow!("connection closed during handshake"))??;
        match msg {
            Message::Text(text) => return serde_json::from_str(&text).context("parsing message"),
            Message::Close(_) => bail!("server closed the connection during handshake"),
            _ => continue,
        }
    }
}

async fn send_json(ws: &mut Ws, value: &Value) -> anyhow::Result<()> {
    ws.send(Message::Text(value.to_string())).await?;
    Ok(())
}
