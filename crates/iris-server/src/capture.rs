//! Lightweight REST ingestion path (sendBeacon target). Kept separate from GraphQL
//! so the hot path (thousands of events/sec) skips GraphQL parsing overhead.

use axum::{
    extract::State,
    http::{HeaderMap, StatusCode},
    Json,
};
use iris_core::origin::is_origin_allowed;
use iris_core::{BatchCaptureRequest, CaptureRequest};
use serde_json::json;

use crate::AppState;

fn client_ip(headers: &HeaderMap) -> Option<String> {
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.split(',').next().unwrap_or(s).trim().to_string())
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Rejects the request if `project_id` has registered origins and this request's
/// Origin/Referer isn't one of them. See `iris_core::origin` for what this does and doesn't
/// protect against.
async fn check_origin(state: &AppState, headers: &HeaderMap, project_id: &str) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    // Une liste vide veut dire « projet ouvert » : une erreur de lecture ne doit pas être prise pour elle.
    let allowed = state.storage.allowed_origins(project_id).await.map_err(|e| {
        tracing::error!("lecture des origines autorisées impossible : {e}");
        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "project lookup failed"})))
    })?;
    if is_origin_allowed(&allowed, header_str(headers, "origin"), header_str(headers, "referer")) {
        Ok(())
    } else {
        Err((StatusCode::FORBIDDEN, Json(json!({"error": "origin not allowed for this project"}))))
    }
}

pub async fn capture_one(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CaptureRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Err(rejected) = check_origin(&state, &headers, &req.project_id).await {
        return rejected;
    }
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(String::from);
    let ip = client_ip(&headers);
    let geo = ip.as_deref().map(|ip| state.geo.lookup(ip)).unwrap_or_default();
    match state.storage.insert_event(&req, ip, ua, geo).await {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "ok"}))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))),
    }
}

pub async fn capture_batch(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<BatchCaptureRequest>,
) -> (StatusCode, Json<serde_json::Value>) {
    let mut project_ids: Vec<&str> = req.batch.iter().map(|e| e.project_id.as_str()).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    for project_id in project_ids {
        if let Err(rejected) = check_origin(&state, &headers, project_id).await {
            return rejected;
        }
    }
    let ua = headers.get("user-agent").and_then(|v| v.to_str().ok()).map(String::from);
    let ip = client_ip(&headers);
    let geo = ip.as_deref().map(|ip| state.geo.lookup(ip)).unwrap_or_default();
    match state.storage.insert_events_batch(&req.batch, ip, ua, geo).await {
        Ok(events) => (StatusCode::OK, Json(json!({"status": "ok", "accepted": events.len()}))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))),
    }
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
    headers: HeaderMap,
    Json(req): Json<ReplayIngest>,
) -> (StatusCode, Json<serde_json::Value>) {
    if let Err(rejected) = check_origin(&state, &headers, &req.project_id).await {
        return rejected;
    }
    match state
        .storage
        .insert_replay_chunk(&req.project_id, &req.session_id, &req.distinct_id, req.seq, &req.data)
        .await
    {
        Ok(_) => (StatusCode::OK, Json(json!({"status": "ok"}))),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": e.to_string()}))),
    }
}
