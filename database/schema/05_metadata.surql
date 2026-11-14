-- Schema metadata (managed by vibeeye-app bootstrap until the SurrealKit
-- rollout adoption is complete; kept in sync for SurrealKit status/typegen).
DEFINE TABLE IF NOT EXISTS db_metadata TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS key ON db_metadata TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS value ON db_metadata TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS updated_at ON db_metadata TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

-- db_metadata uses string IDs: db_metadata:key. Uniqueness is the primary key.
