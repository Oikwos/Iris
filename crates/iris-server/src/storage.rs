use anyhow::Result;
use chrono::{DateTime, TimeZone, Utc};
use iris_core::experiments::Variant;
use iris_core::flags::FeatureFlag;
use iris_core::funnel::EventRow;
use iris_core::{CaptureRequest, Cohort, Destination, Event, Experiment, GeoInfo, Group, Project, ReplayChunk, Survey};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use uuid::Uuid;

#[derive(Clone)]
pub struct Storage {
    pub pool: SqlitePool,
    http: reqwest::Client,
}

impl Storage {
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = SqlitePoolOptions::new().max_connections(10).connect(url).await?;
        // WAL lets readers (dashboard queries) run concurrently with writers (ingestion)
        // instead of blocking on SQLite's default rollback-journal exclusive lock.
        sqlx::query("PRAGMA journal_mode=WAL").execute(&pool).await?;
        sqlx::query("PRAGMA synchronous=NORMAL").execute(&pool).await?;
        // Délai borné : sinon une destination qui ne répond pas garde ses tâches d'envoi indéfiniment.
        let http = reqwest::Client::builder().timeout(std::time::Duration::from_secs(10)).build()?;
        let s = Self { pool, http };
        s.migrate().await?;
        Ok(s)
    }

    async fn migrate(&self) -> Result<()> {
        // `id` is deliberately NOT the primary key: a random UUID as a TEXT primary key forces
        // SQLite to insert into its B-tree at random positions (vs. appending), causing page
        // splits/fragmentation that bloat the file and slow writes. Letting SQLite use its
        // implicit sequential rowid as the physical key — and keeping `id` as a plain unindexed
        // column, since nothing ever looks an event up by id — keeps inserts append-only.
        // `timestamp` is unix milliseconds (INTEGER, 8 bytes) instead of an RFC3339 string
        // (~30 bytes). ip/user_agent moved to `sessions` (recorded once per session instead of
        // repeated on every event in it).
        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS events (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                distinct_id TEXT NOT NULL,
                session_id TEXT,
                event TEXT NOT NULL,
                properties TEXT NOT NULL,
                timestamp INTEGER NOT NULL
            )"#,
        )
        .execute(&self.pool)
        .await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_project_time ON events(project_id, timestamp)")
            .execute(&self.pool).await?;
        sqlx::query("CREATE INDEX IF NOT EXISTS idx_events_distinct ON events(project_id, distinct_id)")
            .execute(&self.pool).await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS sessions (
                project_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                ip TEXT,
                user_agent TEXT,
                PRIMARY KEY (project_id, session_id)
            )"#,
        )
        .execute(&self.pool)
        .await?;
        // Added after the initial release, so existing DBs need these backfilled onto the
        // table above rather than relying on CREATE TABLE (a no-op once the table exists).
        for (column, decl) in [
            ("country_code", "TEXT"),
            ("country_name", "TEXT"),
            ("city", "TEXT"),
            ("region", "TEXT"),
            ("latitude", "REAL"),
            ("longitude", "REAL"),
        ] {
            self.ensure_column("sessions", column, decl).await?;
        }

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS replay_chunks (
                id TEXT NOT NULL,
                project_id TEXT NOT NULL,
                session_id TEXT NOT NULL,
                distinct_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                data TEXT NOT NULL,
                timestamp INTEGER NOT NULL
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

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS cohorts (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                name TEXT NOT NULL,
                event TEXT NOT NULL,
                property_key TEXT NOT NULL,
                property_value TEXT NOT NULL
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS experiments (
                project_id TEXT NOT NULL,
                key TEXT NOT NULL,
                variants TEXT NOT NULL,
                goal_event TEXT NOT NULL,
                PRIMARY KEY (project_id, key)
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS destinations (
                id TEXT PRIMARY KEY,
                project_id TEXT NOT NULL,
                url TEXT NOT NULL,
                event_filter TEXT
            )"#,
        )
        .execute(&self.pool)
        .await?;

        sqlx::query(
            r#"CREATE TABLE IF NOT EXISTS projects (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                allowed_origins TEXT NOT NULL DEFAULT '[]'
            )"#,
        )
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    async fn ensure_column(&self, table: &str, column: &str, decl: &str) -> Result<()> {
        let exists: Option<(String,)> = sqlx::query_as(&format!(
            "SELECT name FROM pragma_table_info('{table}') WHERE name = ?"
        ))
        .bind(column)
        .fetch_optional(&self.pool)
        .await?;
        if exists.is_none() {
            sqlx::query(&format!("ALTER TABLE {table} ADD COLUMN {column} {decl}"))
                .execute(&self.pool)
                .await?;
        }
        Ok(())
    }

    // ---- Projects ----
    /// A project with no `allowed_origins` stays open to any Origin/Referer (or none at all) —
    /// only registering at least one origin turns on enforcement for it.
    pub async fn upsert_project(&self, id: &str, name: &str, allowed_origins: &[String]) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO projects (id, name, allowed_origins) VALUES (?, ?, ?)
               ON CONFLICT(id) DO UPDATE SET name = excluded.name, allowed_origins = excluded.allowed_origins"#,
        )
        .bind(id)
        .bind(name)
        .bind(serde_json::to_string(allowed_origins)?)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_project(&self, id: &str) -> Result<Option<Project>> {
        let row = sqlx::query_as::<_, (String, String, String)>(
            "SELECT id, name, allowed_origins FROM projects WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(id, name, allowed_origins)| Project {
            id,
            name,
            allowed_origins: serde_json::from_str(&allowed_origins).unwrap_or_default(),
        }))
    }

    /// `allowed_origins` for `project_id`, or empty if the project was never registered
    /// (an unregistered project is open, same as one registered with no origins).
    pub async fn allowed_origins(&self, project_id: &str) -> Result<Vec<String>> {
        Ok(self.get_project(project_id).await?.map(|p| p.allowed_origins).unwrap_or_default())
    }

    // ---- Cohorts ----
    pub async fn create_cohort(&self, c: &Cohort) -> Result<()> {
        sqlx::query("INSERT INTO cohorts (id, project_id, name, event, property_key, property_value) VALUES (?, ?, ?, ?, ?, ?)")
            .bind(c.id.to_string())
            .bind(&c.project_id)
            .bind(&c.name)
            .bind(&c.event)
            .bind(&c.property_key)
            .bind(&c.property_value)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_cohorts(&self, project_id: &str) -> Result<Vec<Cohort>> {
        let rows = sqlx::query_as::<_, (String, String, String, String, String, String)>(
            "SELECT id, project_id, name, event, property_key, property_value FROM cohorts WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, project_id, name, event, property_key, property_value)| Cohort {
                id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::new_v4()),
                project_id, name, event, property_key, property_value,
            })
            .collect())
    }

    pub async fn cohort_members(&self, cohort: &Cohort) -> Result<Vec<String>> {
        let rows = sqlx::query_as::<_, (String,)>(
            "SELECT DISTINCT distinct_id FROM events WHERE project_id = ? AND event = ? AND json_extract(properties, '$.' || ?) = ?",
        )
        .bind(&cohort.project_id)
        .bind(&cohort.event)
        .bind(&cohort.property_key)
        .bind(&cohort.property_value)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    // ---- Experiments ----
    pub async fn upsert_experiment(&self, e: &Experiment) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO experiments (project_id, key, variants, goal_event) VALUES (?, ?, ?, ?)
               ON CONFLICT(project_id, key) DO UPDATE SET variants = excluded.variants, goal_event = excluded.goal_event"#,
        )
        .bind(&e.project_id)
        .bind(&e.key)
        .bind(serde_json::to_string(&e.variants)?)
        .bind(&e.goal_event)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn get_experiment(&self, project_id: &str, key: &str) -> Result<Option<Experiment>> {
        let row = sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT project_id, key, variants, goal_event FROM experiments WHERE project_id = ? AND key = ?",
        )
        .bind(project_id)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(project_id, key, variants, goal_event)| Experiment {
            project_id, key,
            variants: serde_json::from_str::<Vec<Variant>>(&variants).unwrap_or_default(),
            goal_event,
        }))
    }

    pub async fn list_experiments(&self, project_id: &str) -> Result<Vec<Experiment>> {
        let rows = sqlx::query_as::<_, (String, String, String, String)>(
            "SELECT project_id, key, variants, goal_event FROM experiments WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(project_id, key, variants, goal_event)| Experiment {
                project_id, key,
                variants: serde_json::from_str::<Vec<Variant>>(&variants).unwrap_or_default(),
                goal_event,
            })
            .collect())
    }

    /// Per-variant exposure count and conversion count (any goal_event by that distinct_id after exposure).
    pub async fn experiment_counts(&self, project_id: &str, experiment_key: &str, goal_event: &str) -> Result<Vec<(String, i64, i64)>> {
        let rows = sqlx::query_as::<_, (String, i64, i64)>(
            r#"SELECT
                 json_extract(e.properties, '$.variant') as variant,
                 COUNT(DISTINCT e.distinct_id) as exposed,
                 COUNT(DISTINCT CASE WHEN g.distinct_id IS NOT NULL THEN e.distinct_id END) as converted
               FROM events e
               LEFT JOIN events g ON g.project_id = e.project_id AND g.distinct_id = e.distinct_id
                 AND g.event = ? AND g.timestamp >= e.timestamp
               WHERE e.project_id = ? AND e.event = '$experiment_started'
                 AND json_extract(e.properties, '$.experiment') = ?
               GROUP BY variant"#,
        )
        .bind(goal_event)
        .bind(project_id)
        .bind(experiment_key)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    // ---- Destinations (webhooks) ----
    pub async fn create_destination(&self, d: &Destination) -> Result<()> {
        sqlx::query("INSERT INTO destinations (id, project_id, url, event_filter) VALUES (?, ?, ?, ?)")
            .bind(d.id.to_string())
            .bind(&d.project_id)
            .bind(&d.url)
            .bind(&d.event_filter)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    pub async fn list_destinations(&self, project_id: &str) -> Result<Vec<Destination>> {
        let rows = sqlx::query_as::<_, (String, String, String, Option<String>)>(
            "SELECT id, project_id, url, event_filter FROM destinations WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(id, project_id, url, event_filter)| Destination {
                id: Uuid::parse_str(&id).unwrap_or_else(|_| Uuid::new_v4()),
                project_id, url, event_filter,
            })
            .collect())
    }

    // ---- Person properties ($set) ----
    pub async fn set_person_properties(&self, project_id: &str, distinct_id: &str, properties: &serde_json::Value) -> Result<()> {
        let existing = sqlx::query_as::<_, (String,)>(
            "SELECT properties FROM persons WHERE project_id = ? AND distinct_id = ?",
        )
        .bind(project_id)
        .bind(distinct_id)
        .fetch_optional(&self.pool)
        .await?;
        let mut merged: serde_json::Value = existing
            .and_then(|(p,)| serde_json::from_str(&p).ok())
            .unwrap_or(serde_json::json!({}));
        if let (Some(merged_obj), Some(new_obj)) = (merged.as_object_mut(), properties.as_object()) {
            for (k, v) in new_obj {
                merged_obj.insert(k.clone(), v.clone());
            }
        }
        sqlx::query("UPDATE persons SET properties = ? WHERE project_id = ? AND distinct_id = ?")
            .bind(merged.to_string())
            .bind(project_id)
            .bind(distinct_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // ---- CSV export ----
    pub async fn export_events_csv(&self, project_id: &str, limit: i64) -> Result<String> {
        let events = self.recent_events(project_id, limit).await?;
        let mut csv = String::from("timestamp,event,distinct_id,session_id,properties\n");
        for e in events {
            csv.push_str(&format!(
                "{},{},{},{},\"{}\"\n",
                e.timestamp.to_rfc3339(),
                e.event,
                e.distinct_id,
                e.session_id.unwrap_or_default(),
                e.properties.to_string().replace('"', "\"\"")
            ));
        }
        Ok(csv)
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
        for forbidden in [
            "persons", "groups", "feature_flags", "surveys", "replay_chunks", "sqlite_", "sessions", "cohorts",
            "experiments", "destinations", "projects",
        ] {
            if trimmed.contains(forbidden) {
                anyhow::bail!("table not accessible from insights queries: {forbidden}");
            }
        }
        if !trimmed.contains("events") {
            anyhow::bail!("query must select from the events table");
        }
        // Un nom de schéma (`main.events`) contournerait la vue `events` définie ci-dessous.
        if trimmed.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| w == "main" || w == "temp") {
            anyhow::bail!("schema-qualified names are not allowed");
        }
        // Hard-scope to the caller's project regardless of what filters the user wrote : dans la requête, `events`
        // ne désigne que les lignes du projet. Filtrer le résultat ne suffit pas, sa colonne `project_id` est
        // choisie par la requête.
        let scoped = format!(
            "WITH events AS (SELECT * FROM main.events WHERE project_id = ?1) \
             SELECT * FROM ({sql}) AS q WHERE project_id = ?1 LIMIT 500",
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

    pub async fn insert_event(&self, req: &CaptureRequest, ip: Option<String>, user_agent: Option<String>, geo: GeoInfo) -> Result<Event> {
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
            "INSERT INTO events (id, project_id, distinct_id, session_id, event, properties, timestamp)
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(ev.id.to_string())
        .bind(&ev.project_id)
        .bind(&ev.distinct_id)
        .bind(&ev.session_id)
        .bind(&ev.event)
        .bind(ev.properties.to_string())
        .bind(ev.timestamp.timestamp_millis())
        .execute(&self.pool)
        .await?;

        if let Some(session_id) = &ev.session_id {
            self.upsert_session(&ev.project_id, session_id, ev.ip.as_deref(), ev.user_agent.as_deref(), &geo).await?;
        }
        self.upsert_person(&ev.project_id, &ev.distinct_id, ev.timestamp).await?;
        self.fire_webhooks(&ev).await;
        Ok(ev)
    }

    /// Batched ingestion path for /batch: one transaction for all event inserts (instead of
    /// an implicit auto-commit per row), one person upsert per unique distinct_id in the batch,
    /// and one session upsert per unique session_id — all deduped instead of once-per-event.
    pub async fn insert_events_batch(&self, reqs: &[CaptureRequest], ip: Option<String>, user_agent: Option<String>, geo: GeoInfo) -> Result<Vec<Event>> {
        let mut tx = self.pool.begin().await?;
        let mut events = Vec::with_capacity(reqs.len());
        let mut latest_per_person: std::collections::HashMap<(String, String), DateTime<Utc>> = std::collections::HashMap::new();
        let mut sessions_seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();

        for req in reqs {
            let ev = Event {
                id: Uuid::new_v4(),
                project_id: req.project_id.clone(),
                distinct_id: req.distinct_id.clone(),
                session_id: req.session_id.clone(),
                event: req.event.clone(),
                properties: req.properties.clone(),
                timestamp: req.timestamp.unwrap_or_else(Utc::now),
                ip: ip.clone(),
                user_agent: user_agent.clone(),
            };
            sqlx::query(
                "INSERT INTO events (id, project_id, distinct_id, session_id, event, properties, timestamp)
                 VALUES (?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(ev.id.to_string())
            .bind(&ev.project_id)
            .bind(&ev.distinct_id)
            .bind(&ev.session_id)
            .bind(&ev.event)
            .bind(ev.properties.to_string())
            .bind(ev.timestamp.timestamp_millis())
            .execute(&mut *tx)
            .await?;

            let key = (ev.project_id.clone(), ev.distinct_id.clone());
            latest_per_person.entry(key).and_modify(|t| { if ev.timestamp > *t { *t = ev.timestamp; } }).or_insert(ev.timestamp);
            if let Some(session_id) = &ev.session_id {
                sessions_seen.insert((ev.project_id.clone(), session_id.clone()));
            }
            events.push(ev);
        }

        for ((project_id, distinct_id), ts) in &latest_per_person {
            sqlx::query(
                r#"INSERT INTO persons (project_id, distinct_id, properties, first_seen, last_seen)
                   VALUES (?, ?, '{}', ?, ?)
                   ON CONFLICT(project_id, distinct_id) DO UPDATE SET last_seen = excluded.last_seen"#,
            )
            .bind(project_id)
            .bind(distinct_id)
            .bind(ts.to_rfc3339())
            .bind(ts.to_rfc3339())
            .execute(&mut *tx)
            .await?;
        }

        for (project_id, session_id) in &sessions_seen {
            sqlx::query(
                r#"INSERT INTO sessions (project_id, session_id, ip, user_agent, country_code, country_name, city, region, latitude, longitude)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(project_id, session_id) DO NOTHING"#,
            )
            .bind(project_id)
            .bind(session_id)
            .bind(&ip)
            .bind(&user_agent)
            .bind(&geo.country_code)
            .bind(&geo.country_name)
            .bind(&geo.city)
            .bind(&geo.region)
            .bind(geo.latitude)
            .bind(geo.longitude)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;

        for ev in &events {
            self.fire_webhooks(ev).await;
        }
        Ok(events)
    }

    async fn upsert_session(&self, project_id: &str, session_id: &str, ip: Option<&str>, user_agent: Option<&str>, geo: &GeoInfo) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO sessions (project_id, session_id, ip, user_agent, country_code, country_name, city, region, latitude, longitude)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
               ON CONFLICT(project_id, session_id) DO NOTHING"#,
        )
        .bind(project_id)
        .bind(session_id)
        .bind(ip)
        .bind(user_agent)
        .bind(&geo.country_code)
        .bind(&geo.country_name)
        .bind(&geo.city)
        .bind(&geo.region)
        .bind(geo.latitude)
        .bind(geo.longitude)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    async fn fire_webhooks(&self, ev: &Event) {
        let destinations = match self.list_destinations(&ev.project_id).await {
            Ok(d) => d,
            Err(_) => return,
        };
        for dest in destinations {
            if let Some(filter) = &dest.event_filter {
                if filter != &ev.event {
                    continue;
                }
            }
            let client = self.http.clone();
            let url = dest.url.clone();
            let payload = serde_json::json!({
                "event": ev.event, "distinct_id": ev.distinct_id,
                "properties": ev.properties, "timestamp": ev.timestamp,
            });
            tokio::spawn(async move {
                let _ = client.post(&url).json(&payload).send().await;
            });
        }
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
            "SELECT id, project_id, distinct_id, session_id, event, properties, timestamp
             FROM events WHERE project_id = ? ORDER BY timestamp DESC LIMIT ?",
        )
        .bind(project_id)
        .bind(limit)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(Into::into).collect())
    }

    pub async fn events_for_funnel(&self, project_id: &str) -> Result<Vec<EventRow>> {
        let rows = sqlx::query_as::<_, (String, String, i64)>(
            "SELECT distinct_id, event, timestamp FROM events WHERE project_id = ?",
        )
        .bind(project_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .filter_map(|(distinct_id, event, ts)| {
                Utc.timestamp_millis_opt(ts).single().map(|timestamp| EventRow { distinct_id, event, timestamp })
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

    pub async fn session_geo(&self, project_id: &str, session_id: &str) -> Result<Option<GeoInfo>> {
        let row = sqlx::query_as::<_, (Option<String>, Option<String>, Option<String>, Option<String>, Option<f64>, Option<f64>)>(
            "SELECT country_code, country_name, city, region, latitude, longitude FROM sessions
             WHERE project_id = ? AND session_id = ?",
        )
        .bind(project_id)
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(country_code, country_name, city, region, latitude, longitude)| GeoInfo {
            country_code, country_name, city, region, latitude, longitude,
        }))
    }

    /// Distinct-session count per country, for a "visitors by country" breakdown.
    pub async fn sessions_by_country(&self, project_id: &str) -> Result<Vec<(Option<String>, Option<String>, i64)>> {
        let rows = sqlx::query_as::<_, (Option<String>, Option<String>, i64)>(
            r#"SELECT country_code, country_name, COUNT(*) as c FROM sessions
               WHERE project_id = ? GROUP BY country_code ORDER BY c DESC"#,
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
        .bind(Utc::now().timestamp_millis())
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
    timestamp: i64,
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
            timestamp: Utc.timestamp_millis_opt(r.timestamp).single().unwrap_or_else(Utc::now),
            ip: None,
            user_agent: None,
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
    timestamp: i64,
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
            timestamp: Utc.timestamp_millis_opt(r.timestamp).single().unwrap_or_else(Utc::now),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn insights_query_only_sees_its_project() {
        let dir = std::env::temp_dir().join(format!("iris-test-{}", Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let url = format!("sqlite://{}?mode=rwc", dir.join("iris.db").display());
        let storage = Storage::connect(&url).await.unwrap();
        for (project, count) in [("a", 2), ("b", 3)] {
            for i in 0..count {
                sqlx::query("INSERT INTO events (id, project_id, distinct_id, event, properties, timestamp) VALUES (?, ?, ?, '$pageview', '{}', 1)")
                    .bind(format!("{project}{i}"))
                    .bind(project)
                    .bind(format!("visitor-{project}{i}"))
                    .execute(&storage.pool)
                    .await
                    .unwrap();
            }
        }

        // Requête normale, de la forme envoyée par OxaDash.
        let rows = storage
            .run_readonly_query(
                "a",
                "select project_id, count(distinct distinct_id) as visitors, count(*) as pageviews from events
                 where event = '$pageview' and timestamp >= 0 and project_id = 'a'",
            )
            .await
            .unwrap();
        assert_eq!(rows[0]["pageviews"], 2);

        // Une colonne project_id fabriquée ne donne pas accès aux lignes d'un autre projet.
        let rows = storage
            .run_readonly_query("a", "select 'a' as project_id, distinct_id from events")
            .await
            .unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|r| r["distinct_id"].as_str().unwrap().starts_with("visitor-a")));

        for refused in [
            "select 'a' as project_id, distinct_id from main.events",
            "select 'a' as project_id, distinct_id from \"MAIN\" . events",
            "select 'a' as project_id, s.* from sessions s, events",
            "select 'a' as project_id, d.* from destinations d, events",
        ] {
            assert!(storage.run_readonly_query("a", refused).await.is_err(), "{refused}");
        }

        storage.pool.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
