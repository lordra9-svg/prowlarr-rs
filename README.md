# prowlarr-rs

An indexer manager written in Rust, inspired by Prowlarr. MIT licensed, clean-room, and built as
part of a media-stack suite of Rust *arr applications.

The public API targets Prowlarr's `/api/v1` base path. Implemented in this baseline:

- `GET /health`
- First-run auth under `/api/v1/auth`: `status`, `setup`, `login`, `logout`, `me`
- `GET /api/v1/system/status` with the Servarr `SystemResource` shape
- Indexer CRUD: `GET/POST /api/v1/indexer`, `GET/PUT/DELETE /api/v1/indexer/{id}` (including tags and categories)
- `GET /api/v1/indexer/schema` and `POST /api/v1/indexer/test` (configuration validation + remote caps check)
- `GET /api/v1/search` with query/indexer/limit/offset validation
- Newznab/Torznab HTTP search transport with RSS/XML release parsing (size, categories, seeders/leechers, magnet links, publish date and download/info URLs)
- Partial search results when one indexer fails; 502 when all selected indexers fail; indexers in failure backoff are skipped, and selecting only blocked indexers returns 400
- Indexer health and status: `GET /api/v1/indexerstatus` (blocked indexers with `disabledTill` and failure times) and `GET /api/v1/health` (short-term and 6-hour long-term failure warnings), with escalation backoff and `Retry-After` handling across search, saved-indexer tests, downloads and the proxy routes
- Application profiles for Radarr/Sonarr/Lidarr/Readarr: `GET/POST /api/v1/applications`, `GET/PUT/DELETE /api/v1/applications/{id}`, `GET /api/v1/applications/schema`, and `POST /api/v1/applications/test` (connection test against the remote native system-status endpoint; masked keys and re-key on base URL change)
- Application sync push: `POST /api/v1/applications/sync` (optional `{"forceSync": true}`) pushes enabled Newznab/Torznab indexers to saved application profiles using `syncLevel` (`addOnly`/`fullSync`), tag intersections and category filters, tracks remote ids in `app_indexer_map`, and removes remote indexers on full sync when a local indexer is deleted or no longer matches
- Per-indexer Newznab/Torznab proxy at `GET /{id}/api` and `GET /api/v1/indexer/{id}/newznab` with `t=caps` and `t=search|tvsearch|movie|music|book` (query `apikey` or `X-Api-Key`, with `q` optional for recent feeds); RSS HTTP(S) links and enclosures point at the same-origin download proxy `GET /{id}/download?link=...&apikey=...` (magnet links stay direct), which only fetches URLs from the configured indexer's origin and caps downloads at 64 MiB
- SQLite storage with SQLx migrations, Argon2id passwords, hashed sessions, API-key auth

Planned next:

- Cardigann definitions and definition updates
- FlareSolverr support and scheduled sync commands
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
| `PROWLARR_RS_EXTERNAL_URL` | derived from request `Host` / `X-Forwarded-Proto`; set to the public base URL (including any mount prefix) when behind a prefix-stripping reverse proxy |

On a fresh database call `POST /api/v1/auth/setup` once to create the first admin.

## Indexer URL and credential notes

Newznab/Torznab API keys are sent as the `apikey` query parameter, as those protocols require. An application profile's `apiKey` is the remote application's key, which Prowlarr sends when pushing indexers to that app. Synced indexers authenticate to the Prowlarr proxy with the Prowlarr API key obtained from `AuthService`, not the profile's `apiKey`. After rotating the Prowlarr API key, run `POST /api/v1/applications/sync` with `{"forceSync": true}` for a `fullSync` profile; `addOnly` profiles do not rewrite existing remote indexers even when forced, so update those keys manually. Temporarily switching an `addOnly` profile to `fullSync` and forcing a sync can also delete remote indexers retained after their local indexer was removed; use manual key updates when those retained indexers must remain.
Use `https://` for remote indexers; plain `http://` is allowed for trusted local endpoints but
sends the key unencrypted on the network. Indexer requests disable automatic `Referer` headers
and only follow redirects to the same scheme, host and port. Changing an indexer's base URL
requires supplying its API key again instead of reusing the masked/retained credential.

Upgrading from a build before outbound search existed runs migration `0004`, which disables
existing indexers and clears their stored API keys. Re-enter the key and enable each indexer
before searching. Indexer requests share a four-worker limit across searches, and combined
search responses are capped at 5,000 releases.

## Upgrading and rolling back

Database migrations are forward-only. Before deploying a new version, stop the server and take a
protected backup, then verify it before starting the upgrade:

```sh
# With the server stopped (preferred consistent snapshot):
sqlite3 data/prowlarr-rs.db ".backup 'data/prowlarr-rs.db.pre-upgrade'"
sqlite3 data/prowlarr-rs.db.pre-upgrade "PRAGMA integrity_check;"
chmod 600 data/prowlarr-rs.db.pre-upgrade
```

If `sqlite3` is unavailable, stop the server and copy `prowlarr-rs.db` together with any
`-wal` and `-shm` files as one set.

Migration `0004` disables existing indexers and clears their stored API keys; after upgrading,
re-enter each key and enable the indexers you want to use. To roll back after migration `0004`
commits, stop the new server first, then restore the snapshot that matches how it was made:

- **Standalone `.backup` file:** remove the current `data/prowlarr-rs.db`, `-wal` and `-shm`
  sidecars, copy the verified backup into place as `data/prowlarr-rs.db`, and verify with
  `PRAGMA integrity_check;`.
- **Raw file-set backup (`db` + `-wal` + `-shm`):** remove the upgraded database's stale
  `db`, `-wal` and `-shm` files *before* restoring the saved set, then copy the saved database
  **and saved WAL** (and `-shm` if present) back together. Do not delete the restored WAL; it may
  hold committed transactions. Verify with `PRAGMA integrity_check;`.

Migration `0006` is additive: it adds `tags` to indexers (default empty) and creates the `app_indexer_map` table for sync state, so existing indexer credentials are preserved. Applications with no tags continue to sync all matching indexers. Migration `0007` adds the mapping destination and Prowlarr URL columns and backfills them from each profile's `baseUrl` and `prowlarrUrl`, so mappings are scoped to the application server they were created against and remain owned across Prowlarr URL changes. Migration `0008` is additive: it creates the `indexer_status` table used for failure backoff and health reporting.

Then start the old binary. The old binary otherwise rejects the newer `_sqlx_migrations` ledger.
Never edit or delete migration rows in place, and do not restore an unverified backup.

## Verify

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets
```
