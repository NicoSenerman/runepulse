use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream::{self, Stream};
use pulse_protocol::{
    FileInspectResponse, FocusRequest, FocusResponse, HealthResponse, SnapshotResponse,
    StreamEvent, TreeResponse,
};
use serde::Deserialize;
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;

use crate::herdr::focus_terminal;
use crate::inspect::{inspect_file, inspect_tree};
use crate::state::{AppState, now_ms};

pub fn build_router(state: Arc<AppState>) -> Router {
    let protected = Router::new()
        .route("/snapshot", get(get_snapshot))
        .route("/events", get(get_events))
        .route("/file", get(get_file))
        .route("/tree", get(get_tree))
        .route("/focus", post(post_focus))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            auth_middleware,
        ));

    Router::new()
        .route("/health", get(get_health))
        .merge(protected)
        .with_state(state)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    if let Some(ref expected) = state.config.bearer_token {
        let auth = req
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "));
        if !auth.is_some_and(|got| ct_eq(got.as_bytes(), expected.as_bytes())) {
            return Err(StatusCode::UNAUTHORIZED);
        }
    }
    Ok(next.run(req).await)
}

async fn get_health(State(state): State<Arc<AppState>>) -> Json<HealthResponse> {
    Json(state.health().await)
}

async fn get_snapshot(State(state): State<Arc<AppState>>) -> Json<SnapshotResponse> {
    Json(state.snapshot().await)
}

async fn get_events(
    State(state): State<Arc<AppState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.subscribe_events();
    // Terminate stream on Lagged so client immediately reconnects and re-snapshots
    let live = BroadcastStream::new(rx)
        .take_while(|msg| msg.is_ok())
        .filter_map(|msg| match msg {
            Ok(ev) => serde_json::to_string(&ev)
                .ok()
                .map(|data| Ok(Event::default().data(data))),
            Err(_) => None,
        });

    let initial = StreamEvent::Heartbeat {
        server_time_ms: now_ms(),
        seq: state.current_seq(),
    };
    let head = stream::once(async move {
        let data = serde_json::to_string(&initial).unwrap_or_default();
        Ok(Event::default().data(data))
    });

    Sse::new(head.chain(live)).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("ping"),
    )
}

#[derive(Deserialize)]
struct FileQuery {
    path: String,
    #[serde(default)]
    diff: Option<String>,
}

async fn get_file(
    State(state): State<Arc<AppState>>,
    Query(q): Query<FileQuery>,
) -> Result<Json<FileInspectResponse>, StatusCode> {
    inspect_file(&state, &q.path, q.diff.as_deref())
        .await
        .map(Json)
}

#[derive(Deserialize)]
struct TreeQuery {
    path: String,
    #[serde(default = "default_depth")]
    depth: usize,
}

fn default_depth() -> usize {
    3
}

async fn get_tree(
    State(state): State<Arc<AppState>>,
    Query(q): Query<TreeQuery>,
) -> Result<Json<TreeResponse>, StatusCode> {
    inspect_tree(&state, &q.path, q.depth).await.map(Json)
}

async fn post_focus(Json(req): Json<FocusRequest>) -> Json<FocusResponse> {
    Json(focus_terminal(req).await)
}
