DEFINE TABLE IF NOT EXISTS chunk TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON chunk TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS page ON chunk TYPE record<page> ASSERT $value != NONE
    REFERENCE ON DELETE CASCADE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_index ON chunk TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_text ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS heading_path ON chunk TYPE array<string> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS heading_path.* ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS embedding ON chunk TYPE array<float> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS embedding.* ON chunk TYPE float PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS model ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS dimensions ON chunk TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS created_at ON chunk TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

-- Chunks use compound IDs: chunk:[page_id, chunk_index]. Uniqueness and
-- per-page expansion/deletion are prefix ranges on the primary key.
DEFINE INDEX IF NOT EXISTS idx_chunk_group ON chunk FIELDS `group`;
-- Record-link index: hybrid rerank filters chunks by candidate pages
-- (`page IN $page_ids`); without it the group index scans every chunk.
DEFINE INDEX IF NOT EXISTS idx_chunk_page ON chunk FIELDS page;

-- NOTE: the HNSW index (hnsw_chunk_embedding) is intentionally NOT here.
-- Its DIMENSION must match the active embedding model, so it is managed at
-- runtime by ensure_hnsw_index (vibeeye-app/src/db/schema.rs). SurrealKit
-- only prunes objects it manages, so the runtime index coexists safely.
