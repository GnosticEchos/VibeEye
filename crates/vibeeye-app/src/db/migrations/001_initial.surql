-- Table: page (crawled documents)
DEFINE TABLE IF NOT EXISTS page TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS group ON page TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS url ON page TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS title ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS content ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS depth ON page TYPE int PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS format ON page TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS crawled_at ON page TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

-- Composite unique: same URL can exist in different groups
DEFINE INDEX IF NOT EXISTS idx_url_group ON page FIELDS url, group UNIQUE;

-- Fast group filtering and deletion
DEFINE INDEX IF NOT EXISTS idx_page_group ON page FIELDS group;

-- Analyzer for documentation text
DEFINE ANALYZER OVERWRITE doc_analyzer
    TOKENIZERS BLANK,CLASS,CAMEL
    FILTERS LOWERCASE,SNOWBALL(ENGLISH);

-- BM25 full-text index on page content
DEFINE INDEX IF NOT EXISTS idx_content ON page
    FIELDS content
    FULLTEXT ANALYZER doc_analyzer BM25(1.2,0.75);

-- Table: discovered (graph edges for link topology)
DEFINE TABLE IF NOT EXISTS discovered TYPE RELATION IN page OUT page SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS group ON discovered TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS anchor_text ON discovered TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS discovered_at ON discovered TYPE datetime DEFAULT time::now() PERMISSIONS FULL;
