use anyhow::Result;
use chrono::Utc;
use std::collections::HashMap;
use surrealdb::types::RecordId;

use crate::db::client::DbClient;
use crate::db::models::PageRecord;
use crate::db::util::derive_group;
use crate::output::CrawlResult;

/// Persists crawl results into SurrealDB.
#[derive(Debug, Clone)]
pub struct SurrealOutput {
    pub client: DbClient,
    pub group: String,
    /// Active crawl_job record for this run, set by `begin_job`.
    job_id: std::sync::Arc<tokio::sync::Mutex<Option<RecordId>>>,
    #[cfg(feature = "embeddings")]
    pub embed_config: Option<crate::config::embeddings::EmbeddingConfig>,
}

impl SurrealOutput {
    /// Create a new SurrealOutput with a client and explicit or derived group name.
    pub fn new(client: DbClient, start_url: &str, group_override: Option<&str>) -> Self {
        let group = derive_group(start_url, group_override);
        Self {
            client,
            group,
            job_id: std::sync::Arc::new(tokio::sync::Mutex::new(None)),
            #[cfg(feature = "embeddings")]
            embed_config: None,
        }
    }

    /// Persist a single crawl result as a page record.
    /// Returns the RecordId of the upserted page.
    pub async fn emit_page(&self, result: &CrawlResult) -> Result<RecordId> {
        let record = PageRecord {
            id: None,
            group: self.group.clone(),
            url: result.url.clone(),
            title: result.title.clone().unwrap_or_default(),
            content: result.content.clone(),
            depth: result.depth as i32,
            format: result.format.clone(),
            crawled_at: Utc::now(),
            meta: result.meta.clone(),
            etag: result.etag.clone(),
            last_modified: result.last_modified.clone(),
            content_hash: result.content_hash.clone(),
            pipeline_version: Some(pipeline_version(self.embed_model())),
        };
        self.client.insert_page(&record).await
    }

    /// Batch persist crawl results as page records.
    /// Returns a map from URL to RecordId for link insertion.
    pub async fn emit_pages_batch(
        &self,
        results: &[CrawlResult],
    ) -> Result<HashMap<String, RecordId>> {
        // Unchanged pages (same content hash + pipeline version) are touched,
        // not rewritten — their chunks and embeddings stay valid.
        let mut records: Vec<PageRecord> = Vec::new();
        let mut unchanged_ids: HashMap<String, RecordId> = HashMap::new();
        for result in results.iter().filter(|r| r.error.is_none()) {
            if result.unchanged {
                self.client.touch_page(&self.group, &result.url).await?;
                if let Some(id) = self
                    .client
                    .resolve_page_ids(&self.group, std::slice::from_ref(&result.url))
                    .await?
                    .remove(&result.url)
                {
                    unchanged_ids.insert(result.url.clone(), id);
                }
                continue;
            }
            records.push(PageRecord {
                id: None,
                group: self.group.clone(),
                url: result.url.clone(),
                title: result.title.clone().unwrap_or_default(),
                content: result.content.clone(),
                depth: result.depth as i32,
                format: result.format.clone(),
                crawled_at: Utc::now(),
                meta: result.meta.clone(),
                etag: result.etag.clone(),
                last_modified: result.last_modified.clone(),
                content_hash: result.content_hash.clone(),
                pipeline_version: Some(pipeline_version(self.embed_model())),
            });
        }

        let mut map = if records.is_empty() {
            HashMap::new()
        } else {
            self.client.insert_pages_batch(&records).await?
        };
        map.extend(unchanged_ids);
        Ok(map)
    }
}

#[async_trait::async_trait]
impl crate::output::CrawlOutput for SurrealOutput {
    async fn emit_results(&self, results: &[CrawlResult]) -> crate::Result<()> {
        let page_ids = self
            .emit_pages_batch(results)
            .await
            .map_err(|e| crate::Error::Database(e.to_string()))?;

        let job_id = self.job_id.lock().await.clone();

        // Record every attempted URL (success and failure) for observability.
        self.client
            .upsert_crawl_urls(&self.group, job_id.as_ref(), results, &page_ids)
            .await
            .map_err(|e| crate::Error::Database(format!("crawl_url persistence failed: {e}")))?;

        // Persist discovered-link edges where both endpoints are known pages.
        self.persist_links(results, &page_ids)
            .await
            .map_err(|e| crate::Error::Database(format!("link persistence failed: {e}")))?;

        #[cfg(feature = "embeddings")]
        if let Some(config) = &self.embed_config {
            let changed: Vec<CrawlResult> =
                results.iter().filter(|r| !r.unchanged).cloned().collect();
            self.embed_and_index(&changed, &page_ids, config)
                .await
                .map_err(|e| {
                    crate::Error::Database(format!("embedding post-processing failed: {e}"))
                })?;
        }

        Ok(())
    }

    async fn freshness(&self, url: &str) -> Option<crate::output::PageFreshness> {
        self.client
            .get_page_freshness(&self.group, url)
            .await
            .ok()
            .flatten()
    }

    async fn begin_job(&self, seed_url: &str) -> crate::Result<()> {
        let id = self
            .client
            .begin_crawl_job(&self.group, seed_url)
            .await
            .map_err(|e| crate::Error::Database(e.to_string()))?;
        *self.job_id.lock().await = Some(id);
        Ok(())
    }

    async fn finish_job(&self, stats: crate::output::JobStats) -> crate::Result<()> {
        if let Some(id) = self.job_id.lock().await.as_ref() {
            self.client
                .finish_crawl_job(id, stats)
                .await
                .map_err(|e| crate::Error::Database(e.to_string()))?;
        }
        Ok(())
    }
}

/// Skip identity (6.7): content_hash + pipeline_version decide whether a
/// page is reprocessed. Pipeline version covers extractor/chunker/model
/// changes; bump CARGO_PKG_VERSION on pipeline changes.
pub(crate) fn pipeline_version(model: Option<&str>) -> String {
    format!(
        "vibeeye:{}:{}",
        env!("CARGO_PKG_VERSION"),
        model.unwrap_or("none")
    )
}

#[cfg(feature = "surrealdb")]
impl SurrealOutput {
    /// Embedding model name when embedding is configured.
    fn embed_model(&self) -> Option<&str> {
        #[cfg(feature = "embeddings")]
        {
            self.embed_config.as_ref().map(|c| c.model.as_str())
        }
        #[cfg(not(feature = "embeddings"))]
        {
            None
        }
    }

    /// Persist `page -> discovered -> page` edges for links whose target is a
    /// known page (in this batch or already in the database).
    async fn persist_links(
        &self,
        results: &[CrawlResult],
        page_ids: &HashMap<String, RecordId>,
    ) -> anyhow::Result<()> {
        let mut unresolved: Vec<String> = Vec::new();
        for r in results.iter().filter(|r| r.error.is_none()) {
            for target in &r.links {
                if !page_ids.contains_key(target) && !unresolved.contains(target) {
                    unresolved.push(target.clone());
                }
            }
        }
        let resolved = self
            .client
            .resolve_page_ids(&self.group, &unresolved)
            .await?;

        let mut links = Vec::new();
        for r in results.iter().filter(|r| r.error.is_none()) {
            let Some(from) = page_ids.get(&r.url) else {
                continue;
            };
            for target in &r.links {
                let to = page_ids.get(target).or_else(|| resolved.get(target));
                if let Some(to) = to {
                    links.push(crate::db::models::LinkRecord {
                        group: self.group.clone(),
                        from_page: from.clone(),
                        to_page: to.clone(),
                        anchor_text: None,
                        discovered_at: Utc::now(),
                    });
                }
            }
        }
        self.client.insert_discovered(&links).await
    }
}

#[cfg(feature = "embeddings")]
#[derive(Clone)]
struct ChunkEntry {
    page_id: RecordId,
    chunk_index: i32,
    chunk_text: String,
    heading_path: Vec<String>,
}

#[cfg(feature = "embeddings")]
impl SurrealOutput {
    async fn embed_and_index(
        &self,
        results: &[CrawlResult],
        page_ids: &HashMap<String, RecordId>,
        config: &crate::config::embeddings::EmbeddingConfig,
    ) -> anyhow::Result<()> {
        let provider = std::sync::Arc::new(crate::embed::EmbeddingProvider::new(config)?);

        let entries = self.prepare_chunks(results, page_ids, config).await;
        if entries.is_empty() {
            return Ok(());
        }

        let known_dim = self.probe_dimension(&entries, &provider).await?;

        let (records, monitor, progress) =
            Self::embed_batches(entries, provider, config, &self.group, known_dim).await?;

        let count = self
            .insert_chunk_records(records, monitor, progress)
            .await?;
        println!("Chunks inserted: {}", count);
        Ok(())
    }

    async fn prepare_chunks(
        &self,
        results: &[CrawlResult],
        page_ids: &HashMap<String, RecordId>,
        config: &crate::config::embeddings::EmbeddingConfig,
    ) -> Vec<ChunkEntry> {
        // chunkedrs guarantees token accuracy, so we can use the full context window
        let target_chunk_size = config.target_chunk_size().min(config.context_window);

        // Use model-aware tokenizer for accurate token counting
        let tokenizer = crate::chunk::Tokenizer::Model(config.model.clone());

        let chunker =
            crate::chunk::Chunker::new(target_chunk_size, config.chunk_overlap(), tokenizer);

        let eligible: Vec<_> = results
            .iter()
            .filter(|r| {
                r.error.is_none() && !r.content.trim().is_empty() && page_ids.contains_key(&r.url)
            })
            .collect();

        let mut entries = Vec::new();
        for result in eligible {
            let page_id = page_ids.get(&result.url).unwrap().clone();
            let chunks = chunker.chunk(&result.content);
            if chunks.is_empty() {
                continue;
            }
            for (idx, chunk) in chunks.into_iter().enumerate() {
                entries.push(ChunkEntry {
                    page_id: page_id.clone(),
                    chunk_index: idx as i32,
                    chunk_text: chunk.text,
                    heading_path: chunk.heading_path,
                });
            }
        }
        entries
    }

    async fn probe_dimension(
        &self,
        entries: &[ChunkEntry],
        provider: &crate::embed::EmbeddingProvider,
    ) -> anyhow::Result<Option<usize>> {
        let probe_size = entries.len().min(50);
        let probe_texts: Vec<String> = entries[..probe_size]
            .iter()
            .map(|e| e.chunk_text.clone())
            .collect();
        if let Ok(embeddings) = provider.embed_batch(&probe_texts).await
            && let Some(first_emb) = embeddings.first()
        {
            let d = first_emb.len();
            self.client.ensure_embeddings_index(d).await?;
            tracing::info!(dimension = d, "auto-detected embedding dimension");
            return Ok(Some(d));
        }
        Ok(None)
    }

    async fn embed_batches(
        entries: Vec<ChunkEntry>,
        provider: std::sync::Arc<crate::embed::EmbeddingProvider>,
        config: &crate::config::embeddings::EmbeddingConfig,
        group: &str,
        known_dim: Option<usize>,
    ) -> anyhow::Result<(
        Vec<crate::db::models::ChunkRecord>,
        std::sync::Arc<EmbedMonitor>,
        std::sync::Arc<std::sync::Mutex<crate::progress::ProgressReporter>>,
    )> {
        let total_chunks = entries.len();
        let embed_concurrency = config.embed_concurrency();
        let monitor = std::sync::Arc::new(EmbedMonitor::new(embed_concurrency));
        let progress = crate::progress::ProgressReporter::new(total_chunks as u64, "Embedding");
        let progress = std::sync::Arc::new(std::sync::Mutex::new(progress));

        const EMBED_BATCH_SIZE: usize = 100;
        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(embed_concurrency));
        let mut tasks = tokio::task::JoinSet::new();

        let batches: Vec<Vec<ChunkEntry>> = entries
            .chunks(EMBED_BATCH_SIZE)
            .map(|chunk| chunk.to_vec())
            .collect();
        tracing::debug!(
            total_chunks,
            batch_count = batches.len(),
            "embedding batches prepared"
        );

        let group = group.to_string();
        let model = config.model.clone();

        for (batch_idx, batch) in batches.into_iter().enumerate() {
            let provider = provider.clone();
            let monitor = monitor.clone();
            let progress = progress.clone();
            let semaphore = semaphore.clone();
            let group = group.clone();
            let model = model.clone();

            tasks.spawn(async move {
                let _permit = semaphore.acquire().await;
                let texts: Vec<String> = batch.iter().map(|e| e.chunk_text.clone()).collect();
                let start = std::time::Instant::now();
                let embeddings = match provider.embed_batch(&texts).await {
                    Ok(e) => {
                        monitor.record_success(start.elapsed());
                        e
                    }
                    Err(e) => {
                        monitor.record_error();
                        tracing::error!(batch_idx, error = %e, "embedding batch failed");
                        return Err(anyhow::anyhow!(
                            "embedding batch {} failed: {}. Check if the embedding server is running and responsive.",
                            batch_idx, e
                        ));
                    }
                };

                if embeddings.len() != texts.len() {
                    monitor.record_error();
                    return Err(anyhow::anyhow!(
                        "embedding batch {} returned {} embeddings for {} texts; refusing to zip-truncate",
                        batch_idx,
                        embeddings.len(),
                        texts.len()
                    ));
                }
                if let Some(expected) = known_dim
                    && let Some(bad) = embeddings.iter().find(|e| e.len() != expected)
                {
                    monitor.record_error();
                    return Err(anyhow::anyhow!(
                        "embedding batch {} returned a {}-dimensional vector, expected {}",
                        batch_idx,
                        bad.len(),
                        expected
                    ));
                }

                let dim = known_dim
                    .unwrap_or_else(|| embeddings.first().map(|e| e.len()).unwrap_or(0))
                    as i32;

                let records: Vec<crate::db::models::ChunkRecord> = batch
                    .into_iter()
                    .zip(embeddings)
                    .map(|(entry, embedding)| crate::db::models::ChunkRecord {
                        group: group.clone(),
                        page: entry.page_id,
                        chunk_index: entry.chunk_index,
                        chunk_text: entry.chunk_text,
                        heading_path: entry.heading_path,
                        embedding,
                        model: model.clone(),
                        dimensions: dim,
                        created_at: chrono::Utc::now(),
                    })
                    .collect();

                progress.lock().unwrap().inc(records.len() as u64);
                tracing::debug!(
                    batch_idx,
                    record_count = records.len(),
                    "embedding batch completed"
                );
                Ok(records)
            });
        }

        let mut all_records: Vec<crate::db::models::ChunkRecord> = Vec::new();
        let mut last_report = std::time::Instant::now();
        let mut task_count = 0;
        while let Some(task_result) = tasks.join_next().await {
            task_count += 1;
            match task_result {
                Ok(Ok(records)) => {
                    tracing::debug!(
                        record_count = records.len(),
                        task_count,
                        "embedding task returned records"
                    );
                    all_records.extend(records);
                }
                Ok(Err(e)) => {
                    tracing::error!(task_count, error = %e, "embedding task failed");
                    return Err(e);
                }
                Err(e) => {
                    tracing::error!(task_count, error = %e, "embedding task panicked");
                    return Err(anyhow::anyhow!("embedding task panicked: {}", e));
                }
            }
            if last_report.elapsed().as_secs() >= 30 {
                monitor.report();
                last_report = std::time::Instant::now();
            }
        }
        tracing::debug!(
            record_count = all_records.len(),
            task_count,
            "all embedding tasks collected"
        );

        Ok((all_records, monitor, progress))
    }

    async fn insert_chunk_records(
        &self,
        records: Vec<crate::db::models::ChunkRecord>,
        monitor: std::sync::Arc<EmbedMonitor>,
        progress: std::sync::Arc<std::sync::Mutex<crate::progress::ProgressReporter>>,
    ) -> anyhow::Result<usize> {
        #[allow(clippy::mutable_key_type)]
        let mut by_page: HashMap<RecordId, Vec<crate::db::models::ChunkRecord>> = HashMap::new();
        for record in records {
            by_page.entry(record.page.clone()).or_default().push(record);
        }
        tracing::debug!(page_count = by_page.len(), "chunk records grouped by page");

        // Resolve page IDs to URLs up front so failures name the page.
        // RecordId contains interior mutability; keys are never mutated here.
        #[allow(clippy::mutable_key_type)]
        let page_urls = self
            .client
            .resolve_page_urls(by_page.keys())
            .await
            .unwrap_or_default();

        let mut failed: Vec<String> = Vec::new();
        let total_inserted = std::sync::atomic::AtomicUsize::new(0);
        for (page_id, records) in by_page {
            let count = records.len();
            let page_label = page_urls
                .get(&page_id)
                .cloned()
                .unwrap_or_else(|| format!("{page_id:?}"));
            tracing::debug!(chunk_count = count, %page_label, "replacing chunks for page");
            match self
                .client
                .replace_chunks_for_page(&page_id, &records)
                .await
            {
                Ok(()) => {
                    total_inserted.fetch_add(count, std::sync::atomic::Ordering::Relaxed);
                    tracing::debug!(chunk_count = count, "chunks replaced successfully");
                }
                Err(e) => {
                    tracing::warn!(
                        chunk_count = count,
                        %page_label,
                        error = %e,
                        "chunk replacement failed"
                    );
                    failed.push(format!("{page_label}: {e}"));
                }
            }
        }
        if !failed.is_empty() {
            progress.lock().unwrap().finish();
            monitor.report();
            return Err(anyhow::anyhow!(
                "chunk replacement failed for {} page(s); previous chunks were preserved: {}",
                failed.len(),
                failed.join(" | ")
            ));
        }

        progress.lock().unwrap().finish();
        monitor.report();
        Ok(total_inserted.load(std::sync::atomic::Ordering::Relaxed))
    }
}

#[cfg(feature = "embeddings")]
struct EmbedMonitor {
    concurrency: usize,
    successes: std::sync::atomic::AtomicU64,
    errors: std::sync::atomic::AtomicU64,
    total_latency_ms: std::sync::atomic::AtomicU64,
    max_latency_ms: std::sync::atomic::AtomicU64,
}

#[cfg(feature = "embeddings")]
impl EmbedMonitor {
    fn new(concurrency: usize) -> Self {
        Self {
            concurrency,
            successes: std::sync::atomic::AtomicU64::new(0),
            errors: std::sync::atomic::AtomicU64::new(0),
            total_latency_ms: std::sync::atomic::AtomicU64::new(0),
            max_latency_ms: std::sync::atomic::AtomicU64::new(0),
        }
    }

    fn record_success(&self, elapsed: std::time::Duration) {
        let ms = elapsed.as_millis() as u64;
        self.successes
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.total_latency_ms
            .fetch_add(ms, std::sync::atomic::Ordering::Relaxed);
        let mut current = self
            .max_latency_ms
            .load(std::sync::atomic::Ordering::Relaxed);
        while ms > current {
            match self.max_latency_ms.compare_exchange_weak(
                current,
                ms,
                std::sync::atomic::Ordering::Relaxed,
                std::sync::atomic::Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(v) => current = v,
            }
        }
    }

    fn record_error(&self) {
        self.errors
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    fn report(&self) {
        let successes = self.successes.load(std::sync::atomic::Ordering::Relaxed);
        let errors = self.errors.load(std::sync::atomic::Ordering::Relaxed);
        let total = successes + errors;
        if total == 0 {
            return;
        }
        let avg_ms = self
            .total_latency_ms
            .load(std::sync::atomic::Ordering::Relaxed)
            / successes.max(1);
        let max_ms = self
            .max_latency_ms
            .load(std::sync::atomic::Ordering::Relaxed);
        let error_rate = (errors as f64 / total as f64) * 100.0;

        let health = if error_rate > 10.0 {
            "⚠️  HIGH ERRORS"
        } else if avg_ms > 5000 {
            "⚠️  SLOW"
        } else if avg_ms > 2000 {
            "⚡ MODERATE"
        } else {
            "✅ HEALTHY"
        };

        tracing::info!(
            health = health,
            concurrency = self.concurrency,
            requests = total,
            errors = errors,
            error_rate_pct = format!("{:.1}", error_rate),
            avg_latency_ms = avg_ms,
            max_latency_ms = max_ms,
            "embedding server status"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{CrawlOutput, CrawlResult, JobStats};

    fn result(url: &str, links: Vec<String>, error: Option<String>) -> CrawlResult {
        CrawlResult {
            url: url.to_string(),
            depth: 0,
            content: format!("content of {url}"),
            format: "markdown".to_string(),
            title: Some(url.to_string()),
            links_found: links.len(),
            error,
            http_status: Some(200),
            local_storage: None,
            meta: None,
            links,
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        }
    }

    #[tokio::test]
    async fn test_observability_job_urls_and_edges() -> anyhow::Result<()> {
        let client = DbClient::connect_mem().await?;
        client
            .use_ns_db("test", &crate::db::unique_test_db())
            .await?;
        client.bootstrap().await?;

        let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));
        output.begin_job("https://example.com").await?;

        let results = vec![
            result(
                "https://example.com/a",
                vec!["https://example.com/b".to_string()],
                None,
            ),
            result("https://example.com/b", vec![], None),
            result(
                "https://example.com/broken",
                vec![],
                Some("robots noindex".to_string()),
            ),
        ];
        output.emit_results(&results).await?;
        output
            .finish_job(JobStats {
                total: 3,
                successful: 2,
                errors: 1,
                failed: false,
            })
            .await?;

        // Job record finalized
        let mut resp = client
            .query("SELECT status, total, successful, errors FROM crawl_job")
            .await?;
        let jobs: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["status"], "completed");
        assert_eq!(jobs[0]["total"], 3);
        assert_eq!(jobs[0]["errors"], 1);

        // Every attempted URL recorded, failure with diagnostics
        let mut resp = client
            .query("SELECT url, index_status, error FROM crawl_url ORDER BY url")
            .await?;
        let urls: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(urls.len(), 3);
        let broken = urls
            .iter()
            .find(|u| u["url"] == "https://example.com/broken")
            .expect("failed URL must be recorded");
        assert_eq!(broken["index_status"], "failed");
        assert_eq!(broken["error"], "robots noindex");

        // Discovered edge a -> b persisted
        let mut resp = client
            .query("SELECT in.url AS from_url, out.url AS to_url FROM discovered")
            .await?;
        let edges: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(edges.len(), 1);
        assert_eq!(edges[0]["from_url"], "https://example.com/a");
        assert_eq!(edges[0]["to_url"], "https://example.com/b");

        Ok(())
    }
}
