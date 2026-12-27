pub mod api;
pub mod bootstrap;
pub mod config;
pub mod db;
pub mod error;
pub mod indexer_proxy;
pub mod indexer_search;
pub mod models;
pub mod repositories;
pub mod services;
pub mod state;

use axum::Router;
use axum::middleware;
use tower_http::trace::TraceLayer;

pub use state::AppState;

pub fn build_app(state: AppState) -> Router {
    let protected = api::protected_router().layer(middleware::from_fn_with_state(
        state.clone(),
        api::auth::require_auth,
    ));

    Router::new()
        .route("/health", axum::routing::get(api::system::health))
        .route("/{id}/api", axum::routing::get(api::proxy::newznab))
        .route("/{id}/download", axum::routing::get(api::proxy::download))
        .nest("/api/v1", api::public_router().merge(protected))
        .layer(
            TraceLayer::new_for_http().make_span_with(|request: &axum::http::Request<_>| {
                tracing::debug_span!(
                    "request",
                    method = %request.method(),
                    path = %request.uri().path()
                )
            }),
        )
        .with_state(state)
}
