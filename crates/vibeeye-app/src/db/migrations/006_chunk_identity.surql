-- Chunk identity: dedupe existing rows, then enforce uniqueness per page.
-- Keeps the first chunk per (page, chunk_index); deletes the rest.
FOR $g IN (SELECT page, chunk_index, id FROM chunk GROUP BY page, chunk_index) {
    DELETE chunk WHERE id IN $g.id[1..];
};

-- The unique index replaces the non-unique composite (it serves the same
-- range queries for adjacent-chunk expansion).
REMOVE INDEX IF EXISTS idx_chunk_page_index ON chunk;
DEFINE INDEX IF NOT EXISTS idx_chunk_unique ON chunk FIELDS page, chunk_index UNIQUE;

-- Group-scoped stats and resets on the relation table previously table-scanned.
DEFINE INDEX IF NOT EXISTS idx_discovered_group ON discovered FIELDS `group`;
