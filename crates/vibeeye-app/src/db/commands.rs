//! State-mutating database writes (CQRS command side).

use anyhow::Result;
use chrono::Utc;

use crate::db::DbClient;
use crate::db::models::{LinkRecord, PageRecord};

impl DbClient {
    /// Insert or update a crawled page record.
    ///
    /// UPSERT by compound ID `page:[group, url]` — identity is the key itself,
    /// so no unique index or duplicate-key handling is needed. Delegates to
    /// the batch path so single and batch inserts share one implementation.
    pub async fn insert_page(&self, record: &PageRecord) -> Result<surrealdb::types::RecordId> {
        let mut map = self
            .insert_pages_batch(std::slice::from_ref(record))
            .await?;
        Ok(map
            .remove(&record.url)
            .expect("batch upsert returns the inserted page id"))
    }

    /// Batch upsert multiple page records in a single query.
    ///
    /// UPSERT by compound ID `page:[group, url]`; the URL-to-ID map is
    /// computed client-side, so no rows need to be read back.
    pub async fn insert_pages_batch(
        &self,
        records: &[PageRecord],
    ) -> Result<std::collections::HashMap<String, surrealdb::types::RecordId>> {
        if records.is_empty() {
            return Ok(std::collections::HashMap::new());
        }

        let mut statements = Vec::with_capacity(records.len());
        for (i, _) in records.iter().enumerate() {
            statements.push(format!(
                "UPSERT $id{i} SET `group` = $group{i}, url = $url{i}, \
                 title = $title{i}, content = $content{i}, depth = $depth{i}, \
                 format = $format{i}, crawled_at = $crawled_at{i}, meta = $meta{i}, \
                 etag = $etag{i}, last_modified = $last_modified{i}, \
                 content_hash = $content_hash{i}, \
                 pipeline_version = $pipeline_version{i}"
            ));
        }
        let sql = statements.join(";");
        let mut query = self.query(&sql);
        let mut map = std::collections::HashMap::with_capacity(records.len());
        for (i, record) in records.iter().enumerate() {
            let id = super::ids::page_id(&record.group, &record.url);
            map.insert(record.url.clone(), id.clone());
            query = query.bind((format!("id{i}"), id));
            query = query.bind((format!("group{i}"), record.group.clone()));
            query = query.bind((format!("url{i}"), record.url.clone()));
            query = query.bind((format!("title{i}"), record.title.clone()));
            query = query.bind((format!("content{i}"), record.content.clone()));
            query = query.bind((format!("depth{i}"), record.depth));
            query = query.bind((format!("format{i}"), record.format.clone()));
            query = query.bind((format!("crawled_at{i}"), record.crawled_at));
            query = query.bind((format!("meta{i}"), record.meta.clone()));
            query = query.bind((format!("etag{i}"), record.etag.clone()));
            query = query.bind((format!("last_modified{i}"), record.last_modified.clone()));
            query = query.bind((format!("content_hash{i}"), record.content_hash.clone()));
            query = query.bind((
                format!("pipeline_version{i}"),
                record.pipeline_version.clone(),
            ));
        }
        let response = query.await?;
        response.check()?;
        Ok(map)
    }

    /// Insert discovered links (graph edges) in a single batched query.
    ///
    /// Creates the relations `page -> discovered -> page` with group tag.
    pub async fn insert_discovered(&self, links: &[LinkRecord]) -> Result<()> {
        if links.is_empty() {
            return Ok(());
        }
        let mut statements = Vec::with_capacity(links.len());
        for (i, _) in links.iter().enumerate() {
            statements.push(format!(
                "RELATE $from{i}->discovered->$to{i} SET `group` = $group{i}, anchor_text = $anchor_text{i}, discovered_at = $discovered_at{i}"
            ));
        }
        let sql = statements.join(";");
        let mut query = self.query(&sql);
        for (i, link) in links.iter().enumerate() {
            query = query.bind((format!("from{i}"), link.from_page.clone()));
            query = query.bind((format!("to{i}"), link.to_page.clone()));
            query = query.bind((format!("group{i}"), link.group.clone()));
            query = query.bind((format!("anchor_text{i}"), link.anchor_text.clone()));
            query = query.bind((format!("discovered_at{i}"), link.discovered_at));
        }
        let mut response = query.await?;
        // Retry semantics: a duplicate edge (unique idx_discovered_unique) is a
        // successful no-op — the relation already exists. Any other statement
        // error fails the call.
        let errors = response.take_errors();
        let real_errors: Vec<String> = errors
            .values()
            .map(|e| e.to_string())
            .filter(|m| !m.contains("idx_discovered_unique"))
            .collect();
        if !real_errors.is_empty() {
            return Err(anyhow::anyhow!(
                "insert_discovered failed: {}",
                real_errors.join("; ")
            ));
        }
        Ok(())
    }

    /// Update the structured metadata for a page by URL and group.
    pub async fn update_page_meta(
        &self,
        group: &str,
        url: &str,
        meta: Option<serde_json::Value>,
    ) -> Result<()> {
        let response = self
            .query("UPDATE $id SET meta = $meta")
            .bind(("id", super::ids::page_id(group, url)))
            .bind(("meta", meta))
            .await?;
        response.check()?;
        Ok(())
    }

    /// Refresh crawled_at for an unchanged page (no content/chunk writes).
    pub async fn touch_page(&self, group: &str, url: &str) -> Result<()> {
        let response = self
            .query("UPDATE $id SET crawled_at = time::now()")
            .bind(("id", super::ids::page_id(group, url)))
            .await?;
        response.check()?;
        Ok(())
    }

    /// Delete a page record and everything attached to it. Used to remove
    /// redirect ghosts (a stale old-URL record left behind when a page now
    /// resolves to a different canonical URL). Chunks cascade via the
    /// `REFERENCE ON DELETE CASCADE` on `chunk.page`; `discovered` has no
    /// reference clause, so its edges are removed explicitly first.
    pub async fn delete_page(&self, group: &str, url: &str) -> Result<()> {
        let id = super::ids::page_id(group, url);
        let response = self
            .query("DELETE discovered WHERE in = $id OR out = $id; DELETE $id;")
            .bind(("id", id))
            .await?;
        response.check()?;
        Ok(())
    }

    pub async fn delete_crawl_url(&self, group: &str, url: &str) -> Result<()> {
        let id = super::ids::crawl_url_id(group, url);
        let response = self.query("DELETE $id").bind(("id", id)).await?;
        response.check()?;
        Ok(())
    }

    /// Every attempted URL gets a durable record with diagnostics.
    pub async fn upsert_crawl_urls(
        &self,
        group: &str,
        job: Option<&surrealdb::types::RecordId>,
        results: &[crate::output::CrawlResult],
        page_ids: &std::collections::HashMap<String, surrealdb::types::RecordId>,
    ) -> Result<()> {
        if results.is_empty() {
            return Ok(());
        }
        let mut statements = Vec::with_capacity(results.len());
        for (i, _) in results.iter().enumerate() {
            statements.push(format!(
                "UPSERT $id{i} SET `group` = $group{i}, url = $url{i}, \
                 depth = $depth{i}, http_status = $status{i}, error = $error{i}, \
                 filter_reason = $filter_reason{i}, failure_category = $failure_category{i}, \
                 backend = $backend{i}, index_status = $index_status{i}, page = $page{i}, \
                 job = $job{i}, last_seen = time::now(); \
                 CREATE crawl_url_attempt:ulid() SET `group` = $group{i}, url = $url{i}, \
                 requested_url = $requested_url{i}, depth = $depth{i}, http_status = $status{i}, \
                 error = $error{i}, filter_reason = $filter_reason{i}, \
                 failure_category = $failure_category{i}, backend = $backend{i}, \
                 index_status = $index_status{i}, page = $page{i}, job = $job{i}, \
                 attempted_at = time::now()"
            ));
        }
        let sql = statements.join(";");
        let mut query = self.query(&sql);
        for (i, r) in results.iter().enumerate() {
            let status = r.status().to_string();
            query = query
                .bind((format!("id{i}"), super::ids::crawl_url_id(group, &r.url)))
                .bind((format!("group{i}"), group.to_string()))
                .bind((format!("url{i}"), r.url.clone()))
                .bind((
                    format!("requested_url{i}"),
                    (!r.requested_url.is_empty()).then(|| r.requested_url.clone()),
                ))
                .bind((format!("depth{i}"), r.depth as i64))
                .bind((format!("status{i}"), r.http_status.map(|s| s as i64)))
                .bind((format!("error{i}"), r.error.clone()))
                .bind((format!("filter_reason{i}"), r.filter_reason.clone()))
                .bind((
                    format!("failure_category{i}"),
                    r.error
                        .as_deref()
                        .map(|error| super::failures::category(error).as_str().to_string()),
                ))
                .bind((
                    format!("backend{i}"),
                    r.backend.clone().or_else(|| Some("unknown".to_string())),
                ))
                .bind((format!("index_status{i}"), status))
                .bind((format!("page{i}"), page_ids.get(&r.url).cloned()))
                .bind((format!("job{i}"), job.cloned()));
        }
        let response = query.await?;
        response.check()?;
        Ok(())
    }

    /// Create a crawl_job record (status running) and return its ID.
    /// ULID key keeps job history time-sorted.
    pub async fn begin_crawl_job(
        &self,
        group: &str,
        seed_url: &str,
    ) -> Result<surrealdb::types::RecordId> {
        let mut resp = self
            .query(
                "CREATE crawl_job:ulid() SET `group` = $group, seed_url = $seed_url, \
                 status = 'running'",
            )
            .bind(("group", group.to_string()))
            .bind(("seed_url", seed_url.to_string()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        raw.into_iter()
            .next()
            .and_then(|v| v["id"].as_str().map(|s| s.to_string()))
            .and_then(|s| surrealdb::types::RecordId::parse_simple(&s).ok())
            .ok_or_else(|| anyhow::anyhow!("crawl_job id missing after create"))
    }

    /// Mark a crawl_job finished with final counts.
    pub async fn finish_crawl_job(
        &self,
        job: &surrealdb::types::RecordId,
        stats: crate::output::JobStats,
    ) -> Result<()> {
        let response = self
            .query(
                "UPDATE $job SET status = $status, finished_at = time::now(), \
                 total = $total, successful = $successful, unchanged = $unchanged, \
                 filtered = $filtered, errors = $errors",
            )
            .bind(("job", job.clone()))
            .bind((
                "status",
                if stats.failed { "failed" } else { "completed" }.to_string(),
            ))
            .bind(("total", stats.total as i64))
            .bind(("successful", stats.successful as i64))
            .bind(("unchanged", stats.unchanged as i64))
            .bind(("filtered", stats.filtered as i64))
            .bind(("errors", stats.errors as i64))
            .await?;
        response.check()?;
        Ok(())
    }
}

#[cfg(feature = "embeddings")]
use chrono::DateTime;
#[cfg(feature = "embeddings")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "embeddings")]
use surrealdb::types::{RecordId, SurrealValue};

#[cfg(feature = "embeddings")]
#[derive(Debug, Clone, Serialize, Deserialize, SurrealValue)]
#[surreal(crate = "surrealdb::types")]
struct ChunkStageRecord {
    group: String,
    page: RecordId,
    generation: String,
    chunk_index: i32,
    chunk_text: String,
    heading_path: Vec<String>,
    embedding: Vec<f32>,
    model: String,
    dimensions: i32,
    created_at: DateTime<Utc>,
}

#[cfg(feature = "embeddings")]
const CHUNK_STAGE_INSERT_SQL: &str = "FOR $i IN array::range(0, array::len($records)) { CREATE chunk_stage:ulid() CONTENT $records[$i]; }";

#[cfg(feature = "embeddings")]
const CHUNK_STAGE_COMMIT_SQL: &str = "BEGIN;
    DELETE chunk:[$page_id, $new_len]..=[$page_id, $max];
    FOR $row IN (SELECT `group`, page, chunk_index, chunk_text, heading_path,
        embedding, model, dimensions, created_at FROM chunk_stage
        WHERE page = $page_id AND generation = $generation ORDER BY chunk_index) {
        UPSERT chunk:[$page_id, $row.chunk_index] MERGE $row;
    };
    DELETE chunk_stage WHERE page = $page_id AND generation = $generation;
    COMMIT;";

#[cfg(feature = "embeddings")]
const CHUNK_STAGE_BATCH_SIZE: usize = 100;
#[cfg(feature = "embeddings")]
const MAX_ATOMIC_CHUNK_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

/// Bulk chunk upsert: zip a native `$ids` array with a native `$records`
/// array server-side (one statement + two bound arrays, not N statements).
/// MERGE applies the chunk fields; the record ID comes from `$ids[$i]`.
#[cfg(feature = "embeddings")]
const CHUNK_UPSERT_SQL: &str =
    "FOR $i IN array::range(0, array::len($records)) { UPSERT $ids[$i] MERGE $records[$i]; }";

/// Compound chunk IDs (`chunk:[page_id, chunk_index]`) for a batch, in order.
#[cfg(feature = "embeddings")]
fn chunk_ids(chunks: &[crate::db::models::ChunkRecord]) -> Vec<surrealdb::types::RecordId> {
    chunks
        .iter()
        .map(|c| super::ids::chunk_id(&c.page, c.chunk_index as i64))
        .collect()
}

#[cfg(feature = "embeddings")]
fn chunk_payload_bytes(chunks: &[crate::db::models::ChunkRecord]) -> usize {
    chunks
        .iter()
        .map(|chunk| {
            chunk.chunk_text.len()
                + chunk.embedding.len() * std::mem::size_of::<f32>()
                + chunk
                    .heading_path
                    .iter()
                    .map(|heading| heading.len())
                    .sum::<usize>()
                + 256
        })
        .sum()
}

#[cfg(feature = "embeddings")]
impl DbClient {
    /// Insert chunks for a page, batched in groups of 500 to avoid
    /// SurrealDB HNSW index thrashing. Every chunk is inserted — nothing
    /// is silently dropped.
    pub async fn insert_chunks(&self, chunks: &[crate::db::models::ChunkRecord]) -> Result<()> {
        const MAX_PER_BATCH: usize = 500;
        for batch in chunks.chunks(MAX_PER_BATCH) {
            self.insert_chunk_batch(batch).await?;
        }
        Ok(())
    }

    async fn insert_chunk_batch(&self, chunks: &[crate::db::models::ChunkRecord]) -> Result<()> {
        if chunks.is_empty() {
            return Ok(());
        }
        let query = self
            .query(CHUNK_UPSERT_SQL)
            .bind(("ids", chunk_ids(chunks)))
            .bind(("records", chunks.to_vec()));
        let response = tokio::time::timeout(std::time::Duration::from_secs(120), query)
            .await
            .map_err(|_| {
                crate::Error::InvalidInput("chunk insert timed out after 120s".into())
            })??;
        response.check()?;
        Ok(())
    }

    /// Delete all chunks for a specific page.
    ///
    /// Chunk IDs are `chunk:[page_id, chunk_index]`, so this is a prefix
    /// range delete over the primary key — no secondary index needed.
    pub async fn delete_chunks_for_page(&self, page_id: &surrealdb::types::RecordId) -> Result<()> {
        let response = self
            .query("DELETE chunk:[$page_id, 0]..=[$page_id, $max]")
            .bind(("page_id", page_id.clone()))
            .bind(("max", i64::MAX))
            .await?;
        response.check()?;
        Ok(())
    }

    /// Atomically replace all chunks for a page in a single transaction.
    /// A failed insert preserves the previous generation.
    ///
    /// Only the stale tail (`new_len..`) is deleted; chunks `0..new_len` are
    /// upserted in place (S-7), avoiding a full delete+reinsert of every chunk.
    pub async fn replace_chunks_for_page(
        &self,
        page_id: &surrealdb::types::RecordId,
        chunks: &[crate::db::models::ChunkRecord],
    ) -> Result<()> {
        if chunks.is_empty() {
            return self.delete_chunks_for_page(page_id).await;
        }
        if chunk_payload_bytes(chunks) <= MAX_ATOMIC_CHUNK_PAYLOAD_BYTES {
            return self.replace_chunks_atomically(page_id, chunks).await;
        }
        let generation = format!("{}", chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0));
        if let Err(error) = self.stage_chunks(&generation, chunks).await {
            let _ = self.delete_chunk_stage(page_id, &generation).await;
            return Err(error);
        }
        let result = self
            .commit_staged_chunks(page_id, &generation, chunks.len())
            .await;
        if result.is_err() {
            let _ = self.delete_chunk_stage(page_id, &generation).await;
        }
        result
    }

    async fn replace_chunks_atomically(
        &self,
        page_id: &surrealdb::types::RecordId,
        chunks: &[crate::db::models::ChunkRecord],
    ) -> Result<()> {
        let sql = format!(
            "BEGIN;
             DELETE chunk:[$page_id, $new_len]..=[$page_id, $max];
             {CHUNK_UPSERT_SQL};
             COMMIT;"
        );
        let query = self
            .query(&sql)
            .bind(("page_id", page_id.clone()))
            .bind(("new_len", chunks.len() as i64))
            .bind(("max", i64::MAX))
            .bind(("ids", chunk_ids(chunks)))
            .bind(("records", chunks.to_vec()));
        let response = tokio::time::timeout(std::time::Duration::from_secs(120), query)
            .await
            .map_err(|_| {
                crate::Error::InvalidInput("chunk replacement timed out after 120s".into())
            })??;
        response.check()?;
        Ok(())
    }

    async fn stage_chunks(
        &self,
        generation: &str,
        chunks: &[crate::db::models::ChunkRecord],
    ) -> Result<()> {
        let records: Vec<ChunkStageRecord> = chunks
            .iter()
            .map(|chunk| ChunkStageRecord {
                group: chunk.group.clone(),
                page: chunk.page.clone(),
                generation: generation.to_string(),
                chunk_index: chunk.chunk_index,
                chunk_text: chunk.chunk_text.clone(),
                heading_path: chunk.heading_path.clone(),
                embedding: chunk.embedding.clone(),
                model: chunk.model.clone(),
                dimensions: chunk.dimensions,
                created_at: chunk.created_at,
            })
            .collect();
        for batch in records.chunks(CHUNK_STAGE_BATCH_SIZE) {
            let query = self
                .query(CHUNK_STAGE_INSERT_SQL)
                .bind(("records", batch.to_vec()));
            let response = tokio::time::timeout(std::time::Duration::from_secs(120), query)
                .await
                .map_err(|_| {
                    crate::Error::InvalidInput("chunk staging timed out after 120s".into())
                })??;
            response.check()?;
        }
        Ok(())
    }

    async fn commit_staged_chunks(
        &self,
        page_id: &surrealdb::types::RecordId,
        generation: &str,
        new_len: usize,
    ) -> Result<()> {
        let query = self
            .query(CHUNK_STAGE_COMMIT_SQL)
            .bind(("page_id", page_id.clone()))
            .bind(("generation", generation.to_string()))
            .bind(("new_len", new_len as i64))
            .bind(("max", i64::MAX));
        let response = tokio::time::timeout(std::time::Duration::from_secs(600), query)
            .await
            .map_err(|_| {
                crate::Error::InvalidInput("staged chunk commit timed out after 600s".into())
            })??;
        response.check()?;
        Ok(())
    }

    async fn delete_chunk_stage(
        &self,
        page_id: &surrealdb::types::RecordId,
        generation: &str,
    ) -> Result<()> {
        let response = self
            .query("DELETE chunk_stage WHERE page = $page_id AND generation = $generation")
            .bind(("page_id", page_id.clone()))
            .bind(("generation", generation.to_string()))
            .await?;
        response.check()?;
        Ok(())
    }

    pub async fn mark_page_chunk_failure(
        &self,
        page_id: &surrealdb::types::RecordId,
        error: &str,
    ) -> Result<()> {
        let response = self
            .query(
                "UPDATE $page_id SET pipeline_version = 'reindex-required'; \
                 UPDATE crawl_url SET index_status = 'failed', error = $error \
                 WHERE page = $page_id",
            )
            .bind(("page_id", page_id.clone()))
            .bind(("error", error.to_string()))
            .await?;
        response.check()?;
        Ok(())
    }

    pub async fn mark_page_for_reindex(&self, group: &str, url: &str) -> Result<()> {
        let page_id = super::ids::page_id(group, url);
        let response = self
            .query(
                "UPDATE $page_id SET pipeline_version = 'reindex-required'; \
                 UPDATE crawl_url SET index_status = 'failed', error = 'reindex requested' \
                 WHERE page = $page_id",
            )
            .bind(("page_id", page_id))
            .await?;
        response.check()?;
        Ok(())
    }

    pub async fn prune_crawl_attempts(&self, group: &str, older_than_days: i64) -> Result<usize> {
        let before = Utc::now() - chrono::Duration::days(older_than_days.max(0));
        let mut response = self
            .query(
                "SELECT count() AS count FROM crawl_url_attempt \
                 WHERE `group` = $group AND attempted_at < $before GROUP ALL",
            )
            .bind(("group", group.to_string()))
            .bind(("before", before))
            .await?;
        let rows: Vec<serde_json::Value> = response.take(0)?;
        let count = rows
            .first()
            .and_then(|row| row["count"].as_u64())
            .unwrap_or(0) as usize;
        let response = self
            .query("DELETE crawl_url_attempt WHERE `group` = $group AND attempted_at < $before")
            .bind(("group", group.to_string()))
            .bind(("before", before))
            .await?;
        response.check()?;
        Ok(count)
    }

    /// Ensure the HNSW vector index matches the expected dimension.
    pub async fn ensure_embeddings_index(&self, dimension: usize) -> Result<()> {
        super::schema::ensure_hnsw_index(self, dimension).await
    }
}
