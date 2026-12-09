//! HTTP routes. Panel identity comes from the `X-Panel-Id` header as a
//! placeholder until mTLS lands; it is not authentication.

use std::sync::Arc;

use axum::{
    extract::{Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};

use crate::layout::TODO_COMMAND;
use crate::state::AppState;
use crate::view::Command;

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/v1/panels/:id/view", get(get_view))
        .route("/v1/commands", post(post_command))
        .with_state(state)
}

async fn get_view(
    State(state): State<Arc<AppState>>,
    Path(panel_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Some(panel) = state.config.panel(&panel_id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let rendered = match state.render(panel).await {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(panel = %panel_id, error = %e, "render failed");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };

    let etag = format!("\"{}\"", rendered.etag);
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v == etag);
    if unchanged {
        return (StatusCode::NOT_MODIFIED, [(header::ETAG, etag)]).into_response();
    }

    (
        [
            (header::ETAG, etag),
            (header::CONTENT_TYPE, "application/json".to_string()),
        ],
        rendered.body,
    )
        .into_response()
}

async fn post_command(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Json(cmd): Json<Command>,
) -> Response {
    let Some(panel_id) = headers.get("x-panel-id").and_then(|v| v.to_str().ok()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(panel) = state.config.panel(panel_id) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if !panel.allowed_commands.iter().any(|c| c == &cmd.command_id) {
        return StatusCode::FORBIDDEN.into_response();
    }

    match cmd.command_id.as_str() {
        TODO_COMMAND => {
            let Some(item_id) = cmd.args.get("item_id").and_then(|v| v.as_str()) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            let Some(checked) = cmd.args.get("checked").and_then(|v| v.as_bool()) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            match state.todo.set_done(item_id, checked).await {
                Ok(()) => StatusCode::NO_CONTENT.into_response(),
                Err(e) => {
                    tracing::warn!(item = %item_id, error = %e, "todo update failed");
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                }
            }
        }
        // Home Assistant commands come with the HA client.
        _ => StatusCode::NOT_IMPLEMENTED.into_response(),
    }
}
