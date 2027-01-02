pub mod application_resource;
pub mod application_sync;
pub mod applications;
pub mod auth;
pub mod dto;
pub mod health;
pub mod indexer_resource;
pub mod indexer_status;
pub mod indexer_status_resource;
pub mod indexers;
pub mod proxy;
pub mod release_resource;
pub mod search;
pub mod system;

use axum::Router;
use axum::routing::{get, post};

use crate::AppState;

pub fn public_router() -> Router<AppState> {
    Router::new()
        .route("/auth/status", get(auth::status))
        .route("/auth/setup", post(auth::setup))
        .route("/auth/login", post(auth::login))
        .route("/auth/logout", post(auth::logout))
        .route("/indexer/{id}/newznab", get(proxy::newznab))
        .route("/indexer/{id}/download", get(proxy::download))
}

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/auth/me", get(auth::me))
        .route("/system/status", get(system::status))
        .route("/health", get(health::list))
        .route("/indexerstatus", get(indexer_status::list))
        .route("/indexer", get(indexers::list).post(indexers::create))
        .route("/indexer/test", post(indexers::test_config))
        .route("/indexer/schema", get(indexers::schema))
        .route(
            "/indexer/{id}",
            get(indexers::get)
                .put(indexers::update)
                .delete(indexers::delete),
        )
        .route(
            "/applications",
            get(applications::list).post(applications::create),
        )
        .route("/applications/test", post(applications::test_config))
        .route("/applications/schema", get(applications::schema))
        .route("/applications/sync", post(application_sync::sync))
        .route(
            "/applications/{id}",
            get(applications::get)
                .put(applications::update)
                .delete(applications::delete),
        )
        .route("/search", get(search::search))
}
