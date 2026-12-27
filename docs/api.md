# API

Base path: `/api/v1`. All routes except `/health` and `/api/v1/auth/*` public routes require a
session cookie or `X-Api-Key`.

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
