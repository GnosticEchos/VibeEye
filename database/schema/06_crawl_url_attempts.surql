DEFINE TABLE IF NOT EXISTS crawl_url_attempt TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON crawl_url_attempt TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS url ON crawl_url_attempt TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS requested_url ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS depth ON crawl_url_attempt TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS http_status ON crawl_url_attempt TYPE none | int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS error ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS failure_category ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS backend ON crawl_url_attempt TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS index_status ON crawl_url_attempt TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS page ON crawl_url_attempt TYPE none | record<page>
    REFERENCE ON DELETE UNSET PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS job ON crawl_url_attempt TYPE none | record<crawl_job> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS attempted_at ON crawl_url_attempt TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

DEFINE INDEX IF NOT EXISTS idx_crawl_url_attempt_group ON crawl_url_attempt FIELDS `group`;
DEFINE INDEX IF NOT EXISTS idx_crawl_url_attempt_url ON crawl_url_attempt FIELDS `group`, url;
