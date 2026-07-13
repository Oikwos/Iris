mod capture;
mod geoip;
mod schema;
mod storage;

use std::sync::Arc;

use async_graphql::{EmptySubscription, Schema};
use async_graphql_axum::{GraphQLRequest, GraphQLResponse};
use axum::{
    extract::State,
    http::HeaderMap,
    response::{Html, IntoResponse},
    routing::{get, post},
    Router,
};
use iris_core::geo::GeoLookup;
use schema::{IrisSchema, MutationRoot, QueryRoot};
use storage::Storage;
use tower_http::{cors::CorsLayer, services::ServeDir, trace::TraceLayer};

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
    pub geo: Arc<GeoLookup>,
    pub schema: IrisSchema,
}

async fn graphiql() -> impl IntoResponse {
    Html(async_graphql::http::GraphiQLSource::build().endpoint("/graphql").finish())
}

async fn graphql_handler(State(state): State<AppState>, headers: HeaderMap, req: GraphQLRequest) -> GraphQLResponse {
    // Headers ride along in the request's context data so resolvers (e.g. `capture`) can read
    // Origin/Referer for the same per-project check the REST ingestion routes apply.
    state.schema.execute(req.into_inner().data(headers)).await.into()
}

async fn health() -> &'static str {
    "ok"
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    dotenvy::dotenv().ok();
    tracing_subscriber::fmt::init();

    let db_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| "sqlite://iris.db?mode=rwc".to_string());
    let storage = Storage::connect(&db_url).await?;

    let geoip_configured = std::env::var("GEOIP_DB_PATH").unwrap_or_default();
    let geoip_paths = geoip::resolve_paths(&geoip_configured).await;
    let geo = Arc::new(GeoLookup::open(&geoip_paths));
    if geo.is_loaded() {
        tracing::info!("GeoIP enrichment enabled ({} database(s) loaded)", geoip_paths.len());
    } else {
        tracing::warn!("GeoIP enrichment disabled: no usable database (auto-download may have failed, or GEOIP_DB_PATH points at an unreadable file)");
    }

    let schema: IrisSchema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(storage.clone())
        .finish();

    let state = AppState { storage, geo, schema };

    let cors = CorsLayer::very_permissive();

    let app = Router::new()
        .route("/graphql", get(graphiql).post(graphql_handler))
        .route("/capture", post(capture::capture_one))
        .route("/batch", post(capture::capture_batch))
        .route("/replay", post(capture::capture_replay))
        .route("/health", get(health))
        .nest_service("/sdk", ServeDir::new("sdk"))
        .with_state(state)
        .layer(cors)
        .layer(TraceLayer::new_for_http());

    let port = std::env::var("PORT").unwrap_or_else(|_| "8791".to_string());
    let addr = format!("0.0.0.0:{port}");
    tracing::info!("Iris server listening on http://{addr}");
    tracing::info!("GraphiQL: http://localhost:{port}/graphql");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
