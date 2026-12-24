# Architecture

prowlarr-rs follows the same layered layout as the other media-stack Rust ports:

- `api/`: Axum routes, DTOs and resource mapping; no SQL.
- `services/`: validation and domain rules.
- `repositories/`: traits with SQLite implementations.
- `indexer_search.rs`: shared newznab/torznab/Cardigann URL construction.
- `state.rs`: `AppState` with services and start metadata.
- `bootstrap.rs`: composition root.

The crate is intentionally structured so its repository/service modules can later move into a
shared `arr-core` workspace used by Sonarr, Radarr, Lidarr, Readarr and the unified media app.
