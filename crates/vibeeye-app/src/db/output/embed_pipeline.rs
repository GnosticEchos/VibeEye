//! Concurrent embedding orchestration (split from output.rs): chunk
//! preparation, dimension probing, batched embedding with health monitoring,
//! and chunk-record persistence. Child module of `output` so it can reach
//! SurrealOutput's fields and the `embed_and_index` entry point.

use super::*;
use std::time::Instant;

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
    pub(super) async fn embed_and_index(
        &self,
        results: &[CrawlResult],
        page_ids: &HashMap<String, RecordId>,
        config: &crate::config::embeddings::EmbeddingConfig,
    ) -> anyhow::Result<()> {
        let provider = self
            .embed_provider
            .get_or_try_init(|| async {
                anyhow::Ok(std::sync::Arc::new(crate::embed::EmbeddingProvider::new(
                    config,
                )?))
            })
            .await?
            .clone();

        let prepare_started = Instant::now();
        let entries = self.prepare_chunks(results, page_ids, config).await;
        let prepare_ms = prepare_started.elapsed().as_millis();
        if entries.is_empty() {
            tracing::debug!(prepare_ms, "embedding batch had no eligible chunks");
            return Ok(());
        }

        let probe_started = Instant::now();
        let known_dim = self
            .probe_dimension(
                &entries,
                &provider,
                config.dimensions,
                config.alias_for("document"),
            )
            .await?;
        let probe_ms = probe_started.elapsed().as_millis();

        let embed_started = Instant::now();
        let (records, monitor, progress) =
            Self::embed_batches(entries, provider, config, &self.group, known_dim).await?;
        let embed_ms = embed_started.elapsed().as_millis();

        let write_started = Instant::now();
        let count = self
            .insert_chunk_records(records, monitor, progress)
            .await?;
        let write_ms = write_started.elapsed().as_millis();
        tracing::info!(
            pages = results.len(),
            chunks_inserted = count,
            prepare_ms,
            probe_ms,
            embed_ms,
            write_ms,
            "chunk indexing complete"
        );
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
        configured_dimension: Option<usize>,
        alias: &str,
    ) -> anyhow::Result<Option<usize>> {
        if let Some(dimension) = configured_dimension {
            self.client.ensure_embeddings_index(dimension).await?;
            tracing::info!(dimension, "using configured embedding dimension");
            return Ok(Some(dimension));
        }
        let probe_size = entries.len().min(50);
        let probe_texts: Vec<String> = entries[..probe_size]
            .iter()
            .map(|e| e.chunk_text.clone())
            .collect();
        if let Ok(embeddings) = provider.embed_batch_as(alias, &probe_texts).await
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
        let alias = config.alias_for("document").to_string();

        for (batch_idx, batch) in batches.into_iter().enumerate() {
            let provider = provider.clone();
            let monitor = monitor.clone();
            let progress = progress.clone();
            let semaphore = semaphore.clone();
            let group = group.clone();
            let model = model.clone();
            let alias = alias.clone();

            tasks.spawn(async move {
                let _permit = semaphore.acquire().await;
                let texts: Vec<String> = batch.iter().map(|e| e.chunk_text.clone()).collect();
                let start = std::time::Instant::now();
                let embeddings = match provider.embed_batch_as(&alias, &texts).await {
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

                progress.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).inc(records.len() as u64);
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
                let report = monitor.clone();
                progress
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .suspend(|| report.report());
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
                    let message = e.to_string();
                    if let Err(mark_error) = self
                        .client
                        .mark_page_chunk_failure(&page_id, &message)
                        .await
                    {
                        tracing::warn!(%page_label, error = %mark_error, "failed to mark chunk failure");
                    }
                    tracing::warn!(
                        chunk_count = count,
                        %page_label,
                        error = %message,
                        "chunk replacement failed"
                    );
                    failed.push(format!("{page_label}: {message}"));
                }
            }
        }
        if !failed.is_empty() {
            progress
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .finish();
            monitor.report();
            return Err(anyhow::anyhow!(
                "chunk replacement failed for {} page(s); previous chunks were preserved: {}",
                failed.len(),
                failed.join(" | ")
            ));
        }

        progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .finish();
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
