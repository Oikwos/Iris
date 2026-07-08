use async_graphql::{Context, Object, Result, SimpleObject, InputObject};
use iris_core::funnel::{compute_funnel, compute_retention};
use iris_core::CaptureRequest;

use crate::storage::Storage;

#[derive(SimpleObject)]
pub struct EventGql {
    pub id: String,
    pub distinct_id: String,
    pub session_id: Option<String>,
    pub event: String,
    pub properties: String,
    pub timestamp: String,
}

#[derive(SimpleObject)]
pub struct EventCount {
    pub event: String,
    pub count: i64,
}

#[derive(SimpleObject)]
pub struct FunnelStepGql {
    pub event: String,
    pub count: i64,
    pub conversion_rate: f64,
}

#[derive(SimpleObject)]
pub struct RetentionPoint {
    pub day: i64,
    pub rate: f64,
}

#[derive(SimpleObject)]
pub struct ReplayChunkGql {
    pub seq: i64,
    pub data: String,
    pub timestamp: String,
}

#[derive(InputObject)]
pub struct CaptureInput {
    pub project_id: String,
    pub distinct_id: String,
    pub session_id: Option<String>,
    pub event: String,
    pub properties: Option<String>,
}

pub struct QueryRoot;

#[Object]
impl QueryRoot {
    async fn events(&self, ctx: &Context<'_>, project_id: String, limit: Option<i64>) -> Result<Vec<EventGql>> {
        let storage = ctx.data::<Storage>()?;
        let events = storage.recent_events(&project_id, limit.unwrap_or(100)).await?;
        Ok(events
            .into_iter()
            .map(|e| EventGql {
                id: e.id.to_string(),
                distinct_id: e.distinct_id,
                session_id: e.session_id,
                event: e.event,
                properties: e.properties.to_string(),
                timestamp: e.timestamp.to_rfc3339(),
            })
            .collect())
    }

    async fn event_counts(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<EventCount>> {
        let storage = ctx.data::<Storage>()?;
        let counts = storage.event_counts_by_name(&project_id).await?;
        Ok(counts.into_iter().map(|(event, count)| EventCount { event, count }).collect())
    }

    async fn sessions(&self, ctx: &Context<'_>, project_id: String, limit: Option<i64>) -> Result<Vec<String>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.distinct_session_ids(&project_id, limit.unwrap_or(50)).await?)
    }

    async fn replay(&self, ctx: &Context<'_>, project_id: String, session_id: String) -> Result<Vec<ReplayChunkGql>> {
        let storage = ctx.data::<Storage>()?;
        let chunks = storage.replay_chunks(&project_id, &session_id).await?;
        Ok(chunks
            .into_iter()
            .map(|c| ReplayChunkGql { seq: c.seq, data: c.data.to_string(), timestamp: c.timestamp.to_rfc3339() })
            .collect())
    }

    async fn funnel(&self, ctx: &Context<'_>, project_id: String, steps: Vec<String>) -> Result<Vec<FunnelStepGql>> {
        let storage = ctx.data::<Storage>()?;
        let rows = storage.events_for_funnel(&project_id).await?;
        let result = compute_funnel(&rows, &steps);
        Ok(result
            .into_iter()
            .map(|s| FunnelStepGql { event: s.event, count: s.count as i64, conversion_rate: s.conversion_rate })
            .collect())
    }

    async fn retention(&self, ctx: &Context<'_>, project_id: String, max_days: Option<i64>) -> Result<Vec<RetentionPoint>> {
        let storage = ctx.data::<Storage>()?;
        let rows = storage.events_for_funnel(&project_id).await?;
        let result = compute_retention(&rows, max_days.unwrap_or(7));
        Ok(result.into_iter().map(|(day, rate)| RetentionPoint { day, rate }).collect())
    }
}

pub struct MutationRoot;

#[Object]
impl MutationRoot {
    async fn capture(&self, ctx: &Context<'_>, input: CaptureInput) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        let properties = input
            .properties
            .as_deref()
            .and_then(|p| serde_json::from_str(p).ok())
            .unwrap_or(serde_json::Value::Null);
        let req = CaptureRequest {
            project_id: input.project_id,
            distinct_id: input.distinct_id,
            session_id: input.session_id,
            event: input.event,
            properties,
            timestamp: None,
        };
        storage.insert_event(&req, None, None).await?;
        Ok(true)
    }
}

pub type IrisSchema = async_graphql::Schema<QueryRoot, MutationRoot, async_graphql::EmptySubscription>;
