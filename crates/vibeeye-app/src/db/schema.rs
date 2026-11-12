use anyhow::Result;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;

/// Bootstrap the database schema via versioned migrations.
pub async fn bootstrap(db: &Surreal<Any>) -> Result<()> {
    super::migrations::run_all(db).await
}

/// Read a metadata value by key.
pub async fn get_metadata(db: &Surreal<Any>, key: &str) -> Result<Option<String>> {
    let mut result = db
        .query("SELECT `value` FROM db_metadata WHERE key = $key")
        .bind(("key", key))
        .await?;
    let row: Option<String> = result.take("value")?;
    Ok(row)
}

/// Write a metadata value by key.
pub async fn set_metadata(db: &Surreal<Any>, key: &str, value: &str) -> Result<()> {
    // SET must include `key`: UPSERT ... WHERE creates a fresh record when no
    // match exists, and without `key` the insert violates the schema.
    let response = db
        .query("UPSERT db_metadata SET key = $key, `value` = $value, updated_at = time::now() WHERE key = $key")
        .bind(("key", key))
        .bind(("value", value))
        .await?;
    response.check()?;
    Ok(())
}

/// Ensure the HNSW vector index matches the expected dimension.
///
/// If the dimension has changed, drops the old index and all chunks,
/// then recreates with the new dimension.
pub async fn ensure_hnsw_index(db: &Surreal<Any>, dimension: usize) -> Result<()> {
    let current = get_metadata(db, "hnsw_dimension").await?;
    if current.as_deref() == Some(&dimension.to_string()) {
        return Ok(());
    }

    // First creation — just create the index, no need to delete anything.
    if current.is_none() {
        // Remove any orphaned index first, then create fresh.
        let response = db
            .query("REMOVE INDEX IF EXISTS hnsw_chunk_embedding ON chunk")
            .await?;
        response.check()?;
        let sql = format!(
            "DEFINE INDEX hnsw_chunk_embedding ON chunk FIELDS embedding HNSW DIMENSION {} DIST COSINE TYPE F32 EFC 150 M 12",
            dimension
        );
        let response = db.query(&sql).await?;
        response.check()?;
        set_metadata(db, "hnsw_dimension", &dimension.to_string()).await?;
        wait_for_index_ready(db).await?;
        tracing::info!(dimension = dimension, "created HNSW index");
        return Ok(());
    }

    // Dimension changed — drop old index and clear incompatible chunks.
    tracing::info!(
        old = ?current,
        new = dimension,
        "recreating HNSW index for changed embedding dimension"
    );

    let response = db
        .query("REMOVE INDEX IF EXISTS hnsw_chunk_embedding ON chunk")
        .await?;
    response.check()?;

    let response = db.query("DELETE chunk").await?;
    response.check()?;

    let sql = format!(
        "DEFINE INDEX hnsw_chunk_embedding ON chunk FIELDS embedding HNSW DIMENSION {} DIST COSINE TYPE F32 EFC 150 M 12",
        dimension
    );
    let response = db.query(&sql).await?;
    response.check()?;

    set_metadata(db, "hnsw_dimension", &dimension.to_string()).await?;
    wait_for_index_ready(db).await?;
    Ok(())
}

/// Bounded wait for the HNSW index to finish building, so ingestion and
/// benchmarks never mistake a building index for a ready one.
async fn wait_for_index_ready(db: &Surreal<Any>) -> Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(300);
    loop {
        let mut response = db
            .query("INFO FOR INDEX hnsw_chunk_embedding ON chunk")
            .await?;
        let info: Option<serde_json::Value> = response.take(0)?;
        let status = info
            .as_ref()
            .and_then(|v| v.get("building"))
            .and_then(|b| b.get("status"))
            .and_then(|s| s.as_str())
            .unwrap_or("ready");
        if status == "ready" {
            return Ok(());
        }
        if std::time::Instant::now() >= deadline {
            anyhow::bail!("HNSW index still building after 300s (status: {status})");
        }
        tracing::debug!(status, "waiting for HNSW index build");
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}
