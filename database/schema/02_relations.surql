DEFINE TABLE IF NOT EXISTS discovered TYPE RELATION IN page OUT page SCHEMAFULL PERMISSIONS NONE;

DEFINE FIELD IF NOT EXISTS `group` ON discovered TYPE string ASSERT $value != NONE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS anchor_text ON discovered TYPE none | string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS discovered_at ON discovered TYPE datetime DEFAULT time::now() PERMISSIONS FULL;

DEFINE INDEX IF NOT EXISTS idx_discovered_unique ON discovered FIELDS in, out UNIQUE;
DEFINE INDEX IF NOT EXISTS idx_discovered_group ON discovered FIELDS `group`;
