use anyhow::Result;
use chrono::{DateTime, Utc};
use iris_core::flags::FeatureFlag;
use iris_core::funnel::EventRow;
use iris_core::{CaptureRequest, Event, Group, ReplayChunk, Survey};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use uuid::Uuid;

#[derive(Clone)]
pub struct Storage {
    pub pool: SqlitePool,
}

impl Storage {
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = SqlitePoolOptions::new().max_connections(10).connect(url).await?;
        let s = Self { pool };
        s.migrate().await?;
        Ok(s)
    }

    async fn migrate(&self) -> Result<()> {
        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS events (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                distinct_id TEXT NOT NULL,
                session_id TEXT,
                event TEXT NOT NULL,
                properties TEXT NOT NULL,
                timestamp TEXT NOT NULL,
                ip TEXT,
                user_agent TEXT
            )"#,
        )
        .execute(&self.pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_project_time ON events(project_id, timestamp)")
            .execute(&self.pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_distinct ON events(project_id, distinct_id)")
            .execute(&self.pool).await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS replay_chunks (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                distinct_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                data TEXT NOT NULL,
                timestamp TEXT NOT NULL
            )"#,
        )
        .execute(&self.pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_replay_session ON replay_chunks(project_id, session_id, seq)")
            .execute(&self.pool).await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS persons (
                project_id TEXT NOT NULL,
                distinct_id TEXT NOT NULL,
                properties TEXT NOT NULL,
                first_seen TEXT NOT NULL,
                last_seen TEXT NOT NULL,
                PRIMARY KEY (project_id, distinct_id)
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS feature_flags (
                project_id TEXT NOT NULL,
                key TEXT NOT NULL,
                active INTEGER NOT NULL DEFAULT 1,
                rollout_percentage REAL NOT NULL DEFAULT 100.0,
                PRIMARY KEY (project_id, key)
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS groups (
                project_id TEXT NOT NULL,
                group_type TEXT NOT NULL,
                group_key TEXT NOT NULL,
                properties TEXT NOT NULL DEFAULT '{}',
                PRIMARY KEY (project_id, group_type, group_key)
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS surveys (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                name TEXT NOT NULL,
                question TEXT NOT NULL,
                active INTEGER NOT NULL DEFAULT 1
            )"#,
        )
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    // ---- Feature flags ----
    pub async fn upsert_flag(&self, flag: &FeatureFlag) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO feature_flags (project_id, key, active, rollout_percentage)
               VALUES (?, ?, ?, ?)
               ON CONFLICT(project_id, key) DO UPDATE SET active = excluded.active, rollout_percentage = excluded.rollout_percentage"#,
        )
        .bind(&flag.project_id)
        .bind(&flag.key)
        .bind(flag.active)
        .bind(flag.rollout_percentage)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_flags(&self, project_id: &str) -> Result<Vec<FeatureFlag>> {
        let rows = sqlx::query_as::<_, (String, String, bool, f64)>(
            "SELECT project_id, key, active, rollout_percentage FROM feature_flags WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(project_id, key, active, rollout_percentage)| FeatureFlag { key, project_id, active, rollout_percentage })
            .collect())
    }

    // ---- Groups ----
    pub async fn upsert_group(&self, g: &Group) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO groups (project_id, group_type, group_key, properties)
               VALUES (?, ?, ?, ?)
               ON CONFLICT(project_id, group_type, group_key) DO UPDATE SET properties = excluded.properties"#,
        )
        .bind(&g.project_id)
        .bind(&g.group_type)
        .bind(&g.group_key)
        .bind(g.properties.to_string())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn list_groups(&self, project_id: &str, group_type: &str) -> Result<Vec<Group>> {
        let rows = sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT project_id, group_type, group_key, properties FROM groups WHERE project_id = ? AND group_type = ?",
        )
        .bind(project_id)
        .bind(group_type)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(project_id, group_type, group_key, properties)| Group {
                project_id,
                group_type,
                group_key,
                properties: serde_json::from_str(&properties).unwrap_or(serde_json::Value::Null),
            })
            .collect())
    }

    // ---- Surveys ----
    pub async fn create_survey(&self, project_id: &str, name: &str, question: &str) -> Result<Survey> {
        let survey = Survey { id: Uuid::new_v4(), project_id: project_id.to_string(), name: name.to_string(), question: question.to_string(), active: true };
        sqlx::query("INSERT INTO surveys (id, project_id, name, question, active) VALUES (?, ?, ?, ?, 1)")
            .bind(survey.id.to_string())
            .bind(&survey.project_id)
            .bind(&survey.name)
            .bind(&survey.question)
            .execute(&self.pool)
            .await?;
        Ok(survey)
    }

    pub async fn active_surveys(&self, project_id: &str) -> Result<Vec<Survey>> {
        let rows = sqlx::query_as::<_, (String, String, String, String, bool)>(
            "SELECT id, project_id, name, question, active FROM surveys WHERE project_id = ? AND active = 1",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, project_id, name, question, active)| Survey {
                id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::new_v4()),
                project_id,
                name,
                question,
                active,
            })
            .collect())
    }

    // ---- Error tracking (errors are just $exception events, grouped by message) ----
    pub async fn error_groups(&self, project_id: &str) -> Result<Vec<(Option<String>, i64)>> {
        let rows = sqlx::query_as::<_, (Option<String>, i64)>(
            r#"SELECT json_extract(properties, '$.message') as message, COUNT(*) as c
               FROM events WHERE project_id = ? AND event = '$exception'
               GROUP BY message ORDER BY c DESC"#,
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    // ---- Raw read-only SQL (HogQL-lite): SELECT-only over the events table ----
    pub async fn run_readonly_query(&self, project_id: &str, sql: &str) -> Result<Vec<serde_json::Map<String, serde_json::Value>>> {
        let trimmed = sql.trim().to_lowercase();
        if !trimmed.starts_with("select") || trimmed.contains(';') {
            anyhow::bail!("only single SELECT statements are allowed");
        }
        for kw in ["insert", "update", "delete", "drop", "alter", "attach", "pragma", "into", "union"] {
            if trimmed.contains(kw) {
                anyhow::bail!("statement contains disallowed keyword: {kw}");
            }
        }
        // Only the `events` table may be referenced — block persons/groups/flags/replay/sqlite_master access.
        for forbidden in ["persons", "groups", "feature_flags", "surveys", "replay_chunks", "sqlite_"] {
            if trimmed.contains(forbidden) {
                anyhow::bail!("table not accessible from insights queries: {forbidden}");
            }
        }
        if !trimmed.contains("events") {
            anyhow::bail!("query must select from the events table");
        }
        // Hard-scope to the caller's project regardless of what filters the user wrote.
        let scoped = format!(
            "SELECT * FROM ({sql}) AS q WHERE project_id = ? LIMIT 500",
        );
        let rows = sqlx::query(&scoped).bind(project_id).fetch_all(&self.pool).await?;
        use sqlx::{Column, Row};
        let mut out = Vec::new();
        for row in rows {
            let mut map = serde_json::Map::new();
            for col in row.columns() {
                let name = col.name().to_string();
                let value: serde_json::Value = match row.try_get::<String, _>(col.ordinal()) {
                    Ok(v) => serde_json::Value::String(v),
                    Err(_) => match row.try_get::<i64, _>(col.ordinal()) {
                        Ok(v) => serde_json::Value::from(v),
                        Err(_) => match row.try_get::<f64, _>(col.ordinal()) {
                            Ok(v) => serde_json::Value::from(v),
                            Err(_) => serde_json::Value::Null,
                        },
                    },
                };
                map.insert(name, value);
            }
            out.push(map);
        }
        Ok(out)
    }

    pub async fn insert_event(&self, req: &CaptureRequest, ip: Option<String>, user_agent: Option<String>) -> Result<Event> {
        let ev = Event {
            id: Uuid::new_v4(),
            project_id: req.project_id.clone(),
            distinct_id: req.distinct_id.clone(),
            session_id: req.session_id.clone(),
            event: req.event.clone(),
            properties: req.properties.clone(),
            timestamp: req.timestamp.unwrap_or_else(Utc::now),
            ip,
            user_agent,
        };
        sqlx::query(
            "INSERT INTO events (id, project_id, distinct_id, session_id, event, properties, timestamp, ip, user_agent)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ev.id.to_string())
        .bind(&ev.project_id)
        .bind(&ev.distinct_id)
        .bind(&ev.session_id)
        .bind(&ev.event)
        .bind(ev.properties.to_string())
        .bind(ev.timestamp.to_rfc3339())
        .bind(&ev.ip)
        .bind(&ev.user_agent)
        .execute(&self.pool)
        .await?;

        self.upsert_person(&ev.project_id, &ev.distinct_id, ev.timestamp).await?;
        Ok(ev)
    }

    async fn upsert_person(&self, project_id: &str, distinct_id: &str, ts: DateTime<Utc>) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO persons (project_id, distinct_id, properties, first_seen, last_seen)
               VALUES (?, ?, '{}', ?, ?)
               ON CONFLICT(project_id, distinct_id) DO UPDATE SET last_seen = excluded.last_seen"#,
        )
        .bind(project_id)
        .bind(distinct_id)
        .bind(ts.to_rfc3339())
        .bind(ts.to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn recent_events(&self, project_id: &str, limit: i64) -> Result<Vec<Event>> {
        let rows = sqlx::query_as::<_, EventRowDb>(
            "SELECT id, project_id, distinct_id, session_id, event, properties, timestamp, ip, user_agent
             FROM events WHERE project_id = ? ORDER BY timestamp DESC LIMIT ?",
        )
        .bind(project_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub async fn events_for_funnel(&self, project_id: &str) -> Result<Vec<EventRow>> {
        let rows = sqlx::query_as::<_, (String, String, String)>(
            "SELECT distinct_id, event, timestamp FROM events WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(distinct_id, event, ts)| {
                DateTime::parse_from_rfc3339(&ts).ok().map(|t| EventRow {
                    distinct_id,
                    event,
                    timestamp: t.with_timezone(&Utc),
                })
            })
            .collect())
    }

    pub async fn event_counts_by_name(&self, project_id: &str) -> Result<Vec<(String, i64)>> {
        let rows = sqlx::query_as::<_, (String, i64)>(
            "SELECT event, COUNT(*) as c FROM events WHERE project_id = ? GROUP BY event ORDER BY c DESC",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    pub async fn distinct_session_ids(&self, project_id: &str, limit: i64) -> Result<Vec<String>> {
        let rows = sqlx::query_as::<_, (String,)>(
            "SELECT DISTINCT session_id FROM events WHERE project_id = ? AND session_id IS NOT NULL
             ORDER BY timestamp DESC LIMIT ?",
        )
        .bind(project_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(s,)| s).collect())
    }

    pub async fn insert_replay_chunk(&self, project_id: &str, session_id: &str, distinct_id: &str, seq: i64, data: &serde_json::Value) -> Result<()> {
        sqlx::query(
            "INSERT INTO replay_chunks (id, project_id, session_id, distinct_id, seq, data, timestamp)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(project_id)
        .bind(session_id)
        .bind(distinct_id)
        .bind(seq)
        .bind(data.to_string())
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn replay_chunks(&self, project_id: &str, session_id: &str) -> Result<Vec<ReplayChunk>> {
        let rows = sqlx::query_as::<_, ReplayChunkDb>(
            "SELECT id, project_id, session_id, distinct_id, seq, data, timestamp
             FROM replay_chunks WHERE project_id = ? AND session_id = ? ORDER BY seq ASC",
        )
        .bind(project_id)
        .bind(session_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }
}

#[derive(sqlx::FromRow)]
struct EventRowDb {
    id: String,
    project_id: String,
    distinct_id: String,
    session_id: Option<String>,
    event: String,
    properties: String,
    timestamp: String,
    ip: Option<String>,
    user_agent: Option<String>,
}

impl From<EventRowDb> for Event {
    fn from(r: EventRowDb) -> Self {
        Event {
            id: Uuid::parse_str(&r.id).unwrap_or_else(|_| Uuid::new_v4()),
            project_id: r.project_id,
            distinct_id: r.distinct_id,
            session_id: r.session_id,
            event: r.event,
            properties: serde_json::from_str(&r.properties).unwrap_or(serde_json::Value::Null),
            timestamp: DateTime::parse_from_rfc3339(&r.timestamp).map(|t| t.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now()),
            ip: r.ip,
            user_agent: r.user_agent,
        }
    }
}

#[derive(sqlx::FromRow)]
struct ReplayChunkDb {
    id: String,
    project_id: String,
    session_id: String,
    distinct_id: String,
    seq: i64,
    data: String,
    timestamp: String,
}

impl From<ReplayChunkDb> for ReplayChunk {
    fn from(r: ReplayChunkDb) -> Self {
        ReplayChunk {
            id: Uuid::parse_str(&r.id).unwrap_or_else(|_| Uuid::new_v4()),
            project_id: r.project_id,
            session_id: r.session_id,
            distinct_id: r.distinct_id,
            seq: r.seq,
            data: serde_json::from_str(&r.data).unwrap_or(serde_json::Value::Null),
            timestamp: DateTime::parse_from_rfc3339(&r.timestamp).map(|t| t.with_timezone(&Utc)).unwrap_or_else(|_| Utc::now()),
        }
    }
}
