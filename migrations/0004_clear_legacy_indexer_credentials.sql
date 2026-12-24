-- Indexers created before outbound search existed may retain an API key paired with a
-- destination that was changed under the old CRUD rules. Disable and clear credentials so the
-- operator must explicitly re-enter the key before any request can be sent.
UPDATE indexer
SET enable = 0, api_key = ''
WHERE implementation IN ('newznab', 'torznab', 'cardigann');
