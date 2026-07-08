use async_graphql::{Context, Object, Result, SimpleObject, InputObject};
use iris_core::flags::{self, FeatureFlag};
use iris_core::funnel::{compute_funnel, compute_retention};
use iris_core::{CaptureRequest, Group};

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

#[derive(SimpleObject)]
pub struct FeatureFlagGql {
    pub key: String,
    pub active: bool,
    pub rollout_percentage: f64,
}

#[derive(SimpleObject)]
pub struct GroupGql {
    pub group_key: String,
    pub properties: String,
}

#[derive(SimpleObject)]
pub struct SurveyGql {
    pub id: String,
    pub name: String,
    pub question: String,
}

#[derive(SimpleObject)]
pub struct ErrorGroupGql {
    pub message: String,
    pub count: i64,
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

    async fn feature_flags(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<FeatureFlagGql>> {
        let storage = ctx.data::<Storage>()?;
        let flags = storage.list_flags(&project_id).await?;
        Ok(flags.into_iter().map(|f| FeatureFlagGql { key: f.key, active: f.active, rollout_percentage: f.rollout_percentage }).collect())
    }

    async fn is_feature_enabled(&self, ctx: &Context<'_>, project_id: String, key: String, distinct_id: String) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        let flags = storage.list_flags(&project_id).await?;
        Ok(flags.iter().find(|f| f.key == key).map(|f| flags::is_enabled(f, &distinct_id)).unwrap_or(false))
    }

    async fn groups(&self, ctx: &Context<'_>, project_id: String, group_type: String) -> Result<Vec<GroupGql>> {
        let storage = ctx.data::<Storage>()?;
        let groups = storage.list_groups(&project_id, &group_type).await?;
        Ok(groups.into_iter().map(|g| GroupGql { group_key: g.group_key, properties: g.properties.to_string() }).collect())
    }

    async fn surveys(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<SurveyGql>> {
        let storage = ctx.data::<Storage>()?;
        let surveys = storage.active_surveys(&project_id).await?;
        Ok(surveys.into_iter().map(|s| SurveyGql { id: s.id.to_string(), name: s.name, question: s.question }).collect())
    }

    async fn errors(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<ErrorGroupGql>> {
        let storage = ctx.data::<Storage>()?;
        let groups = storage.error_groups(&project_id).await?;
        Ok(groups.into_iter().map(|(message, count)| ErrorGroupGql { message: message.unwrap_or_else(|| "unknown".into()), count }).collect())
    }

    async fn run_query(&self, ctx: &Context<'_>, project_id: String, sql: String) -> Result<String> {
        let storage = ctx.data::<Storage>()?;
        let rows = storage.run_readonly_query(&project_id, &sql).await?;
        Ok(serde_json::to_string(&rows)?)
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

    async fn upsert_feature_flag(&self, ctx: &Context<'_>, project_id: String, key: String, active: bool, rollout_percentage: f64) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        storage.upsert_flag(&FeatureFlag { key, project_id, active, rollout_percentage }).await?;
        Ok(true)
    }

    async fn group_identify(&self, ctx: &Context<'_>, project_id: String, group_type: String, group_key: String, properties: Option<String>) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        let properties = properties.as_deref().and_then(|p| serde_json::from_str(p).ok()).unwrap_or(serde_json::json!({}));
        storage.upsert_group(&Group { project_id, group_type, group_key, properties }).await?;
        Ok(true)
    }

    async fn create_survey(&self, ctx: &Context<'_>, project_id: String, name: String, question: String) -> Result<String> {
        let storage = ctx.data::<Storage>()?;
        let survey = storage.create_survey(&project_id, &name, &question).await?;
        Ok(survey.id.to_string())
    }
}

pub type IrisSchema = async_graphql::Schema<QueryRoot, MutationRoot, async_graphql::EmptySubscription>;
