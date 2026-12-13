DEFINE TABLE IF NOT EXISTS chunk_stage TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON chunk_stage TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS page ON chunk_stage TYPE record<page>
    REFERENCE ON DELETE CASCADE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS generation ON chunk_stage TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_index ON chunk_stage TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS chunk_text ON chunk_stage TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS heading_path ON chunk_stage TYPE array<string> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS embedding ON chunk_stage TYPE array<float> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS model ON chunk_stage TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS dimensions ON chunk_stage TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS created_at ON chunk_stage TYPE datetime PERMISSIONS FULL;

DEFINE INDEX IF NOT EXISTS idx_chunk_stage_page_generation ON chunk_stage FIELDS page, generation;

DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS unchanged ON crawl_job TYPE int DEFAULT 0
    MIGRATE EXISTING ROWS AS unchanged_repair USING 0 FALLBACK 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filtered ON crawl_job TYPE int DEFAULT 0
    MIGRATE EXISTING ROWS AS filtered_repair USING 0 FALLBACK 0 PERMISSIONS FULL;

UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'language-policy', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'language policy');
UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'non-content', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'skipped non-content');
UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'unsupported-document', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'skipped document type');
UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'url-rule', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'excluded by rule');
UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'robots', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'robots');
UPDATE crawl_url SET index_status = 'filtered', filter_reason = 'robots-noindex', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'robots noindex');

UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'language-policy', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'language policy');
UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'non-content', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'skipped non-content');
UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'unsupported-document', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'skipped document type');
UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'url-rule', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'excluded by rule');
UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'robots', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'robots');
UPDATE crawl_url_attempt SET index_status = 'filtered', filter_reason = 'robots-noindex', error = NONE
WHERE index_status = 'failed' AND error != NONE AND string::contains(error, 'robots noindex');
