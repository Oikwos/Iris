use anyhow::Result;
use chrono::{DateTime, Utc};
use iris_core::funnel::EventRow;
use iris_core::{CaptureRequest, Event, ReplayChunk};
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
        Ok(())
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
