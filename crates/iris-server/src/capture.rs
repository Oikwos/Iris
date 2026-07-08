//! Lightweight REST ingestion path (sendBeacon target). Kept separate from GraphQL
//! so the hot path (thousands of events/sec) skips GraphQL parsing overhead.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use iris_core::{BatchCaptureRequest, CaptureRequest};
use serde_json::json;

use crate::AppState;

fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
}

pub async fn capture_one(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CaptureRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(String::from);
    match state.storage.insert_event(&req, client_ip(&headers), ua).await {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "ok"}))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))),
    }
}

pub async fn capture_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BatchCaptureRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(String::from);
    let ip = client_ip(&headers);
    let mut count = 0;
    for item in &req.batch {
        if state.storage.insert_event(item, ip.clone(), ua.clone()).await.is_ok() {
            count += 1;
        }
    }
    (StatusCode::OK, Json(json!({"status": "ok", "accepted": count})))
}

#[derive(serde::Deserialize)]
pub struct ReplayIngest {
    pub project_id: String,
    pub session_id: String,
    pub distinct_id: String,
    pub seq: i64,
    pub data: serde_json::Value,
}

pub async fn capture_replay(
    State(state): State<AppState>,
    Json(req): Json<ReplayIngest>,
) -> (StatusCode, Json<serde_json::Value>) {
    match state
        .storage
        .insert_replay_chunk(&req.project_id, &req.session_id, &req.distinct_id, req.seq, &req.data)
        .await
    {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "ok"}))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))),
    }
}
