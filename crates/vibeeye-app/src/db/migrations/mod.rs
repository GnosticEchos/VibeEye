//! Versioned schema migrations using embedded `.surql` files.

use anyhow::Result;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;

const NON_TRANSACTIONAL_MIGRATIONS: &[&str] = &["006_chunk_identity"];

pub const MIGRATIONS: &[(&str, &str)] = &[
    ("001_initial", include_str!("001_initial.surql")),
    ("002_add_chunks", include_str!("002_add_chunks.surql")),
    ("003_add_meta", include_str!("003_add_meta.surql")),
    (
        "004_analyzer_overwrite",
        include_str!("004_analyzer_overwrite.surql"),
    ),
    (
        "005_idempotent_relations",
        include_str!("005_idempotent_relations.surql"),
    ),
    (
        "006_chunk_identity",
        include_str!("006_chunk_identity.surql"),
    ),
    (
        "007_crawl_observability",
        include_str!("007_crawl_observability.surql"),
    ),
    ("008_incremental", include_str!("008_incremental.surql")),
    ("009_compound_ids", include_str!("009_compound_ids.surql")),
    (
        "010_chunk_page_index",
        include_str!("010_chunk_page_index.surql"),
    ),
    (
        "011_schema_alignment",
        include_str!("011_schema_alignment.surql"),
    ),
    (
        "012_crawl_url_attempts",
        include_str!("012_crawl_url_attempts.surql"),
    ),
    (
        "013_crawl_url_attempt_requested_url",
        include_str!("013_crawl_url_attempt_requested_url.surql"),
    ),
    (
        "014_crawl_outcomes",
        include_str!("014_crawl_outcomes.surql"),
    ),
    (
        "015_chunk_replacement_staging",
        include_str!("015_chunk_replacement_staging.surql"),
    ),
    (
        "016_chunk_replacement_staging_repair",
        include_str!("016_chunk_replacement_staging_repair.surql"),
    ),
    (
        "017_failure_categories",
        include_str!("017_failure_categories.surql"),
    ),
    (
        "018_failure_category_case_repair",
        include_str!("018_failure_category_case_repair.surql"),
    ),
    (
        "019_failure_category_case_repair",
        include_str!("019_failure_category_case_repair.surql"),
    ),
    (
        "020_failure_category_case_repair",
        include_str!("020_failure_category_case_repair.surql"),
    ),
    (
        "021_failure_category_http_precedence",
        include_str!("021_failure_category_http_precedence.surql"),
    ),
    (
        "022_normalize_filter_reasons",
        include_str!("022_normalize_filter_reasons.surql"),
    ),
    (
        "023_filter_reason_robots_repair",
        include_str!("023_filter_reason_robots_repair.surql"),
    ),
];

/// Run all pending migrations in order.
pub async fn run_all(db: &Surreal<Any>) -> Result<()> {
    // Ensure metadata table exists so we can track version.
    // IF NOT EXISTS: bootstrap runs on every startup against an existing DB.
    let response = db
        .query(
            r#"
        DEFINE TABLE IF NOT EXISTS db_metadata TYPE NORMAL SCHEMAFULL PERMISSIONS NONE;
        DEFINE FIELD IF NOT EXISTS key ON db_metadata TYPE string ASSERT $value != NONE PERMISSIONS FULL;
        DEFINE FIELD IF NOT EXISTS value ON db_metadata TYPE string PERMISSIONS FULL;
        DEFINE FIELD IF NOT EXISTS updated_at ON db_metadata TYPE datetime DEFAULT time::now() PERMISSIONS FULL;
        "#,
        )
        .await?;
    response.check()?;

    let current = get_version(db).await?;

    for (name, sql) in MIGRATIONS {
        // Compare versions lexicographically (001 < 002)
        if name > &current.as_str() {
            tracing::info!(migration = name, "applying schema migration");
            if NON_TRANSACTIONAL_MIGRATIONS.contains(name) {
                let response = db.query(*sql).await?;
                response.check()?;
                set_version(db, name).await?;
            } else {
                let statement = format!(
                    "BEGIN;
                     {sql}
                     UPSERT db_metadata:schema_version SET key = 'schema_version', value = $version, updated_at = time::now();
                     COMMIT;"
                );
                apply_transaction(db, name, &statement).await?;
            }
        }
    }

    Ok(())
}

/// Apply one migration block, retrying when the commit loses a race.
///
/// The datastore runs its own maintenance tasks (MVCC garbage collection and
/// cleanup) while migrations write, so a commit can be rejected with a
/// retryable transaction conflict. The block rolled back as a whole, so
/// replaying it is safe; only conflicts are retried. Any other failure is
/// reported with every statement error, including the COMMIT row's real cause,
/// which `QueryResponse::check` would hide behind the earlier "not executed"
/// slots.
async fn apply_transaction(db: &Surreal<Any>, name: &str, statement: &str) -> Result<()> {
    const MAX_ATTEMPTS: u32 = 5;

    let mut attempt = 0;
    loop {
        attempt += 1;
        let mut response = db
            .query(statement)
            .bind(("version", name.to_string()))
            .await?;
        let errors = response.take_errors();
        if errors.is_empty() {
            return Ok(());
        }

        let retryable = errors.values().any(|error| {
            matches!(
                error.query_details(),
                Some(surrealdb::types::QueryError::TransactionConflict)
            )
        });
        if retryable && attempt < MAX_ATTEMPTS {
            tokio::time::sleep(std::time::Duration::from_millis(25 * u64::from(attempt))).await;
            continue;
        }

        let mut keys: Vec<_> = errors.keys().copied().collect();
        keys.sort_unstable();
        let messages: Vec<String> = keys
            .iter()
            .map(|key| format!("#{key}: {}", errors[key]))
            .collect();
        return Err(anyhow::anyhow!(
            "migration {name} failed: {}",
            messages.join(" | ")
        ));
    }
}

async fn get_version(db: &Surreal<Any>) -> Result<String> {
    // WHERE key= (not the string-keyed ID) so pre-009 rows with random IDs
    // are still found; 009 normalizes them.
    let mut result = db
        .query("SELECT `value` FROM db_metadata WHERE key = 'schema_version'")
        .await?;
    let row: Option<String> = result.take("value")?;
    Ok(row.unwrap_or_default())
}

async fn set_version(db: &Surreal<Any>, version: &str) -> Result<()> {
    let response = db
        .query(
            "UPSERT db_metadata:schema_version SET key = 'schema_version', value = $version, updated_at = time::now()"
        )
        .bind(("version", version))
        .await?;
    response.check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_names_are_unique_and_ordered() {
        let names: Vec<&str> = MIGRATIONS.iter().map(|(name, _)| *name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(
            names, sorted,
            "migrations must be lexicographically ordered"
        );
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "migration names must be unique");
    }

    #[tokio::test]
    async fn test_bootstrap_is_idempotent() -> Result<()> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;
        run_all(&db).await?;
        run_all(&db).await?;
        assert_eq!(get_version(&db).await?, "023_filter_reason_robots_repair");
        Ok(())
    }

    #[tokio::test]
    async fn test_bootstrap_recovers_legacy_unversioned_db() -> Result<()> {
        // Legacy databases have the schema but no schema_version metadata
        // (the pre-fix UPSERT never recorded it). Bootstrap must not fail
        // re-applying existing tables; it should stamp the current version.
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;

        for (name, sql) in MIGRATIONS.iter().take(5) {
            let response = db.query(*sql).await?;
            response
                .check()
                .map_err(|e| anyhow::anyhow!("legacy setup {name} failed: {e}"))?;
        }
        assert_eq!(get_version(&db).await?, "", "legacy DB has no version");

        run_all(&db).await?;
        assert_eq!(get_version(&db).await?, "023_filter_reason_robots_repair");
        Ok(())
    }

    /// 022/023 must normalize legacy reasons without downgrading a stored
    /// canonical `robots-noindex` to `robots` (the broad robots rule matches
    /// it too), and 023 must restore it where the error text still says so.
    #[tokio::test]
    async fn test_022_keeps_robots_noindex_distinct() -> Result<()> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;

        // Apply through 021, then pin the version so only 022/023 run.
        for (name, sql) in MIGRATIONS
            .iter()
            .take_while(|(name, _)| *name <= "021_failure_category_http_precedence")
        {
            let response = db.query(*sql).await?;
            response
                .check()
                .map_err(|e| anyhow::anyhow!("setup {name} failed: {e}"))?;
        }
        set_version(&db, "021_failure_category_http_precedence").await?;

        let response = db
            .query(
                "CREATE crawl_url:['g','a'] SET `group` = 'g', url = 'a', depth = 0, index_status = 'filtered', filter_reason = 'robots-noindex';\
                 CREATE crawl_url:['g','b'] SET `group` = 'g', url = 'b', depth = 0, index_status = 'filtered', filter_reason = 'robots noindex';\
                 CREATE crawl_url:['g','c'] SET `group` = 'g', url = 'c', depth = 0, index_status = 'filtered', filter_reason = 'robots disallowed';\
                 CREATE crawl_url:['g','d'] SET `group` = 'g', url = 'd', depth = 0, index_status = 'filtered', filter_reason = 'excluded by rule: /x/';\
                 CREATE crawl_url:['g','e'] SET `group` = 'g', url = 'e', depth = 0, index_status = 'filtered', filter_reason = 'url-rule';\
                 CREATE crawl_url:['g','f'] SET `group` = 'g', url = 'f', depth = 0, index_status = 'filtered', filter_reason = 'language policy: ja';\
                 CREATE crawl_url:['g','g'] SET `group` = 'g', url = 'g', depth = 0, index_status = 'failed', filter_reason = 'robots', error = 'robots noindex meta tag';",
            )
            .await?;
        response.check()?;

        run_all(&db).await?;

        let mut response = db
            .query("SELECT url, filter_reason FROM crawl_url ORDER BY url")
            .await?;
        let rows: Vec<serde_json::Value> = response.take(0)?;
        let by_url: std::collections::HashMap<&str, &str> = rows
            .iter()
            .filter_map(|row| Some((row["url"].as_str()?, row["filter_reason"].as_str()?)))
            .collect();
        assert_eq!(by_url["a"], "robots-noindex", "canonical value kept");
        assert_eq!(by_url["b"], "robots-noindex", "spaced form normalized");
        assert_eq!(by_url["c"], "robots", "plain robots stays robots");
        assert_eq!(by_url["d"], "url-rule");
        assert_eq!(by_url["e"], "url-rule", "canonical url-rule kept");
        assert_eq!(by_url["f"], "language-policy");
        assert_eq!(by_url["g"], "robots-noindex", "023 restores from error");
        Ok(())
    }

    #[tokio::test]
    async fn test_006_dedupes_chunks_and_enforces_uniqueness() -> Result<()> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;

        // Simulate a pre-006 database: apply 001..005 without the runner's
        // version tracking, then mark version 005.
        for (name, sql) in MIGRATIONS.iter().take(5) {
            let response = db.query(*sql).await?;
            response
                .check()
                .map_err(|e| anyhow::anyhow!("setup migration {name} failed: {e}"))?;
        }
        set_version(&db, "005_idempotent_relations").await?;

        // Duplicate chunks for the same (page, chunk_index) — possible before 006.
        let response = db
            .query(
                "CREATE page:p1 SET `group` = 'g', url = 'https://example.com', \
                 title = 't', content = 'c', depth = 0, format = 'markdown';
                 CREATE chunk SET `group` = 'g', page = page:p1, chunk_index = 0, \
                 chunk_text = 'a', heading_path = [], embedding = [0.1], \
                 model = 'm', dimensions = 1;
                 CREATE chunk SET `group` = 'g', page = page:p1, chunk_index = 0, \
                 chunk_text = 'b', heading_path = [], embedding = [0.1], \
                 model = 'm', dimensions = 1;",
            )
            .await?;
        response.check()?;

        run_all(&db).await?;

        let mut resp = db.query("SELECT count() FROM chunk GROUP ALL").await?;
        let rows: Vec<serde_json::Value> = resp.take(0)?;
        let count = rows[0]["count"].as_u64().unwrap_or(0);
        assert_eq!(count, 1, "duplicates must be deduped by 006");

        // Post-009 uniqueness comes from the compound ID, not a unique index:
        // upserting chunk:[page, 0] twice yields one record with that ID
        // (the pre-009 random-ID chunk remains a separate legacy row).
        let upsert = "UPSERT chunk:[page:p1, 0] SET `group` = 'g', page = page:p1, \
             chunk_index = 0, chunk_text = 'c', heading_path = [], \
             embedding = [0.1], model = 'm', dimensions = 1, \
             created_at = time::now()";
        db.query(upsert).await?.check()?;
        db.query(upsert).await?.check()?;
        let mut resp = db.query("SELECT count() FROM chunk GROUP ALL").await?;
        let rows: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(
            rows[0]["count"].as_u64().unwrap_or(0),
            2,
            "repeated compound-ID upsert must not duplicate"
        );
        Ok(())
    }

    /// Bootstrap must converge on the SurrealKit source of truth
    /// (database/schema/*.surql): REFERENCE clauses, array element types, and
    /// `meta TYPE any`. Guards against S-4 / DRY-9 schema drift reappearing.
    #[tokio::test]
    async fn test_bootstrap_matches_surrealkit_schema() -> Result<()> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;
        run_all(&db).await?;

        async fn fields(db: &Surreal<Any>, table: &str) -> Result<serde_json::Value> {
            let mut resp = db.query(format!("INFO FOR TABLE {table}")).await?;
            let info: Vec<serde_json::Value> = resp.take(0)?;
            Ok(info[0]["fields"].clone())
        }

        let chunk = fields(&db, "chunk").await?;
        assert!(
            chunk["page"]
                .as_str()
                .unwrap_or("")
                .contains("REFERENCE ON DELETE CASCADE"),
            "chunk.page must cascade: {:?}",
            chunk["page"]
        );
        assert!(
            chunk.get("heading_path.*").is_some(),
            "heading_path element type"
        );
        assert!(chunk.get("embedding.*").is_some(), "embedding element type");

        let crawl_url = fields(&db, "crawl_url").await?;
        assert!(crawl_url.get("failure_category").is_some());
        assert!(
            crawl_url["page"]
                .as_str()
                .unwrap_or("")
                .contains("REFERENCE ON DELETE UNSET"),
            "crawl_url.page must unset: {:?}",
            crawl_url["page"]
        );

        let page = fields(&db, "page").await?;
        assert!(
            page["meta"].as_str().unwrap_or("").contains("TYPE any"),
            "page.meta must be any: {:?}",
            page["meta"]
        );

        let stage = fields(&db, "chunk_stage").await?;
        assert!(
            stage["page"]
                .as_str()
                .unwrap_or("")
                .contains("REFERENCE ON DELETE CASCADE"),
            "chunk_stage.page must cascade: {:?}",
            stage["page"]
        );
        assert!(stage.get("generation").is_some());
        assert!(stage.get("embedding.*").is_some());

        let attempt = fields(&db, "crawl_url_attempt").await?;
        assert!(attempt.get("requested_url").is_some());
        assert!(attempt.get("filter_reason").is_some());
        assert!(attempt.get("failure_category").is_some());

        let job = fields(&db, "crawl_job").await?;
        assert!(job.get("unchanged").is_some());
        assert!(job.get("filtered").is_some());
        Ok(())
    }
}
