-- Crawl observability (Phase 2.8): one job per invocation, one record per
-- attempted URL.

DEFINE TABLE IF NOT EXISTS crawl_job TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON crawl_job TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS seed_url ON crawl_job TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS started_at ON crawl_job TYPE datetime DEFAULT time::now() PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS finished_at ON crawl_job TYPE none | datetime PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS status ON crawl_job TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS total ON crawl_job TYPE int DEFAULT 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS successful ON crawl_job TYPE int DEFAULT 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS unchanged ON crawl_job TYPE int DEFAULT 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filtered ON crawl_job TYPE int DEFAULT 0 PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS errors ON crawl_job TYPE int DEFAULT 0 PERMISSIONS FULL;

DEFINE INDEX IF NOT EXISTS idx_crawl_job_group ON crawl_job FIELDS `group`;

DEFINE TABLE IF NOT EXISTS crawl_url TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON crawl_url TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS url ON crawl_url TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS depth ON crawl_url TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS http_status ON crawl_url TYPE none | int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS error ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS filter_reason ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS failure_category ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS backend ON crawl_url TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS index_status ON crawl_url TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS page ON crawl_url TYPE none | record<page>
    REFERENCE ON DELETE UNSET PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS job ON crawl_url TYPE none | record<crawl_job> PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS first_seen ON crawl_url TYPE datetime DEFAULT time::now() PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS last_seen ON crawl_url TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

-- crawl_url uses compound IDs: crawl_url:[group, url]; crawl_job uses ULIDs.
-- Uniqueness is the primary key; group scans are ID prefix ranges.
