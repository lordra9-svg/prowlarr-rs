# prowlarr-rs

An indexer manager written in Rust, inspired by Prowlarr. MIT licensed, clean-room, and built as
part of a media-stack suite of Rust *arr applications.

The public API targets Prowlarr's `/api/v1` base path. Implemented in this baseline:

- `GET /health`
- First-run auth under `/api/v1/auth`: `status`, `setup`, `login`, `logout`, `me`
- `GET /api/v1/system/status` with the Servarr `SystemResource` shape
- Indexer CRUD: `GET/POST /api/v1/indexer`, `GET/PUT/DELETE /api/v1/indexer/{id}`
- `GET /api/v1/indexer/schema` and `POST /api/v1/indexer/test` (configuration validation)
- `GET /api/v1/search` with query/indexer/limit/offset validation
- Newznab/Torznab HTTP search transport with RSS/XML release parsing (size, categories, seeders/leechers, magnet links, publish date and download/info URLs)
- Partial search results when one indexer fails; 502 when all selected indexers fail
- Remote capabilities check for `POST /api/v1/indexer/test` (Newznab/Torznab)
- SQLite storage with SQLx migrations, Argon2id passwords, hashed sessions, API-key auth

Planned next:

- Cardigann definitions and definition updates
- Application sync for Radarr/Sonarr/Lidarr/Readarr
- Proxy and FlareSolverr support, health checks, indexer backoff
- Shared core extraction into a multi-app workspace and unified media app

## Run

```bash
cargo run
```

Defaults: listen on `0.0.0.0:9696`, SQLite at `sqlite://data/prowlarr-rs.db?mode=rwc`.

| Variable | Default |
|---|---|
| `PROWLARR_RS_HOST` | `0.0.0.0` |
| `PROWLARR_RS_PORT` | `9696` |
| `PROWLARR_RS_DATABASE_URL` | `sqlite://data/prowlarr-rs.db?mode=rwc` |
| `PROWLARR_RS_API_KEY` | generated on first use |
| `PROWLARR_RS_SECURE_COOKIES` | `false` |

On a fresh database call `POST /api/v1/auth/setup` once to create the first admin.

## Verify

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
```
