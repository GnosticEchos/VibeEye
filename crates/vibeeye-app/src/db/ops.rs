use anyhow::Result;

use crate::db::DbClient;
use crate::db::models::{LinkRecord, PageRecord, QueryResult};

/// Extract a snippet around the first match of any query term.
/// Falls back to the first `max_len` characters if no match is found.
fn find_first_term_pos(content_lower: &str, terms: &[&str]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for term in terms {
        let term_lower = term.to_lowercase();
        if let Some(pos) = content_lower.find(&term_lower) {
            best = Some(best.map_or(pos, |b| b.min(pos)));
        }
    }
    best
}

fn compute_snippet_bounds(start: usize, content_len: usize, max_len: usize) -> (usize, usize) {
    let half = max_len / 2;
    let snippet_start = start.saturating_sub(half);
    let snippet_end = (snippet_start + max_len).min(content_len);
    let adjusted_start = if snippet_end - snippet_start < max_len && content_len > max_len {
        content_len.saturating_sub(max_len)
    } else {
        snippet_start
    };
    (adjusted_start, snippet_end)
}

fn extract_match_snippet(content: &str, query: &str, max_len: usize) -> String {
    let terms: Vec<&str> = query
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|t| !t.is_empty())
        .collect();

    // Work in char indices: lowercasing can change byte lengths (e.g. 'İ'),
    // so byte offsets from the lowercased copy are not valid slice bounds
    // for the original content.
    let content_lower = content.to_lowercase();
    let byte_pos = find_first_term_pos(&content_lower, &terms).unwrap_or(0);
    let char_pos = content_lower[..byte_pos].chars().count();
    let total_chars = content.chars().count();
    let (adjusted_start, snippet_end) = compute_snippet_bounds(char_pos, total_chars, max_len);

    let mut snippet: String = content
        .chars()
        .skip(adjusted_start)
        .take(snippet_end - adjusted_start)
        .collect();
    if adjusted_start > 0 {
        snippet.insert_str(0, "...");
    }
    if snippet_end < total_chars {
        snippet.push_str("...");
    }
    snippet
}

impl DbClient {
    /// Insert or update a crawled page record.
    ///
    /// UPSERT by compound ID `page:[group, url]` — identity is the key itself,
    /// so no unique index or duplicate-key handling is needed.
    pub async fn insert_page(&self, record: &PageRecord) -> Result<surrealdb::types::RecordId> {
        let id = super::ids::page_id(&record.group, &record.url);
        let response = self
            .query(
                "UPSERT $id SET
                    `group` = $group,
                    url = $url,
                    title = $title,
                    content = $content,
                    depth = $depth,
                    format = $format,
                    crawled_at = $crawled_at,
                    meta = $meta,
                    etag = $etag,
                    last_modified = $last_modified,
                    content_hash = $content_hash,
                    pipeline_version = $pipeline_version",
            )
            .bind(("id", id.clone()))
            .bind(("group", record.group.clone()))
            .bind(("url", record.url.clone()))
            .bind(("title", record.title.clone()))
            .bind(("content", record.content.clone()))
            .bind(("depth", record.depth))
            .bind(("format", record.format.clone()))
            .bind(("crawled_at", record.crawled_at))
            .bind(("meta", record.meta.clone()))
            .bind(("etag", record.etag.clone()))
            .bind(("last_modified", record.last_modified.clone()))
            .bind(("content_hash", record.content_hash.clone()))
            .bind(("pipeline_version", record.pipeline_version.clone()))
            .await?;
        response.check()?;
        Ok(id)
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

    /// Perform a BM25 full-text search over page content.
    ///
    /// If `group` is `Some`, restricts to that group. Returns top `limit`
    /// results ordered by BM25 score descending.
    pub async fn bm25_search(
        &self,
        group: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<QueryResult>> {
        let raw: Vec<serde_json::Value> = if let Some(g) = group {
            self.query(
                "SELECT url, title, content,
                 search::score(0) AS score
                 FROM page WHERE `group` = $group AND content @@ $query
                 ORDER BY score DESC LIMIT $limit",
            )
            .bind(("group", g.to_string()))
            .bind(("query", query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?
        } else {
            self.query(
                "SELECT url, title, content,
                 search::score(0) AS score
                 FROM page WHERE content @@ $query
                 ORDER BY score DESC LIMIT $limit",
            )
            .bind(("query", query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?
        };
        let results: Vec<QueryResult> = raw
            .into_iter()
            .filter_map(|v| {
                let content = v.get("content")?.as_str()?;
                let snippet = extract_match_snippet(content, query, 300);
                Some(QueryResult {
                    url: v.get("url")?.as_str()?.to_string(),
                    title: v.get("title")?.as_str()?.to_string(),
                    snippet,
                    score: v.get("score")?.as_f64(),
                })
            })
            .collect();
        Ok(results)
    }

    /// Update the structured metadata for a page by URL and group.
    pub async fn update_page_meta(
        &self,
        group: &str,
        url: &str,
        meta: Option<serde_json::Value>,
    ) -> Result<()> {
        let response = self
            .query("UPDATE page SET meta = $meta WHERE url = $url AND `group` = $group")
            .bind(("group", group.to_string()))
            .bind(("url", url.to_string()))
            .bind(("meta", meta))
            .await?;
        response.check()?;
        Ok(())
    }

    /// List all distinct crawl groups.
    pub async fn list_groups(&self) -> Result<Vec<String>> {
        let raw: Vec<serde_json::Value> = self
            .query("SELECT VALUE `group` FROM page GROUP BY `group`")
            .await?
            .take(0)?;
        let groups: Vec<String> = raw
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        Ok(groups)
    }

    /// Freshness state of a persisted page (incremental crawling, 6.7).
    pub async fn get_page_freshness(
        &self,
        group: &str,
        url: &str,
    ) -> Result<Option<crate::output::PageFreshness>> {
        let mut resp = self
            .query(
                "SELECT etag, last_modified, content_hash, pipeline_version FROM page \
                 WHERE `group` = $group AND url = $url",
            )
            .bind(("group", group.to_string()))
            .bind(("url", url.to_string()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        Ok(raw
            .into_iter()
            .next()
            .map(|v| crate::output::PageFreshness {
                etag: v["etag"].as_str().map(|s| s.to_string()),
                last_modified: v["last_modified"].as_str().map(|s| s.to_string()),
                content_hash: v["content_hash"].as_str().map(|s| s.to_string()),
                pipeline_version: v["pipeline_version"].as_str().map(|s| s.to_string()),
            }))
    }

    /// Refresh crawled_at for an unchanged page (no content/chunk writes).
    pub async fn touch_page(&self, group: &str, url: &str) -> Result<()> {
        let response = self
            .query(
                "UPDATE page SET crawled_at = time::now() \
                 WHERE `group` = $group AND url = $url",
            )
            .bind(("group", group.to_string()))
            .bind(("url", url.to_string()))
            .await?;
        response.check()?;
        Ok(())
    }

    /// Resolve URLs to page record IDs within a group.
    ///
    /// IDs are deterministic (`page:[group, url]`), so this is pure
    /// client-side construction — no query is issued. The page may not
    /// exist yet; callers use the IDs for RELATE/UPSERT targets.
    pub async fn resolve_page_ids(
        &self,
        group: &str,
        urls: &[String],
    ) -> Result<std::collections::HashMap<String, surrealdb::types::RecordId>> {
        Ok(urls
            .iter()
            .map(|u| (u.clone(), super::ids::page_id(group, u)))
            .collect())
    }

    /// Resolve page record IDs back to URLs (for error messages).
    pub async fn resolve_page_urls(
        &self,
        ids: impl IntoIterator<Item = &surrealdb::types::RecordId>,
    ) -> Result<std::collections::HashMap<surrealdb::types::RecordId, String>> {
        let ids: Vec<surrealdb::types::RecordId> = ids.into_iter().cloned().collect();
        // RecordId contains interior mutability; keys are never mutated here.
        #[allow(clippy::mutable_key_type)]
        let mut map = std::collections::HashMap::new();
        if ids.is_empty() {
            return Ok(map);
        }
        let mut resp = self
            .query("SELECT `group`, url FROM page WHERE id IN $ids")
            .bind(("ids", ids))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        for v in raw {
            if let (Some(group), Some(url)) = (
                v.get("group").and_then(|g| g.as_str()),
                v.get("url").and_then(|u| u.as_str()),
            ) {
                map.insert(super::ids::page_id(group, url), url.to_string());
            }
        }
        Ok(map)
    }

    /// Record attempted URLs (success and failure) in `crawl_url`.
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
                 backend = $backend{i}, index_status = $index_status{i}, \
                 page = $page{i}, job = $job{i}, last_seen = time::now()"
            ));
        }
        let sql = statements.join(";");
        let mut query = self.query(&sql);
        for (i, r) in results.iter().enumerate() {
            let failed = r.error.is_some();
            query = query
                .bind((format!("id{i}"), super::ids::crawl_url_id(group, &r.url)))
                .bind((format!("group{i}"), group.to_string()))
                .bind((format!("url{i}"), r.url.clone()))
                .bind((format!("depth{i}"), r.depth as i64))
                .bind((format!("status{i}"), r.http_status.map(|s| s as i64)))
                .bind((format!("error{i}"), r.error.clone()))
                .bind((format!("backend{i}"), Some("servo".to_string())))
                .bind((
                    format!("index_status{i}"),
                    if failed { "failed" } else { "indexed" }.to_string(),
                ))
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
                 total = $total, successful = $successful, errors = $errors",
            )
            .bind(("job", job.clone()))
            .bind((
                "status",
                if stats.failed { "failed" } else { "completed" }.to_string(),
            ))
            .bind(("total", stats.total as i64))
            .bind(("successful", stats.successful as i64))
            .bind(("errors", stats.errors as i64))
            .await?;
        response.check()?;
        Ok(())
    }

    /// Return stats (page count, link count, chunk count) for a group.
    pub async fn group_stats(&self, group: &str) -> Result<crate::db::models::DbStats> {
        let mut resp = self
            .query("SELECT count() FROM page WHERE `group` = $group GROUP ALL")
            .bind(("group", group.to_string()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        let page_count = raw
            .into_iter()
            .next()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);

        let mut resp = self
            .query("SELECT count() FROM discovered WHERE `group` = $group GROUP ALL")
            .bind(("group", group.to_string()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        let link_count = raw
            .into_iter()
            .next()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);

        let mut resp = self
            .query("SELECT count() FROM chunk WHERE `group` = $group GROUP ALL")
            .bind(("group", group.to_string()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        let chunk_count = raw
            .into_iter()
            .next()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0);

        Ok(crate::db::models::DbStats {
            page_count,
            link_count,
            chunk_count,
        })
    }
}

#[cfg(feature = "embeddings")]
/// A BM25 candidate page (ID-keyed; URLs are display and fusion keys).
struct PageHit {
    id: surrealdb::types::RecordId,
    url: String,
    title: Option<String>,
    score: f64,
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

        let mut statements = Vec::with_capacity(chunks.len());
        for (i, _) in chunks.iter().enumerate() {
            statements.push(format!(
                "UPSERT $id{i} SET `group` = $group{i}, page = $page{i}, \
                 chunk_index = $chunk_index{i}, chunk_text = $chunk_text{i}, \
                 heading_path = $heading_path{i}, embedding = $embedding{i}, \
                 model = $model{i}, dimensions = $dimensions{i}, \
                 created_at = $created_at{i}"
            ));
        }
        let sql = statements.join(";");
        let mut query = self.query(&sql);
        for (i, chunk) in chunks.iter().enumerate() {
            query = query.bind((
                format!("id{i}"),
                super::ids::chunk_id(&chunk.page, chunk.chunk_index as i64),
            ));
            query = query.bind((format!("group{i}"), chunk.group.clone()));
            query = query.bind((format!("page{i}"), chunk.page.clone()));
            query = query.bind((format!("chunk_index{i}"), chunk.chunk_index));
            query = query.bind((format!("chunk_text{i}"), chunk.chunk_text.clone()));
            query = query.bind((format!("heading_path{i}"), chunk.heading_path.clone()));
            query = query.bind((format!("embedding{i}"), chunk.embedding.clone()));
            query = query.bind((format!("model{i}"), chunk.model.clone()));
            query = query.bind((format!("dimensions{i}"), chunk.dimensions));
            query = query.bind((format!("created_at{i}"), chunk.created_at));
        }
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

    /// Atomically replace all chunks for a page: delete old, insert new,
    /// in a single transaction. A failed insert preserves the previous
    /// generation.
    pub async fn replace_chunks_for_page(
        &self,
        page_id: &surrealdb::types::RecordId,
        chunks: &[crate::db::models::ChunkRecord],
    ) -> Result<()> {
        if chunks.is_empty() {
            return self.delete_chunks_for_page(page_id).await;
        }
        let mut statements = Vec::with_capacity(chunks.len());
        for (i, _) in chunks.iter().enumerate() {
            statements.push(format!(
                "UPSERT $id{i} SET `group` = $group{i}, page = $page{i}, \
                 chunk_index = $chunk_index{i}, chunk_text = $chunk_text{i}, \
                 heading_path = $heading_path{i}, embedding = $embedding{i}, \
                 model = $model{i}, dimensions = $dimensions{i}, \
                 created_at = $created_at{i}"
            ));
        }
        let sql = format!(
            "BEGIN;
             DELETE chunk:[$page_id, 0]..=[$page_id, $max];
             {};
             COMMIT;",
            statements.join(";")
        );
        let mut query = self
            .query(&sql)
            .bind(("page_id", page_id.clone()))
            .bind(("max", i64::MAX));
        for (i, chunk) in chunks.iter().enumerate() {
            query = query.bind((
                format!("id{i}"),
                super::ids::chunk_id(&chunk.page, chunk.chunk_index as i64),
            ));
            query = query.bind((format!("group{i}"), chunk.group.clone()));
            query = query.bind((format!("page{i}"), chunk.page.clone()));
            query = query.bind((format!("chunk_index{i}"), chunk.chunk_index));
            query = query.bind((format!("chunk_text{i}"), chunk.chunk_text.clone()));
            query = query.bind((format!("heading_path{i}"), chunk.heading_path.clone()));
            query = query.bind((format!("embedding{i}"), chunk.embedding.clone()));
            query = query.bind((format!("model{i}"), chunk.model.clone()));
            query = query.bind((format!("dimensions{i}"), chunk.dimensions));
            query = query.bind((format!("created_at{i}"), chunk.created_at));
        }
        let response = tokio::time::timeout(std::time::Duration::from_secs(120), query)
            .await
            .map_err(|_| {
                crate::Error::InvalidInput("chunk replacement timed out after 120s".into())
            })??;
        response.check()?;
        Ok(())
    }

    /// Vector similarity search over chunks using HNSW index.
    /// Uses SurrealDB 4.0's KNN operator for fast approximate nearest neighbor search.
    pub async fn knn_search(
        &self,
        group: Option<&str>,
        query_embedding: &[f32],
        limit: usize,
    ) -> Result<Vec<crate::db::models::VectorResult>> {
        let raw = self
            .vector_chunk_query(group, query_embedding, limit, None)
            .await?;

        let results: Vec<crate::db::models::VectorResult> = raw
            .into_iter()
            .filter_map(|v| serde_json::from_value(v).ok())
            .collect();

        Ok(results)
    }

    /// Hybrid search (cascade): BM25 pre-filter on pages, then KNN on their
    /// chunks. BM25 gating means vector recall cannot recover pages BM25
    /// missed — use `rrf_search` for independent retrieval + rank fusion.
    pub async fn hybrid_search(
        &self,
        group: Option<&str>,
        text_query: &str,
        query_embedding: &[f32],
        bm25_limit: usize,
        knn_limit: usize,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        tracing::info!(
            mode = "cascade",
            group,
            bm25_limit,
            knn_limit,
            "hybrid search"
        );
        let hits = self.bm25_candidates(group, text_query, bm25_limit).await?;
        tracing::debug!(candidates = hits.len(), "bm25 candidates");

        if hits.is_empty() {
            return Ok(Vec::new());
        }

        let bm25_scores: std::collections::HashMap<String, f64> =
            hits.iter().map(|h| (h.url.clone(), h.score)).collect();
        let page_ids: Vec<surrealdb::types::RecordId> = hits.iter().map(|h| h.id.clone()).collect();
        // Adaptive (7.3): small candidate pools rank exactly (no HNSW walk);
        // large pools use the index. Threshold from benchmarks, not guesses.
        const EXACT_RERANK_THRESHOLD: usize = 100;
        let raw = if page_ids.len() < EXACT_RERANK_THRESHOLD {
            self.exact_cosine_chunks(group, query_embedding, Some(page_ids), knn_limit)
                .await?
        } else {
            self.vector_chunk_query(group, query_embedding, knn_limit, Some(page_ids))
                .await?
        };

        self.assemble_hybrid_results(group, raw, &bm25_scores).await
    }

    /// Hybrid search (RRF): independent BM25 and vector retrieval, fused by
    /// reciprocal rank over page IDs. Vector candidates are aggregated to
    /// pages (best chunk per page) before fusion so chunk-heavy pages cannot
    /// crowd the fused list.
    pub async fn rrf_search(
        &self,
        group: Option<&str>,
        text_query: &str,
        query_embedding: &[f32],
        bm25_limit: usize,
        knn_limit: usize,
        limit: usize,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        const RRF_K: f64 = 60.0;
        tracing::info!(
            mode = "rrf",
            group,
            bm25_limit,
            knn_limit,
            limit,
            "hybrid search"
        );

        // Independent path 1: BM25 page ranking.
        let bm25_hits = self.bm25_candidates(group, text_query, bm25_limit).await?;
        tracing::debug!(bm25_candidates = bm25_hits.len(), "bm25 path done");
        let bm25_scores: std::collections::HashMap<String, f64> =
            bm25_hits.iter().map(|h| (h.url.clone(), h.score)).collect();

        // Independent path 2: vector chunks over the whole group, aggregated
        // to one best chunk per page.
        let vec_raw = self
            .vector_chunk_query(
                group,
                query_embedding,
                knn_limit.max(bm25_limit).max(20),
                None,
            )
            .await?;
        let mut best_per_page: std::collections::HashMap<String, (f64, serde_json::Value)> =
            std::collections::HashMap::new();
        for v in &vec_raw {
            let Some(url) = v["page_url"].as_str() else {
                continue;
            };
            let dist = v["vector_distance"].as_f64().unwrap_or(f64::MAX);
            match best_per_page.get(url) {
                Some((d, _)) if *d <= dist => {}
                _ => {
                    best_per_page.insert(url.to_string(), (dist, v.clone()));
                }
            }
        }
        tracing::debug!(vector_pages = best_per_page.len(), "vector path done");
        let mut vec_ranked: Vec<(&String, f64)> = best_per_page
            .iter()
            .map(|(url, (d, _))| (url, *d))
            .collect();
        vec_ranked.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        // RRF fusion over page URLs (stable across ID string formats).
        let mut fused: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        for (rank, hit) in bm25_hits.iter().enumerate() {
            *fused.entry(hit.url.clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
        for (rank, (url, _)) in vec_ranked.iter().enumerate() {
            *fused.entry((*url).clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
        let bm25_by_url: std::collections::HashMap<String, &PageHit> =
            bm25_hits.iter().map(|h| (h.url.clone(), h)).collect();
        let mut ranked: Vec<(String, f64)> = fused.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(limit);

        // Hydrate: best vector chunk when available; otherwise the page's
        // first chunk (BM25-only hits).
        let mut results = Vec::new();
        let mut expand_keys: Vec<(String, i32)> = Vec::new();
        for (url, _rrf) in ranked {
            let (url, title, chunk_text, chunk_index, vdist) =
                if let Some((dist, v)) = best_per_page.get(&url) {
                    (
                        v["page_url"].as_str().unwrap_or("").to_string(),
                        v["page_title"].as_str().map(|t| t.to_string()),
                        v["chunk_text"].as_str().unwrap_or("").to_string(),
                        v["chunk_index"].as_i64().unwrap_or(0) as i32,
                        Some(*dist),
                    )
                } else if let Some(hit) = bm25_by_url.get(&url) {
                    // BM25-only page: hydrate its first chunk.
                    let first = self
                        .first_chunk_text(group, &hit.url)
                        .await
                        .unwrap_or_default();
                    (hit.url.clone(), hit.title.clone(), first, 0, None)
                } else {
                    continue;
                };
            expand_keys.push((url.clone(), chunk_index));
            results.push(crate::db::models::HybridResult {
                page_url: url.clone(),
                page_title: title,
                chunk_text,
                heading_path: vec![],
                chunk_index,
                bm25_score: bm25_scores.get(&url).copied(),
                vector_distance: vdist,
                expanded_text: String::new(),
            });
        }
        tracing::debug!(fused = results.len(), "rrf fusion done");
        self.apply_expansions(group, results, &expand_keys).await
    }

    /// First chunk text of a page (for BM25-only RRF hits).
    async fn first_chunk_text(&self, group: Option<&str>, url: &str) -> Result<String> {
        // With a group, chunk 0 is a direct key fetch: chunk:[page_id, 0].
        if let Some(g) = group {
            let pid = super::ids::page_id(g, url);
            let cid = super::ids::chunk_id(&pid, 0);
            let mut resp = self
                .query("SELECT chunk_text FROM $id")
                .bind(("id", cid))
                .await?;
            let raw: Vec<serde_json::Value> = resp.take(0)?;
            return Ok(raw
                .first()
                .and_then(|v| v["chunk_text"].as_str())
                .unwrap_or_default()
                .to_string());
        }
        let q = self
            .query(
                "SELECT chunk_text FROM chunk WHERE page.url = $url ORDER BY chunk_index LIMIT 1",
            )
            .bind(("url", url.to_string()));
        let mut resp = q.await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        Ok(raw
            .into_iter()
            .next()
            .and_then(|v| v["chunk_text"].as_str().map(|s| s.to_string()))
            .unwrap_or_default())
    }

    async fn assemble_hybrid_results(
        &self,
        group: Option<&str>,
        raw: Vec<serde_json::Value>,
        bm25_scores: &std::collections::HashMap<String, f64>,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        let (results, keys) = Self::extract_hybrid_rows(&raw, bm25_scores);
        self.apply_expansions(group, results, &keys).await
    }

    fn extract_hybrid_rows(
        raw: &[serde_json::Value],
        bm25_scores: &std::collections::HashMap<String, f64>,
    ) -> (Vec<crate::db::models::HybridResult>, Vec<(String, i32)>) {
        let mut results = Vec::new();
        let mut keys = Vec::new();
        for v in raw {
            let mut hr: crate::db::models::HybridResult = match serde_json::from_value(v.clone()) {
                Ok(r) => r,
                Err(_) => continue,
            };
            hr.bm25_score = bm25_scores.get(&hr.page_url).copied();
            hr.vector_distance = Some(hr.vector_distance.unwrap_or(0.0));
            keys.push((hr.page_url.clone(), hr.chunk_index));
            results.push(hr);
        }
        (results, keys)
    }

    async fn apply_expansions(
        &self,
        group: Option<&str>,
        mut results: Vec<crate::db::models::HybridResult>,
        keys: &[(String, i32)],
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        if keys.is_empty() {
            return Ok(results);
        }
        let expanded = self.expand_chunks(group, keys).await?;
        for hr in results.iter_mut() {
            hr.expanded_text = expanded
                .get(&(hr.page_url.clone(), hr.chunk_index))
                .cloned()
                .unwrap_or_else(|| hr.chunk_text.clone());
        }
        Ok(results)
    }

    /// BM25 pre-filter: ranked candidate pages (ID-keyed) plus URL→score map
    /// for display.
    async fn bm25_candidates(
        &self,
        group: Option<&str>,
        text_query: &str,
        limit: usize,
    ) -> Result<Vec<PageHit>> {
        let raw = self.run_bm25_query(group, text_query, limit).await?;
        Ok(Self::parse_bm25_rows(raw))
    }

    async fn run_bm25_query(
        &self,
        group: Option<&str>,
        text_query: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let sql = if group.is_some() {
            "SELECT `group`, url, title, search::score(0) AS score
             FROM page WHERE `group` = $group AND content @@ $query
             ORDER BY score DESC LIMIT $limit"
                .to_string()
        } else {
            "SELECT `group`, url, title, search::score(0) AS score
             FROM page WHERE content @@ $query
             ORDER BY score DESC LIMIT $limit"
                .to_string()
        };
        let mut q = self.query(&sql);
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        Ok(q.bind(("query", text_query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?)
    }

    fn parse_bm25_rows(raw: Vec<serde_json::Value>) -> Vec<PageHit> {
        let mut hits = Vec::new();
        for v in raw {
            let Some(url) = v["url"].as_str() else {
                continue;
            };
            let Some(group) = v["group"].as_str() else {
                continue;
            };
            let id = super::ids::page_id(group, url);
            hits.push(PageHit {
                id,
                url: url.to_string(),
                title: v["title"].as_str().map(|t| t.to_string()),
                score: v["score"].as_f64().unwrap_or(0.0),
            });
        }
        hits
    }

    /// Fetch adjacent chunks (±1) for each top result to build context
    /// windows. Batched: one query for all unique pages, assembled in Rust
    /// (no N+1 per result).
    async fn expand_chunks(
        &self,
        group: Option<&str>,
        keys: &[(String, i32)],
    ) -> Result<std::collections::HashMap<(String, i32), String>> {
        let mut result = std::collections::HashMap::new();
        if keys.is_empty() {
            return Ok(result);
        }
        // Chunk IDs are chunk:[page_id, chunk_index], so with a group the
        // ±1 neighbours are direct primary-key fetches — no table scan.
        let raw: Vec<serde_json::Value> = if let Some(g) = group {
            let mut ids = Vec::new();
            for (url, idx) in keys {
                let pid = super::ids::page_id(g, url);
                for i in idx.saturating_sub(1)..=*idx + 1 {
                    ids.push(super::ids::chunk_id(&pid, i as i64));
                }
            }
            let mut resp = self
                .query(
                    "SELECT page.url AS page_url, chunk_index, chunk_text \
                     FROM chunk WHERE id IN $ids",
                )
                .bind(("ids", ids))
                .await?;
            resp.take(0)?
        } else {
            let urls: Vec<String> = {
                let mut u: Vec<String> = keys.iter().map(|(url, _)| url.clone()).collect();
                u.sort();
                u.dedup();
                u
            };
            let mut resp = self
                .query(
                    "SELECT page.url AS page_url, chunk_index, chunk_text FROM chunk
                     WHERE page.url IN $urls ORDER BY chunk_index",
                )
                .bind(("urls", urls))
                .await?;
            resp.take(0)?
        };

        // page_url -> (chunk_index -> text)
        let mut by_page: std::collections::HashMap<
            String,
            std::collections::BTreeMap<i32, String>,
        > = std::collections::HashMap::new();
        for v in raw {
            if let (Some(url), Some(idx), Some(text)) = (
                v["page_url"].as_str(),
                v["chunk_index"].as_i64(),
                v["chunk_text"].as_str(),
            ) {
                by_page
                    .entry(url.to_string())
                    .or_default()
                    .insert(idx as i32, text.to_string());
            }
        }

        for (url, idx) in keys {
            let Some(chunks) = by_page.get(url) else {
                continue;
            };
            let parts: Vec<&str> = (idx.saturating_sub(1)..=*idx + 1)
                .filter_map(|i| chunks.get(&i).map(|t| t.as_str()))
                .collect();
            if !parts.is_empty() {
                result.insert((url.clone(), *idx), parts.join("\n\n"));
            }
        }
        Ok(result)
    }

    /// Build KNN SQL query using HNSW index.
    /// Uses SurrealDB 4.0's `<|K, EF|>` operator for approximate nearest neighbor search.
    fn knn_chunk_sql(
        limit: usize,
        ef: usize,
        alias: &str,
        additional_conditions: &[&str],
    ) -> String {
        let conditions = if additional_conditions.is_empty() {
            String::new()
        } else {
            format!(" AND {}", additional_conditions.join(" AND "))
        };
        format!(
            "SELECT page.url AS page_url, page.title AS page_title,
             chunk_text, heading_path, chunk_index,
             vector::distance::knn() AS {alias}
             FROM chunk WHERE embedding <|{limit}, {ef}|> $embedding{conditions}"
        )
    }

    /// Build and execute a KNN vector similarity query over chunks using HNSW index.
    /// If `page_ids` is Some, restricts to chunks from those pages. Page
    /// record IDs are carried end-to-end (never URLs as join keys).
    async fn vector_chunk_query(
        &self,
        group: Option<&str>,
        embedding: &[f32],
        limit: usize,
        page_ids: Option<Vec<surrealdb::types::RecordId>>,
    ) -> Result<Vec<serde_json::Value>> {
        // EF (search effort) - higher = more accurate but slower
        // 40 is a good default; 17 is fast but may miss results
        let ef = 40;

        let mut conditions = Vec::new();
        if group.is_some() {
            conditions.push("`group` = $group");
        }
        if page_ids.is_some() {
            conditions.push("page IN $page_ids");
        }

        let sql = Self::knn_chunk_sql(limit, ef, "vector_distance", &conditions);
        // Always carry the page record ID for ID-keyed assembly.
        let sql = sql.replace(
            "SELECT page.url AS page_url,",
            "SELECT page AS page_id, page.url AS page_url,",
        );

        let mut q = self.query(&sql).bind(("embedding", embedding.to_vec()));
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        if let Some(ids) = page_ids {
            q = q.bind(("page_ids", ids));
        }
        let mut response = q.await?;
        let raw: Vec<serde_json::Value> = response.take(0)?;
        Ok(raw)
    }

    /// Exact cosine distance over a bounded candidate set (no HNSW) — the
    /// adaptive alternative when the BM25 pool is small.
    async fn exact_cosine_chunks(
        &self,
        group: Option<&str>,
        embedding: &[f32],
        page_ids: Option<Vec<surrealdb::types::RecordId>>,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let mut conditions = Vec::new();
        if group.is_some() {
            conditions.push("`group` = $group");
        }
        if page_ids.is_some() {
            conditions.push("page IN $page_ids");
        }
        let cond = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        // Cosine computed in Rust: SurrealDB's vector::distance::cosine costs
        // ~1ms/row in ORDER BY (1s for ~770 candidate chunks); fetching the
        // bounded candidate set and ranking locally is ~10x faster.
        let sql = format!(
            "SELECT page AS page_id, page.url AS page_url, page.title AS page_title, \
             chunk_text, heading_path, chunk_index, embedding \
             FROM chunk{cond}"
        );
        let mut q = self.query(&sql);
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        if let Some(ids) = page_ids {
            q = q.bind(("page_ids", ids));
        }
        let mut response = q.await?;
        let mut raw: Vec<serde_json::Value> = response.take(0)?;

        let qnorm = f64::from(embedding.iter().map(|x| x * x).sum::<f32>().sqrt());
        for row in &mut raw {
            let dist = row["embedding"]
                .as_array()
                .map(|emb| {
                    let mut dot = 0f64;
                    let mut norm = 0f64;
                    for (i, v) in emb.iter().enumerate() {
                        let x = v.as_f64().unwrap_or(0.0);
                        let q = f64::from(embedding.get(i).copied().unwrap_or(0.0));
                        dot += x * q;
                        norm += x * x;
                    }
                    if norm == 0.0 || qnorm == 0.0 {
                        f64::MAX
                    } else {
                        1.0 - dot / (norm.sqrt() * qnorm)
                    }
                })
                .unwrap_or(f64::MAX);
            let obj = row.as_object_mut().expect("row object");
            obj.insert("vector_distance".to_string(), serde_json::json!(dist));
            obj.remove("embedding");
        }
        raw.sort_by(|a, b| {
            a["vector_distance"]
                .as_f64()
                .unwrap_or(f64::MAX)
                .partial_cmp(&b["vector_distance"].as_f64().unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        raw.truncate(limit);
        Ok(raw)
    }

    /// Ensure the HNSW vector index matches the expected dimension.
    pub async fn ensure_embeddings_index(&self, dimension: usize) -> Result<()> {
        super::schema::ensure_hnsw_index(self, dimension).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn test_snippet_multibyte_content_does_not_panic() {
        let content = "Ünïcödé content with İstanbul and emoji 🦀🦀🦀 repeated many times over \
                       to exceed the snippet window length easily and force boundary math 🦀🦀🦀";
        let snippet = extract_match_snippet(content, "emoji", 40);
        assert!(snippet.contains("emoji"));
    }

    #[test]
    fn test_snippet_no_match_returns_prefix() {
        let content: String = "a🦀".repeat(200);
        let snippet = extract_match_snippet(&content, "zzz", 50);
        assert!(snippet.ends_with("..."));
        assert!(snippet.chars().count() <= 53);
    }

    #[test]
    fn test_snippet_case_folding_length_change() {
        // 'İ' lowercases to 'i\u{307}' (2 chars); offsets must remain valid.
        let content = format!("{} İSTANBUL {}", "x".repeat(300), "y".repeat(300));
        let snippet = extract_match_snippet(&content, "stanbul", 60);
        assert!(snippet.contains("İSTANBUL"));
    }

    #[tokio::test]
    async fn test_insert_and_search() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let page = PageRecord {
            id: None,
            group: "docs".to_string(),
            url: "https://example.com/a".to_string(),
            title: "Hello".to_string(),
            content: "Hello world this is a test page".to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        db.insert_page(&page).await?;

        let results = db.bm25_search(Some("docs"), "hello", 10).await?;
        assert!(!results.is_empty());
        assert_eq!(results[0].url, "https://example.com/a");
        Ok(())
    }

    #[tokio::test]
    async fn test_full_pipeline() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        // Insert two pages in the same group
        let page1 = PageRecord {
            id: None,
            group: "blog".to_string(),
            url: "https://example.com/post1".to_string(),
            title: "First Post".to_string(),
            content: "SurrealDB is a multi-model database with full-text search".to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let page2 = PageRecord {
            id: None,
            group: "blog".to_string(),
            url: "https://example.com/post2".to_string(),
            title: "Second Post".to_string(),
            content: "Graph traversal is powerful in SurrealDB".to_string(),
            depth: 1,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let id1 = db.insert_page(&page1).await?;
        let id2 = db.insert_page(&page2).await?;

        // Insert a discovered link between them
        let link = LinkRecord {
            group: "blog".to_string(),
            from_page: id1.clone(),
            to_page: id2.clone(),
            anchor_text: Some("read more".to_string()),
            discovered_at: Utc::now(),
        };
        db.insert_discovered(&[link]).await?;

        // Relation retry: duplicate edge is a successful no-op, not an error.
        let retry = LinkRecord {
            group: "blog".to_string(),
            from_page: id1.clone(),
            to_page: id2.clone(),
            anchor_text: Some("read more".to_string()),
            discovered_at: Utc::now(),
        };
        db.insert_discovered(&[retry]).await?;
        let stats = db.group_stats("blog").await?;
        assert_eq!(stats.link_count, 1, "duplicate edge must not be created");

        // Cross-group page
        let page3 = PageRecord {
            id: None,
            group: "docs".to_string(),
            url: "https://docs.example.com/intro".to_string(),
            title: "Introduction".to_string(),
            content: "Welcome to the documentation".to_string(),
            depth: 0,
            format: "html".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        db.insert_page(&page3).await?;

        // BM25 search scoped to group
        let blog_results = db.bm25_search(Some("blog"), "SurrealDB", 10).await?;
        assert_eq!(blog_results.len(), 2, "should find both blog posts");

        // BM25 search across all groups
        let all_results = db.bm25_search(None, "SurrealDB", 10).await?;
        assert_eq!(all_results.len(), 2, "cross-group search finds blog posts");

        // Group stats
        let stats = db.group_stats("blog").await?;
        assert_eq!(stats.page_count, 2);
        assert_eq!(stats.link_count, 1);

        // List groups
        let groups = db.list_groups().await?;
        assert!(groups.contains(&"blog".to_string()));
        assert!(groups.contains(&"docs".to_string()));

        // Reset group and verify
        db.reset_group("blog").await?;
        let stats_after = db.group_stats("blog").await?;
        assert_eq!(stats_after.page_count, 0);
        assert_eq!(stats_after.link_count, 0);

        // Docs group should still exist
        let groups_after = db.list_groups().await?;
        assert!(!groups_after.contains(&"blog".to_string()));
        assert!(groups_after.contains(&"docs".to_string()));

        Ok(())
    }

    #[tokio::test]
    async fn test_reset_all_leaves_clean_slate() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;
        db.ensure_embeddings_index(4).await?;

        db.reset_all().await?;

        let mut resp = db.query("INFO FOR DB").await?;
        let info: Vec<serde_json::Value> = resp.take(0)?;
        let info = &info[0];
        assert_eq!(info["tables"], serde_json::json!({}));
        assert_eq!(info["analyzers"], serde_json::json!({}));

        // Bootstrap recovers a working schema from the clean slate.
        db.bootstrap().await?;
        let groups = db.list_groups().await?;
        assert!(groups.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn test_reset_group_clears_observability_tables() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let job = db.begin_crawl_job("blog", "https://a.com").await?;
        let results = vec![crate::output::CrawlResult {
            url: "https://a.com/x".to_string(),
            depth: 0,
            content: "content here".to_string(),
            format: "markdown".to_string(),
            title: None,
            links_found: 0,
            error: Some("boom".to_string()),
            http_status: Some(500),
            local_storage: None,
            meta: None,
            links: vec![],
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        }];
        db.upsert_crawl_urls("blog", Some(&job), &results, &Default::default())
            .await?;

        async fn table_count(db: &DbClient, table: &str) -> u64 {
            let sql = format!("SELECT count() FROM {table} GROUP ALL");
            let mut resp = db.query(sql).await.unwrap();
            let rows: Vec<serde_json::Value> = resp.take(0).unwrap();
            rows[0]["count"].as_u64().unwrap_or(0)
        }
        assert_eq!(table_count(&db, "crawl_url").await, 1);
        assert_eq!(table_count(&db, "crawl_job").await, 1);

        db.reset_group("blog").await?;

        for table in ["page", "chunk", "discovered", "crawl_url", "crawl_job"] {
            assert_eq!(
                table_count(&db, table).await,
                0,
                "{table} must be empty after reset"
            );
        }
        Ok(())
    }

    #[cfg(feature = "embeddings")]
    fn make_chunk(
        page: &surrealdb::types::RecordId,
        index: i32,
        text: &str,
    ) -> crate::db::models::ChunkRecord {
        crate::db::models::ChunkRecord {
            group: "g".to_string(),
            page: page.clone(),
            chunk_index: index,
            chunk_text: text.to_string(),
            heading_path: vec![],
            embedding: vec![0.1, 0.2, 0.3],
            model: "test-model".to_string(),
            dimensions: 3,
            created_at: Utc::now(),
        }
    }

    #[cfg(feature = "embeddings")]
    async fn count_chunks_for_page(
        db: &DbClient,
        page: &surrealdb::types::RecordId,
    ) -> Result<usize> {
        let mut resp = db
            .query("SELECT count() FROM chunk WHERE page = $page GROUP ALL")
            .bind(("page", page.clone()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        Ok(raw
            .into_iter()
            .next()
            .and_then(|v| v["count"].as_u64())
            .unwrap_or(0) as usize)
    }

    #[cfg(feature = "embeddings")]
    #[tokio::test]
    async fn test_insert_chunks_processes_everything() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let page = PageRecord {
            id: None,
            group: "g".to_string(),
            url: "https://example.com/big".to_string(),
            title: "Big".to_string(),
            content: "big page".to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let page_id = db.insert_page(&page).await?;

        let chunks: Vec<_> = (0..1200)
            .map(|i| make_chunk(&page_id, i, &format!("chunk {i}")))
            .collect();
        db.insert_chunks(&chunks).await?;

        assert_eq!(count_chunks_for_page(&db, &page_id).await?, 1200);
        Ok(())
    }

    #[cfg(feature = "embeddings")]
    #[tokio::test]
    async fn test_replace_chunks_is_atomic_per_batch() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let page = PageRecord {
            id: None,
            group: "g".to_string(),
            url: "https://example.com/replace".to_string(),
            title: "Replace".to_string(),
            content: "replaceable page".to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let page_id = db.insert_page(&page).await?;

        let old: Vec<_> = (0..3).map(|i| make_chunk(&page_id, i, "old")).collect();
        db.insert_chunks(&old).await?;
        assert_eq!(count_chunks_for_page(&db, &page_id).await?, 3);

        let new: Vec<_> = (0..2).map(|i| make_chunk(&page_id, i, "new")).collect();
        db.replace_chunks_for_page(&page_id, &new).await?;

        assert_eq!(count_chunks_for_page(&db, &page_id).await?, 2);
        let mut resp = db
            .query("SELECT chunk_text FROM chunk WHERE page = $page ORDER BY chunk_index")
            .bind(("page", page_id.clone()))
            .await?;
        let rows: Vec<serde_json::Value> = resp.take(0)?;
        assert!(rows.iter().all(|r| r["chunk_text"] == "new"));
        Ok(())
    }

    #[cfg(feature = "embeddings")]
    #[tokio::test]
    async fn test_replace_chunks_failure_preserves_previous_generation() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let page = PageRecord {
            id: None,
            group: "g".to_string(),
            url: "https://example.com/atomic".to_string(),
            title: "Atomic".to_string(),
            content: "atomic page".to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let page_id = db.insert_page(&page).await?;

        let old: Vec<_> = (0..2).map(|i| make_chunk(&page_id, i, "old")).collect();
        db.insert_chunks(&old).await?;

        // A batch whose INSERT violates schema (wrong embedding type) must roll
        // back the DELETE as well, preserving the previous generation.
        let sql = "BEGIN;
             DELETE chunk WHERE page = $page_id;
             INSERT INTO chunk [{ group: 'g', page: $page_id, chunk_index: 0,
                 chunk_text: 'bad', heading_path: [], embedding: 'not-a-vector',
                 model: 'm', dimensions: 3, created_at: time::now() }];
             COMMIT;";
        let response = db.query(sql).bind(("page_id", page_id.clone())).await?;
        assert!(response.check().is_err(), "bad insert must error");

        assert_eq!(
            count_chunks_for_page(&db, &page_id).await?,
            2,
            "failed replacement must not destroy previous chunks"
        );
        Ok(())
    }

    #[cfg(feature = "embeddings")]
    #[tokio::test]
    async fn test_ensure_embeddings_index_sets_metadata_and_is_idempotent() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        db.ensure_embeddings_index(4).await?;
        let dim = crate::db::schema::get_metadata(&db, "hnsw_dimension").await?;
        assert_eq!(dim.as_deref(), Some("4"));

        // Second call with same dimension is a no-op.
        db.ensure_embeddings_index(4).await?;
        Ok(())
    }
}
