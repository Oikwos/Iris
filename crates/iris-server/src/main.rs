mod capture;
mod schema;
mod storage;

use async_graphql::{EmptySubscription, Schema};
use async_graphql_axum::GraphQL;
use axum::{
    response::{Html, IntoResponse},
    routing::{get, post},
    Router,
};
use schema::{IrisSchema, MutationRoot, QueryRoot};
use storage::Storage;
use tower_http::{cors::CorsLayer, services::ServeDir, trace::TraceLayer};

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
}

async fn graphiql() -> impl IntoResponse {
    Html(async_graphql::http::GraphiQLSource::build().endpoint("/graphql").finish())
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
    let state = AppState { storage: storage.clone() };

    let schema: IrisSchema = Schema::build(QueryRoot, MutationRoot, EmptySubscription)
        .data(storage)
        .finish();

    let cors = CorsLayer::very_permissive();

    let app = Router::new()
        .route("/graphql", get(graphiql).post_service(GraphQL::new(schema)))
        .route("/capture", post(capture::capture_one))
        .route("/batch", post(capture::capture_batch))
        .route("/replay", post(capture::capture_replay))
        .route("/health", get(health))
        .nest_service("/demo/site", ServeDir::new("demo/site"))
        .nest_service("/demo/dashboard", ServeDir::new("demo/dashboard"))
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
