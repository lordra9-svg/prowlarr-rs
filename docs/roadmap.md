# Roadmap

1. Indexer configuration CRUD and validation (done in baseline).
2. Newznab/Torznab HTTP search transport + RSS/XML release parsing + remote caps test (done).
3. Cardigann definitions and cached definition updates.
4. Application sync (Radarr/Sonarr/Lidarr/Readarr app profiles, indexer push/sync endpoint and adoption mappings done; scheduled sync commands and Rust `*arr` indexer APIs pending).
5. Per-indexer Newznab/Torznab proxy with download proxying done; FlareSolverr support, health checks and indexer status/backoff pending.
6. Extract shared auth/repository/indexer core into the media-stack workspace.
