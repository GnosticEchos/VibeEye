DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS unchanged ON crawl_job TYPE int DEFAULT 0
    MIGRATE EXISTING ROWS AS unchanged_default USING 0 FALLBACK 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filtered ON crawl_job TYPE int DEFAULT 0
    MIGRATE EXISTING ROWS AS filtered_default USING 0 FALLBACK 0 PERMISSIONS FULL;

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
