-- Full-text analyzer for page content.
DEFINE ANALYZER IF NOT EXISTS doc_analyzer TOKENIZERS BLANK,CLASS,CAMEL FILTERS LOWERCASE, SNOWBALL(ENGLISH);

DEFINE TABLE IF NOT EXISTS page TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON page TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS url ON page TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS title ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS content ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS depth ON page TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS format ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS crawled_at ON page TYPE datetime DEFAULT time::now() PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS meta ON page TYPE any PERMISSIONS FULL;

-- Incremental crawling (6.7): freshness metadata.
DEFINE FIELD IF NOT EXISTS etag ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS last_modified ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS content_hash ON page TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS pipeline_version ON page TYPE none | string PERMISSIONS FULL;

-- Pages use compound IDs: page:[group, url]. Identity is the primary key,
-- so no unique index is needed; group scans are prefix ranges on the ID.
DEFINE INDEX IF NOT EXISTS idx_content ON page FIELDS content FULLTEXT ANALYZER doc_analyzer BM25(1.2,0.75);
