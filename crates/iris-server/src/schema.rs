use async_graphql::{Context, Object, Result, SimpleObject, InputObject};
use axum::http::HeaderMap;
use iris_core::experiments::{self, Variant};
use iris_core::flags::{self, FeatureFlag};
use iris_core::funnel::{compute_funnel, compute_retention};
use iris_core::origin::is_origin_allowed;
use iris_core::stats;
use iris_core::{CaptureRequest, Cohort, Destination, Experiment, GeoInfo, Group};
use uuid::Uuid;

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

#[derive(SimpleObject)]
pub struct CohortGql {
    pub id: String,
    pub name: String,
    pub member_count: i64,
}

#[derive(async_graphql::InputObject)]
pub struct VariantInput {
    pub name: String,
    pub weight: f64,
}

#[derive(SimpleObject)]
pub struct VariantResultGql {
    pub variant: String,
    pub exposed: i64,
    pub converted: i64,
    pub conversion_rate: f64,
}

#[derive(SimpleObject)]
pub struct ExperimentResultGql {
    pub variants: Vec<VariantResultGql>,
    pub p_values: Vec<f64>,
    pub significant: Vec<bool>,
}

#[derive(SimpleObject)]
pub struct DestinationGql {
    pub id: String,
    pub url: String,
    pub event_filter: Option<String>,
}

#[derive(SimpleObject)]
pub struct GeoLocationGql {
    pub country_code: Option<String>,
    pub country_name: Option<String>,
    pub city: Option<String>,
    pub region: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
}

#[derive(SimpleObject)]
pub struct CountryCountGql {
    pub country_code: Option<String>,
    pub country_name: Option<String>,
    pub count: i64,
}

#[derive(SimpleObject)]
pub struct ProjectGql {
    pub id: String,
    pub name: String,
    pub allowed_origins: Vec<String>,
}

/// Pulls Origin/Referer out of the request headers stashed in GraphQL context data (see
/// `graphql_handler` in main.rs) and rejects if `project_id` has registered origins that
/// don't match — the same check the REST ingestion routes apply.
fn check_origin(ctx: &Context<'_>, allowed: &[String]) -> Result<()> {
    let headers = ctx.data::<HeaderMap>().ok();
    let origin = headers.and_then(|h| h.get("origin")).and_then(|v| v.to_str().ok());
    let referer = headers.and_then(|h| h.get("referer")).and_then(|v| v.to_str().ok());
    if is_origin_allowed(allowed, origin, referer) {
        Ok(())
    } else {
        Err(async_graphql::Error::new("origin not allowed for this project"))
    }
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

    async fn cohorts(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<CohortGql>> {
        let storage = ctx.data::<Storage>()?;
        let cohorts = storage.list_cohorts(&project_id).await?;
        let mut out = Vec::new();
        for c in cohorts {
            let members = storage.cohort_members(&c).await?;
            out.push(CohortGql { id: c.id.to_string(), name: c.name, member_count: members.len() as i64 });
        }
        Ok(out)
    }

    async fn experiment_variant(&self, ctx: &Context<'_>, project_id: String, key: String, distinct_id: String) -> Result<Option<String>> {
        let storage = ctx.data::<Storage>()?;
        let exp = storage.get_experiment(&project_id, &key).await?;
        Ok(exp.and_then(|e| experiments::assign_variant(&e.key, &distinct_id, &e.variants)))
    }

    async fn experiments(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<String>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.list_experiments(&project_id).await?.into_iter().map(|e| e.key).collect())
    }

    async fn experiment_results(&self, ctx: &Context<'_>, project_id: String, key: String) -> Result<ExperimentResultGql> {
        let storage = ctx.data::<Storage>()?;
        let exp = storage.get_experiment(&project_id, &key).await?
            .ok_or_else(|| async_graphql::Error::new("experiment not found"))?;
        let counts = storage.experiment_counts(&project_id, &key, &exp.goal_event).await?;
        let triples: Vec<(String, u64, u64)> = counts.into_iter()
            .map(|(v, exposed, converted)| (v, exposed.max(0) as u64, converted.max(0) as u64))
            .collect();
        let result = stats::analyze(&triples);
        Ok(ExperimentResultGql {
            variants: result.variants.into_iter().map(|v| VariantResultGql {
                variant: v.variant, exposed: v.exposed as i64, converted: v.converted as i64, conversion_rate: v.conversion_rate,
            }).collect(),
            p_values: result.p_values,
            significant: result.significant,
        })
    }

    async fn destinations(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<DestinationGql>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.list_destinations(&project_id).await?.into_iter()
            .map(|d| DestinationGql { id: d.id.to_string(), url: d.url, event_filter: d.event_filter })
            .collect())
    }

    async fn export_events_csv(&self, ctx: &Context<'_>, project_id: String, limit: Option<i64>) -> Result<String> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.export_events_csv(&project_id, limit.unwrap_or(1000)).await?)
    }

    async fn session_geo(&self, ctx: &Context<'_>, project_id: String, session_id: String) -> Result<Option<GeoLocationGql>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.session_geo(&project_id, &session_id).await?.map(|g| GeoLocationGql {
            country_code: g.country_code,
            country_name: g.country_name,
            city: g.city,
            region: g.region,
            latitude: g.latitude,
            longitude: g.longitude,
        }))
    }

    async fn sessions_by_country(&self, ctx: &Context<'_>, project_id: String) -> Result<Vec<CountryCountGql>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage
            .sessions_by_country(&project_id)
            .await?
            .into_iter()
            .map(|(country_code, country_name, count)| CountryCountGql { country_code, country_name, count })
            .collect())
    }

    async fn project(&self, ctx: &Context<'_>, id: String) -> Result<Option<ProjectGql>> {
        let storage = ctx.data::<Storage>()?;
        Ok(storage.get_project(&id).await?.map(|p| ProjectGql { id: p.id, name: p.name, allowed_origins: p.allowed_origins }))
    }
}

pub struct MutationRoot;

#[Object]
impl MutationRoot {
    async fn capture(&self, ctx: &Context<'_>, input: CaptureInput) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        check_origin(ctx, &storage.allowed_origins(&input.project_id).await?)?;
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
        storage.insert_event(&req, None, None, GeoInfo::default()).await?;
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

    async fn create_cohort(&self, ctx: &Context<'_>, project_id: String, name: String, event: String, property_key: String, property_value: String) -> Result<String> {
        let storage = ctx.data::<Storage>()?;
        let cohort = Cohort { id: Uuid::new_v4(), project_id, name, event, property_key, property_value };
        storage.create_cohort(&cohort).await?;
        Ok(cohort.id.to_string())
    }

    async fn upsert_experiment(&self, ctx: &Context<'_>, project_id: String, key: String, variants: Vec<VariantInput>, goal_event: String) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        let exp = Experiment {
            project_id, key,
            variants: variants.into_iter().map(|v| Variant { name: v.name, weight: v.weight }).collect(),
            goal_event,
        };
        storage.upsert_experiment(&exp).await?;
        Ok(true)
    }

    async fn create_destination(&self, ctx: &Context<'_>, project_id: String, url: String, event_filter: Option<String>) -> Result<String> {
        let storage = ctx.data::<Storage>()?;
        let dest = Destination { id: Uuid::new_v4(), project_id, url, event_filter };
        storage.create_destination(&dest).await?;
        Ok(dest.id.to_string())
    }

    async fn set_person_properties(&self, ctx: &Context<'_>, project_id: String, distinct_id: String, properties: String) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        let props: serde_json::Value = serde_json::from_str(&properties).unwrap_or(serde_json::json!({}));
        storage.set_person_properties(&project_id, &distinct_id, &props).await?;
        Ok(true)
    }

    /// Registers the browser origins allowed to send events for `project_id`. Leaving
    /// `allowed_origins` empty leaves the project open to any Origin/Referer (or none) — the
    /// same as never calling this mutation at all.
    async fn upsert_project(&self, ctx: &Context<'_>, id: String, name: String, allowed_origins: Vec<String>) -> Result<bool> {
        let storage = ctx.data::<Storage>()?;
        storage.upsert_project(&id, &name, &allowed_origins).await?;
        Ok(true)
    }
}

pub type IrisSchema = async_graphql::Schema<QueryRoot, MutationRoot, async_graphql::EmptySubscription>;
