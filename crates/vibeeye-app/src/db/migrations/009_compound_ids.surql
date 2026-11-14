-- 009: compound record IDs (page:[group,url], crawl_url:[group,url],
-- chunk:[page,idx], db_metadata:key). Identity now lives in the primary key,
-- so the old unique/secondary indexes are redundant.
REMOVE INDEX IF EXISTS idx_url_group ON page;
REMOVE INDEX IF EXISTS idx_page_group ON page;
REMOVE INDEX IF EXISTS idx_chunk_unique ON chunk;
REMOVE INDEX IF EXISTS idx_crawl_url_unique ON crawl_url;
REMOVE INDEX IF EXISTS idx_crawl_url_group ON crawl_url;
REMOVE INDEX IF EXISTS idx_metadata_key ON db_metadata;

-- Normalize metadata rows created with random IDs to string-keyed IDs.
FOR $r IN (SELECT * FROM db_metadata) {
    IF $r.id != type::record('db_metadata', $r.key) {
        UPSERT type::record('db_metadata', $r.key)
            SET key = $r.key, value = $r.value, updated_at = $r.updated_at;
        DELETE $r.id;
    };
};
