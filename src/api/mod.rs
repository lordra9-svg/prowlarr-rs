pub mod auth;
pub mod dto;
pub mod indexer_resource;
pub mod indexers;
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
}

pub fn protected_router() -> Router<AppState> {
    Router::new()
        .route("/auth/me", get(auth::me))
        .route("/system/status", get(system::status))
        .route("/indexer", get(indexers::list).post(indexers::create))
        .route("/indexer/test", post(indexers::test_config))
        .route("/indexer/schema", get(indexers::schema))
        .route(
            "/indexer/{id}",
            get(indexers::get)
                .put(indexers::update)
                .delete(indexers::delete),
        )
        .route("/search", get(search::search))
}
