-- Metadata table for schema versioning and config tracking
-- (IF NOT EXISTS: the migration runner prelude already ensures this table)
DEFINE TABLE IF NOT EXISTS db_metadata TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS key ON db_metadata TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS value ON db_metadata TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS updated_at ON db_metadata TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

DEFINE INDEX IF NOT EXISTS idx_metadata_key ON db_metadata FIELDS key UNIQUE;

-- Chunk table (single table, dimension tracked in field)
DEFINE TABLE IF NOT EXISTS chunk TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS group ON chunk TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS page ON chunk TYPE record<page> ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_index ON chunk TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_text ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS heading_path ON chunk TYPE array<string> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS embedding ON chunk TYPE array<float> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS model ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS dimensions ON chunk TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS created_at ON chunk TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

-- Index for group-scoped chunk queries
DEFINE INDEX IF NOT EXISTS idx_chunk_group ON chunk FIELDS group;

-- Index for expansion queries (adjacent chunks by page)
DEFINE INDEX IF NOT EXISTS idx_chunk_page_index ON chunk FIELDS page, chunk_index;
