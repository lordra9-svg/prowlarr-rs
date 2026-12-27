# API

Base path: `/api/v1`. All routes except `/health`, the `/api/v1/auth/*` public routes and
the Newznab/Torznab proxy routes require a session cookie or `X-Api-Key`. The proxy routes
(`GET /{id}/api`, `GET /{id}/download`, and the `/api/v1/indexer/{id}/newznab|download` aliases)
authenticate with the Prowlarr API key supplied as query `apikey` or the `X-Api-Key` header.

Implemented:

- Newznab/Torznab API keys are query-string credentials (`apikey`), so `https://` is recommended for remote indexers; plain `http://` is intended only for trusted local endpoints. Redirects are restricted to the same origin and `Referer` headers are disabled.

- `GET /health`
- `GET /api/v1/auth/status`, `POST /api/v1/auth/setup`, `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`
- `GET /api/v1/system/status`
- `GET /api/v1/indexer`, `POST /api/v1/indexer`
- `GET /api/v1/indexer/{id}`, `PUT /api/v1/indexer/{id}`, `DELETE /api/v1/indexer/{id}`
- `GET /api/v1/indexer/schema`
- `POST /api/v1/indexer/test` (validates configuration and checks remote caps for Newznab/Torznab; Cardigann validation reports `tested: false` until definitions are supported; changing a saved indexer's base URL requires an explicit API key)
- `GET /api/v1/search?query=...&indexerIds=1,2&limit=100&offset=0` (fetches and parses Newznab/Torznab RSS results; partial results on one-indexer failure, 502 when all selected enabled indexers fail; shared four-request concurrency, 5,000-release aggregate cap, queued requests revalidate the saved indexer after acquiring a slot)
- `GET /api/v1/applications`, `POST /api/v1/applications`
- `GET /api/v1/applications/{id}`, `PUT /api/v1/applications/{id}`, `DELETE /api/v1/applications/{id}`
- `GET /api/v1/applications/schema`
- `POST /api/v1/applications/test` (validates a Radarr/Sonarr/Lidarr/Readarr application profile and checks the remote native `system/status` endpoint; testing a saved profile may send its `id` with omitted fields or the masked key to reuse stored values; API keys are masked in responses and retained on update unless explicitly replaced, and changing a saved profile's base URL requires an explicit API key)
- Application profiles store `name`, `implementation`, `baseUrl`, masked `apiKey`, `prowlarrUrl`, `syncLevel` (`disabled`, `addOnly`, `fullSync`), `syncCategories`, and `tags`, and return Prowlarr-shaped `fields` plus `implementationName`/`configContract`
- `POST /api/v1/applications/sync` with optional body `{"forceSync": true}` pushes enabled Newznab/Torznab indexers to non-disabled application profiles using each profile's remote API key; tag intersections and category filters apply, mappings are tracked in `app_indexer_map` and bound to the profile's destination `baseUrl`, `addOnly` only adds missing remote indexers, and `fullSync` updates matching remote indexers and removes mapped remote indexers whose local indexer was deleted or no longer matches. The top-level response reports total `added`/`updated`/`removed`/`skipped` counts and a `failed` count; each entry in `applications` reports the same per-application counts with `status` and an optional `error`. Remote responses mask stored API keys, so rotating the Prowlarr API key does not trigger a normal rewrite of remote indexers. After rotating the key, run a sync with `{"forceSync": true}` on a `fullSync` profile to rewrite its indexers; `addOnly` profiles never rewrite existing mapped indexers even with `forceSync`, so update those remote indexers manually. Temporarily switching an `addOnly` profile to `fullSync` and forcing a sync can also delete remote indexers retained after their local indexer was removed; use manual key updates when retained indexers must remain
- `GET /{id}/api` and `GET /api/v1/indexer/{id}/newznab` serve per-indexer Newznab/Torznab XML (`t=caps` or `t=search|tvsearch|movie|music|book` with `q`/`limit`/`offset`/`cat`); category-only recent-feed searches may omit `q`, RSS HTTP(S) links and enclosures are rewritten to the proxy download route (magnet links stay direct), and upstream credentials are stripped from non-download URLs. Download links are built from `PROWLARR_RS_EXTERNAL_URL` when configured so a reverse-proxy mount prefix is preserved; otherwise they use the request `Host` and `X-Forwarded-Proto`
- `GET /{id}/download` and `GET /api/v1/indexer/{id}/download` fetch a `link` only when it stays on the configured indexer's origin (including redirects), cap body size at 64 MiB, and always respond with a fixed attachment type, generated filename and `X-Content-Type-Options: nosniff`
