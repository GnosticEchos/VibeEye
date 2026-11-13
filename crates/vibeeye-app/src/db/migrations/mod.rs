//! Versioned schema migrations using embedded `.surql` files.

use anyhow::Result;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;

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
        DEFINE INDEX IF NOT EXISTS idx_metadata_key ON db_metadata FIELDS key UNIQUE;
        "#,
        )
        .await?;
    response.check()?;

    let current = get_version(db).await?;

    for (name, sql) in MIGRATIONS {
        // Compare versions lexicographically (001 < 002)
        if name > &current.as_str() {
            tracing::info!(migration = name, "applying schema migration");
            let response = db.query(*sql).await?;
            response.check()?;
            set_version(db, name).await?;
        }
    }

    Ok(())
}

async fn get_version(db: &Surreal<Any>) -> Result<String> {
    let mut result = db
        .query("SELECT `value` FROM db_metadata WHERE key = 'schema_version'")
        .await?;
    let row: Option<String> = result.take("value")?;
    Ok(row.unwrap_or_default())
}

async fn set_version(db: &Surreal<Any>, version: &str) -> Result<()> {
    // SET must include `key`: UPSERT ... WHERE creates a fresh record when no
    // match exists, and without `key` the insert violates the schema.
    let response = db
        .query(
            "UPSERT db_metadata SET key = 'schema_version', value = $version, updated_at = time::now() WHERE key = 'schema_version'"
        )
        .bind(("version", version))
        .await?;
    response.check()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_bootstrap_is_idempotent() -> Result<()> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        db.use_ns("test")
            .use_db(crate::db::unique_test_db())
            .await?;
        run_all(&db).await?;
        run_all(&db).await?;
        assert_eq!(get_version(&db).await?, "008_incremental");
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
        assert_eq!(get_version(&db).await?, "008_incremental");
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

        // Unique index now rejects duplicates.
        let mut resp = db
            .query(
                "INSERT INTO chunk [{ `group`: 'g', page: page:p1, chunk_index: 0, \
                 chunk_text: 'c', heading_path: [], embedding: [0.1], \
                 model: 'm', dimensions: 1, created_at: time::now() }]",
            )
            .await?;
        let errors = resp.take_errors();
        assert!(
            errors
                .values()
                .any(|e| e.to_string().contains("idx_chunk_unique")),
            "duplicate insert must fail on idx_chunk_unique, got: {errors:?}"
        );
        Ok(())
    }
}
