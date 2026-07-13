use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// A single tracked event (pageview, autocapture click, custom event, $identify, etc).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub id: Uuid,
    pub project_id: String,
    pub distinct_id: String,
    pub session_id: Option<String>,
    pub event: String,
    pub properties: serde_json::Value,
    pub timestamp: DateTime<Utc>,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

/// Incoming capture payload from the SDK, before enrichment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CaptureRequest {
    pub project_id: String,
    pub distinct_id: String,
    pub session_id: Option<String>,
    pub event: String,
    #[serde(default)]
    pub properties: serde_json::Value,
    pub timestamp: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchCaptureRequest {
    pub batch: Vec<CaptureRequest>,
}

/// A recorded session-replay chunk (rrweb-style incremental snapshot events).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayChunk {
    pub id: Uuid,
    pub project_id: String,
    pub session_id: String,
    pub distinct_id: String,
    pub seq: i64,
    pub data: serde_json::Value,
    pub timestamp: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Person {
    pub distinct_id: String,
    pub project_id: String,
    pub properties: serde_json::Value,
    pub first_seen: DateTime<Utc>,
    pub last_seen: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    pub project_id: String,
    pub group_type: String,
    pub group_key: String,
    pub properties: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cohort {
    pub id: Uuid,
    pub project_id: String,
    pub name: String,
    pub event: String,
    pub property_key: String,
    pub property_value: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Experiment {
    pub key: String,
    pub project_id: String,
    pub variants: Vec<crate::experiments::Variant>,
    pub goal_event: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Destination {
    pub id: Uuid,
    pub project_id: String,
    pub url: String,
    pub event_filter: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Survey {
    pub id: Uuid,
    pub project_id: String,
    pub name: String,
    pub question: String,
    pub active: bool,
}

/// A registered project. `allowed_origins` is empty until an admin configures it — see
/// `iris_core::origin::is_origin_allowed` for how it gates the ingestion endpoints.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub allowed_origins: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DeviceInfo {
    pub browser: Option<String>,
    pub browser_version: Option<String>,
    pub os: Option<String>,
    pub os_version: Option<String>,
    pub device_type: Option<String>,
}

/// IP-derived location, resolved once per session (see `geo::GeoLookup`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct GeoInfo {
    pub country_code: Option<String>,
    pub country_name: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}
