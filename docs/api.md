# API

Base path: `/api/v1`. All routes except `/health` and `/api/v1/auth/*` public routes require a
session cookie or `X-Api-Key`.

Implemented:

- `GET /health`
- `GET /api/v1/auth/status`, `POST /api/v1/auth/setup`, `POST /api/v1/auth/login`, `POST /api/v1/auth/logout`, `GET /api/v1/auth/me`
- `GET /api/v1/system/status`
- `GET /api/v1/indexer`, `POST /api/v1/indexer`
- `GET /api/v1/indexer/{id}`, `PUT /api/v1/indexer/{id}`, `DELETE /api/v1/indexer/{id}`
- `GET /api/v1/indexer/schema`
- `POST /api/v1/indexer/test` (configuration validation; remote connectivity test planned)
- `GET /api/v1/search` (validates query/indexer filters; returns `[]` with no matching enabled indexers; remote fetch planned)
