mod capture;
mod geoip;
mod schema;
mod storage;

use std::net::SocketAddr;
use std::sync::Arc;

use async_graphql::{EmptySubscription, Schema};
use async_graphql_axum::{GraphQLRequest, GraphQLResponse};
#[cfg(test)]
use axum::http::{HeaderName, HeaderValue};
use axum::{
    extract::{ConnectInfo, State},
    http::{HeaderMap, StatusCode},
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
    /// `IRIS_API_TOKEN` : jeton exigé sur l'API GraphQL. Sans lui, seuls les appels locaux passent.
    pub api_token: Option<Arc<str>>,
}

/// L'API GraphQL lit et modifie tous les projets : avec un jeton configuré, il est obligatoire ; sans jeton,
/// seul un appel direct depuis la machine passe (une requête relayée par un proxy local n'en est pas un).
fn graphql_allowed(token: Option<&str>, peer: SocketAddr, headers: &HeaderMap) -> bool {
    match token {
        Some(token) => headers
            .get("authorization")
            .and_then(|v| v.as_bytes().strip_prefix(b"Bearer "))
            .is_some_and(|given| constant_time_eq(given, token.as_bytes())),
        None => {
            peer.ip().to_canonical().is_loopback()
                && !["x-forwarded-for", "x-real-ip", "forwarded"].iter().any(|h| headers.contains_key(*h))
        }
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(a.iter().zip(b).fold(0u8, |diff, (x, y)| diff | (x ^ y))) == 0
}

async fn graphiql() -> impl IntoResponse {
    Html(async_graphql::http::GraphiQLSource::build().endpoint("/graphql").finish())
}

async fn graphql_handler(
    State(state): State<AppState>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    req: GraphQLRequest,
) -> Result<GraphQLResponse, StatusCode> {
    if !graphql_allowed(state.api_token.as_deref(), peer, &headers) {
        return Err(StatusCode::UNAUTHORIZED);
    }
    // Headers ride along in the request's context data so resolvers (e.g. `capture`) can read
    // Origin/Referer for the same per-project check the REST ingestion routes apply.
    Ok(state.schema.execute(req.into_inner().data(headers)).await.into())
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

    // Une valeur vide est une erreur de configuration, pas « sans jeton ».
    let api_token = match std::env::var("IRIS_API_TOKEN") {
        Ok(token) if token.trim().is_empty() => anyhow::bail!("IRIS_API_TOKEN is set but empty"),
        Ok(token) => Some(Arc::from(token.trim())),
        Err(_) => {
            tracing::info!("IRIS_API_TOKEN not set: /graphql only accepts direct requests from this machine");
            None
        }
    };
    let app = router(AppState { storage, geo, schema, api_token });

    let port = std::env::var("PORT").unwrap_or_else(|_| "8791".to_string());
    let addr = format!("0.0.0.0:{port}");
    tracing::info!("Iris server listening on http://{addr}");
    tracing::info!("GraphiQL: http://localhost:{port}/graphql");
    let listener = tokio::net::TcpListener::bind(addr).await?;
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await?;
    Ok(())
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/capture", post(capture::capture_one))
        .route("/batch", post(capture::capture_batch))
        .route("/replay", post(capture::capture_replay))
        .route("/health", get(health))
        .nest_service("/sdk", ServeDir::new("sdk"))
        .layer(CorsLayer::very_permissive())
        // Après la couche CORS, donc hors d'elle : une page web tierce n'a pas à lire l'API.
        .route("/graphql", get(graphiql).post(graphql_handler))
        .with_state(state)
        .layer(TraceLayer::new_for_http())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphql_requires_token_or_direct_local_call() {
        let local: SocketAddr = "127.0.0.1:4000".parse().unwrap();
        let mapped: SocketAddr = "[::ffff:127.0.0.1]:4000".parse().unwrap();
        let remote: SocketAddr = "10.0.0.8:4000".parse().unwrap();
        let none = HeaderMap::new();
        let with = |name: &'static str, value: &'static str| HeaderMap::from_iter([(HeaderName::from_static(name), HeaderValue::from_static(value))]);

        assert!(graphql_allowed(None, local, &none));
        assert!(graphql_allowed(None, mapped, &none));
        assert!(!graphql_allowed(None, remote, &none));
        assert!(!graphql_allowed(None, local, &with("x-forwarded-for", "203.0.113.5")));

        assert!(!graphql_allowed(Some("secret"), local, &none));
        assert!(!graphql_allowed(Some("secret"), local, &with("authorization", "Bearer secreT")));
        assert!(!graphql_allowed(Some("secret"), local, &with("authorization", "Bearer secret2")));
        assert!(graphql_allowed(Some("secret"), remote, &with("authorization", "Bearer secret")));
    }
}
