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
            .filter(|r| r.error.is_none() && !r.unchanged && r.content_hash.is_some())
            .map(|r| r.url.clone())
            .collect();
        let freshness = self
            .client
            .get_pages_freshness(&self.group, &candidates)
            .await?;

        let mut records: Vec<PageRecord> = Vec::new();
        let mut unchanged_ids: HashMap<String, RecordId> = HashMap::new();
        let mut skipped: std::collections::HashSet<String> = std::collections::HashSet::new();
        for result in results.iter().filter(|r| r.error.is_none()) {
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
                .filter(|r| !r.unchanged && !layer2_skipped.contains(&r.url))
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
        if let Some(id) = self.job_id.lock().await.as_ref() {
            self.client
                .finish_crawl_job(id, stats)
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
mod embed_pipeline;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{CrawlOutput, CrawlResult, JobStats};

    fn result(url: &str, links: Vec<String>, error: Option<String>) -> CrawlResult {
        CrawlResult {
            url: url.to_string(),
            requested_url: String::new(),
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
    async fn test_layer2_skip_on_matching_hash_and_pipeline() -> anyhow::Result<()> {
        let client = DbClient::connect_mem().await?;
        client
            .use_ns_db("test", &crate::db::unique_test_db())
            .await?;
        client.bootstrap().await?;
        let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));

        let mut r = result("https://example.com/a", vec![], None);
        r.content = "original content".to_string();
        r.content_hash = Some(crate::tools::common::content_hash(&r.content));
        output.emit_results(&[r.clone()]).await?;

        // Same hash + pipeline → skipped even if the payload differs:
        // stored content must NOT be rewritten.
        let mut r2 = r.clone();
        r2.content = "different payload, same hash".to_string();
        let (ids, skipped) = output.emit_pages_batch(&[r2]).await?;
        assert!(
            skipped.contains("https://example.com/a"),
            "layer-2 must skip"
        );
        assert!(ids.contains_key("https://example.com/a"));
        let mut resp = client
            .query("SELECT content FROM ONLY page:['g', 'https://example.com/a']")
            .await?;
        let row: Option<serde_json::Value> = resp.take(0)?;
        let row = row.expect("page exists");
        assert_eq!(row["content"], "original content", "skip must not rewrite");

        // Stale pipeline version forces reprocessing even with matching hash.
        client
            .query("UPDATE page:['g', 'https://example.com/a'] SET pipeline_version = 'old'")
            .await?
            .check()?;
        let (_, skipped) = output.emit_pages_batch(&[r.clone()]).await?;
        assert!(skipped.is_empty(), "pipeline mismatch must reprocess");

        // Different content hash forces reprocessing.
        let mut r3 = r.clone();
        r3.content = "new content".to_string();
        r3.content_hash = Some(crate::tools::common::content_hash(&r3.content));
        let (_, skipped) = output.emit_pages_batch(&[r3]).await?;
        assert!(skipped.is_empty(), "hash mismatch must reprocess");
        let mut resp = client
            .query("SELECT content FROM ONLY page:['g', 'https://example.com/a']")
            .await?;
        let row: Option<serde_json::Value> = resp.take(0)?;
        let row = row.expect("page exists");
        assert_eq!(row["content"], "new content");
        Ok(())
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

    #[tokio::test]
    async fn test_redirect_ghost_cleanup() -> anyhow::Result<()> {
        let client = DbClient::connect_mem().await?;
        client
            .use_ns_db("test", &crate::db::unique_test_db())
            .await?;
        client.bootstrap().await?;
        let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));

        async fn page_exists(client: &DbClient, url: &str) -> anyhow::Result<bool> {
            let mut resp = client
                .query("SELECT url FROM ONLY page:['g', $url]")
                .bind(("url", url.to_string()))
                .await?;
            let row: Option<serde_json::Value> = resp.take(0)?;
            Ok(row.is_some())
        }

        // Seed a page under the old URL, with an inbound edge from /src.
        output
            .emit_results(&[result("https://example.com/old", vec![], None)])
            .await?;
        output
            .emit_results(&[result(
                "https://example.com/src",
                vec!["https://example.com/old".to_string()],
                None,
            )])
            .await?;
        assert!(page_exists(&client, "https://example.com/old").await?);

        // The old URL now redirects to /new: the stale /old record (and its
        // edge) must be removed; /new is stored.
        let mut r = result("https://example.com/new", vec![], None);
        r.requested_url = "https://example.com/old".to_string();
        output.emit_results(&[r]).await?;
        assert!(
            !page_exists(&client, "https://example.com/old").await?,
            "redirect ghost must be deleted"
        );
        assert!(page_exists(&client, "https://example.com/new").await?);
        let mut resp = client
            .query("SELECT count() FROM discovered WHERE out = page:['g', 'https://example.com/old'] GROUP ALL")
            .await?;
        let cnt: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(
            cnt.first().and_then(|v| v["count"].as_u64()).unwrap_or(0),
            0,
            "ghost edges must be deleted"
        );

        // Guard: a requested URL that is itself a canonical result in the same
        // batch is still live — it must NOT be deleted.
        let mut a = result("https://example.com/a", vec![], None);
        a.requested_url = "https://example.com/b".to_string(); // a is canonical for b
        let b = result("https://example.com/b", vec![], None); // b requested directly
        output.emit_results(&[a, b]).await?;
        assert!(
            page_exists(&client, "https://example.com/b").await?,
            "same-batch canonical URL must survive"
        );
        assert!(page_exists(&client, "https://example.com/a").await?);

        Ok(())
    }
}
