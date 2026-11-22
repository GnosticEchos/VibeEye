-- 011: align the migration-produced schema with the SurrealKit source of
-- truth (database/schema/*.surql). Closes the S-4 / DRY-9 drift so a fresh
-- bootstrap yields the same schema as a SurrealKit rollout:
--   * chunk.page gains REFERENCE ON DELETE CASCADE (deleting a page drops
--     its chunks automatically).
--   * chunk array element types (heading_path.*, embedding.*) are declared.
--   * crawl_url.page gains REFERENCE ON DELETE UNSET (deleting a page nulls
--     the observability link instead of dangling).
--   * page.meta widens from option<object> FLEXIBLE to any, matching schema.
-- Idempotent: OVERWRITE redefines fields in place; IF NOT EXISTS adds the
-- element types only when absent. The meta widening is a strict superset, so
-- MIGRATE EXISTING ROWS keeps every current value (USING $value) on populated
-- SCHEMAFULL tables at compatibility level 4.

DEFINE FIELD OVERWRITE page ON chunk TYPE record<page> ASSERT $value != NONE
    REFERENCE ON DELETE CASCADE PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS heading_path.* ON chunk TYPE string PERMISSIONS FULL;
DEFINE FIELD IF NOT EXISTS embedding.* ON chunk TYPE float PERMISSIONS FULL;

DEFINE FIELD OVERWRITE page ON crawl_url TYPE none | record<page>
    REFERENCE ON DELETE UNSET PERMISSIONS FULL;

DEFINE FIELD OVERWRITE meta ON page TYPE any PERMISSIONS FULL
    MIGRATE EXISTING ROWS AS meta_to_any USING $value FALLBACK NONE;