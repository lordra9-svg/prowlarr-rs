ALTER TABLE app_indexer_map ADD COLUMN destination TEXT NOT NULL DEFAULT '';
ALTER TABLE app_indexer_map ADD COLUMN prowlarr_url TEXT NOT NULL DEFAULT '';

UPDATE app_indexer_map
SET destination = COALESCE(
        (SELECT base_url FROM application WHERE application.id = app_indexer_map.app_id),
        ''
    ),
    prowlarr_url = COALESCE(
        (SELECT prowlarr_url FROM application WHERE application.id = app_indexer_map.app_id),
        ''
    );
