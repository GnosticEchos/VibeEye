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
