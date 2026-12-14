use anyhow::Result;
use chrono::Utc;
use std::collections::HashMap;
use surrealdb::types::RecordId;

use crate::db::client::DbClient;
use crate::db::models::PageRecord;
use crate::db::util::derive_group;
use crate::output::CrawlResult;

/// Persists crawl results into SurrealDB.
#[derive(Clone)]
pub struct SurrealOutput {
    pub client: DbClient,
    pub group: String,
    /// Active crawl_job record for this run, set by `begin_job`.
    job_id: std::sync::Arc<tokio::sync::Mutex<Option<RecordId>>>,
    #[cfg(feature = "embeddings")]
    pub embed_config: Option<crate::config::embeddings::EmbeddingConfig>,
    #[cfg(feature = "embeddings")]
    embed_provider:
        std::sync::Arc<tokio::sync::OnceCell<std::sync::Arc<crate::embed::EmbeddingProvider>>>,
}

impl std::fmt::Debug for SurrealOutput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SurrealOutput")
            .field("group", &self.group)
            .finish_non_exhaustive()
    }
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
            #[cfg(feature = "embeddings")]
            embed_provider: std::sync::Arc::new(tokio::sync::OnceCell::new()),
        }
    }

    /// Persist a single crawl result as a page record.
    /// Returns the RecordId of the upserted page.
    pub async fn emit_page(&self, result: &CrawlResult) -> Result<RecordId> {
        let record = PageRecord::from_crawl_result(
            &self.group,
            result,
            pipeline_version(self.embed_model()),
        );
        self.client.insert_page(&record).await
    }

    /// Batch persist crawl results as page records.
    /// Returns (URL → RecordId map for link insertion, Layer-2 skipped URLs).
    ///
    /// Layer-2 skip: when the extracted content hash AND pipeline version
    /// match the stored page, only crawled_at is touched — no page rewrite,
    /// no chunk replacement, no re-embedding. Works even for pages without
    /// ETag/Last-Modified (the majority of most sites).
    pub async fn emit_pages_batch(
        &self,
        results: &[CrawlResult],
    ) -> Result<(HashMap<String, RecordId>, std::collections::HashSet<String>)> {
        let current_pipeline = pipeline_version(self.embed_model());
        let candidates: Vec<String> = results
            .iter()
            .filter(|r| {
                r.error.is_none()
                    && r.filter_reason.is_none()
                    && !r.unchanged
                    && r.content_hash.is_some()
            })
            .map(|r| r.url.clone())
            .collect();
        let freshness = self
            .client
            .get_pages_freshness(&self.group, &candidates)
            .await?;

        let mut records: Vec<PageRecord> = Vec::new();
        let mut unchanged_ids: HashMap<String, RecordId> = HashMap::new();
        let mut skipped: std::collections::HashSet<String> = std::collections::HashSet::new();
        for result in results
            .iter()
            .filter(|r| r.error.is_none() && r.filter_reason.is_none())
        {
            let layer2_match = !result.unchanged
                && result.content_hash.is_some()
                && freshness.get(&result.url).is_some_and(|f| {
                    f.content_hash == result.content_hash
                        && f.pipeline_version.as_deref() == Some(current_pipeline.as_str())
                });
            if result.unchanged || layer2_match {
                self.client.touch_page(&self.group, &result.url).await?;
                unchanged_ids.insert(
                    result.url.clone(),
                    crate::db::ids::page_id(&self.group, &result.url),
                );
                skipped.insert(result.url.clone());
                continue;
            }
            records.push(PageRecord::from_crawl_result(
                &self.group,
                result,
                current_pipeline.clone(),
            ));
        }

        let mut map = if records.is_empty() {
            HashMap::new()
        } else {
            self.client.insert_pages_batch(&records).await?
        };
        map.extend(unchanged_ids);
        Ok((map, skipped))
    }

    /// Remove redirect ghosts: when a requested URL resolved to a different
    /// canonical URL, any stale page record under the *requested* URL is
    /// deleted (its chunks cascade, its edges are removed). Skips ghosts that
    /// are themselves a canonical result in this batch (still live) and
    /// best-effort URLs with no stored record.
    async fn cleanup_redirect_ghosts(&self, results: &[CrawlResult]) -> Result<()> {
        let batch_urls: std::collections::HashSet<&str> =
            results.iter().map(|r| r.url.as_str()).collect();
        let mut ghosts: Vec<&str> = Vec::new();
        for r in results {
            if !r.requested_url.is_empty()
                && r.requested_url != r.url
                && !batch_urls.contains(r.requested_url.as_str())
                && !ghosts.contains(&r.requested_url.as_str())
            {
                ghosts.push(&r.requested_url);
            }
        }
        for ghost in ghosts {
            self.client.delete_page(&self.group, ghost).await?;
            self.client.delete_crawl_url(&self.group, ghost).await?;
            tracing::debug!(%ghost, "removed redirect ghost page");
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl crate::output::CrawlOutput for SurrealOutput {
    async fn emit_results(&self, results: &[CrawlResult]) -> crate::Result<()> {
        let (page_ids, layer2_skipped) = self
            .emit_pages_batch(results)
            .await
            .map_err(|e| crate::Error::Database(e.to_string()))?;
        // Only the embeddings path consumes the skip set.
        #[cfg(not(feature = "embeddings"))]
        let _ = &layer2_skipped;

        // Remove redirect ghosts before persisting links/observability so the
        // stale old-URL records (and their edges) don't linger.
        self.cleanup_redirect_ghosts(results)
            .await
            .map_err(|e| crate::Error::Database(format!("redirect ghost cleanup failed: {e}")))?;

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
            let changed: Vec<CrawlResult> = results
                .iter()
                .filter(|r| {
                    r.error.is_none()
                        && r.filter_reason.is_none()
                        && !r.unchanged
                        && !layer2_skipped.contains(&r.url)
                })
                .cloned()
                .collect();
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

    fn pipeline_version(&self) -> Option<String> {
        Some(pipeline_version(self.embed_model()))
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
        // Clone out of the guard before awaiting: holding a MutexGuard across
        // an `.await` compiles for tokio's Send guard but is the deadlock-prone
        // pattern the Tokio book warns about.
        let job_id = self.job_id.lock().await.clone();
        if let Some(id) = job_id {
            self.client
                .finish_crawl_job(&id, stats)
                .await
                .map_err(|e| crate::Error::Database(e.to_string()))?;
        }
        Ok(())
    }
}

/// Pipeline revision — bump whenever extraction, chunking, or hashing
/// semantics change so Layer-2 reprocesses pages produced by older pipelines.
/// r2: newline-preserving Markdown extraction + micro-chunk filtering (BUG-8).
pub(crate) const PIPELINE_REVISION: u32 = 2;

/// Skip identity (6.7): content_hash + pipeline_version decide whether a
/// page is reprocessed. Pipeline version covers extractor/chunker/model
/// changes; bump PIPELINE_REVISION on pipeline changes.
pub(crate) fn pipeline_version(model: Option<&str>) -> String {
    format!(
        "vibeeye:{}:p{}:{}",
        env!("CARGO_PKG_VERSION"),
        PIPELINE_REVISION,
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
        for r in results
            .iter()
            .filter(|r| r.error.is_none() && r.filter_reason.is_none())
        {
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
        for r in results
            .iter()
            .filter(|r| r.error.is_none() && r.filter_reason.is_none())
        {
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
mod embed_pipeline;

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
