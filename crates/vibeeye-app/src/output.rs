//! Output sinks and the shared crawl-result contract.
//!
//! These types are intentionally independent of the browser engine so that
//! database and embedding features compile without the `servo` feature.

use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::io::AsyncWriteExt;
use vibeeye_core::ContentFormat;

/// Result emitted for each successfully crawled page.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CrawlResult {
    pub url: String,
    /// The URL as requested, before any redirect. When it differs from `url`
    /// (the canonical/loaded URL), the old-URL record is a redirect ghost that
    /// the sink should remove. Empty for batch/error results (no ghost cleanup).
    #[serde(default)]
    pub requested_url: String,
    pub depth: u32,
    pub content: String,
    pub format: String,
    pub title: Option<String>,
    pub links_found: usize,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    pub http_status: Option<u16>,
    pub local_storage: Option<HashMap<String, String>>,
    pub meta: Option<serde_json::Value>,
    /// Discovered outbound links (normalized). Internal: used for relation
    /// persistence; skipped in serialization to keep JSONL output compact.
    #[serde(skip, default)]
    pub links: Vec<String>,
    /// SHA-256 of the captured HTML (incremental-crawl skip identity).
    #[serde(default)]
    pub content_hash: Option<String>,
    /// HTTP ETag from the network probe, when present.
    #[serde(default)]
    pub etag: Option<String>,
    /// HTTP Last-Modified from the network probe, when present.
    #[serde(default)]
    pub last_modified: Option<String>,
    /// True when the stored page is already current (same hash + pipeline);
    /// sinks must not re-embed or re-chunk it.
    #[serde(default)]
    pub unchanged: bool,
}

impl CrawlResult {
    /// An error result with no content (fetch/navigation failure). Shared by
    /// the crawl and batch drivers so the empty-result shape lives once.
    pub fn failed(url: &str, depth: u32, format: &ContentFormat, error: &str) -> Self {
        Self {
            url: url.to_string(),
            requested_url: String::new(),
            depth,
            content: String::new(),
            format: format.as_str().to_string(),
            title: None,
            links_found: 0,
            error: Some(error.to_string()),
            filter_reason: None,
            backend: None,
            http_status: None,
            local_storage: None,
            meta: None,
            links: Vec::new(),
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        }
    }

    pub fn filtered(url: &str, depth: u32, format: &ContentFormat, reason: &str) -> Self {
        Self {
            url: url.to_string(),
            requested_url: String::new(),
            depth,
            content: String::new(),
            format: format.as_str().to_string(),
            title: None,
            links_found: 0,
            error: None,
            filter_reason: Some(crate::filter_reasons::FilterReason::normalize(reason)),
            backend: None,
            http_status: None,
            local_storage: None,
            meta: None,
            links: Vec::new(),
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        }
    }

    pub fn with_backend(mut self, backend: &str) -> Self {
        self.backend = Some(backend.to_string());
        self
    }

    pub fn status(&self) -> &'static str {
        if self.error.is_some() {
            "failed"
        } else if self.filter_reason.is_some() {
            "filtered"
        } else if self.unchanged {
            "unchanged"
        } else {
            "indexed"
        }
    }

    /// An error result that preserves an already-captured page's diagnostics
    /// (status, title, freshness) when extraction itself fails. Only the
    /// servo-gated crawl/batch drivers produce a `PageCapture`.
    #[cfg(feature = "servo")]
    pub fn from_failed_capture(
        capture: &crate::tools::common::PageCapture,
        depth: u32,
        format: &ContentFormat,
        meta: Option<serde_json::Value>,
        links_found: usize,
        error: &str,
    ) -> Self {
        Self {
            url: capture.url.clone(),
            requested_url: String::new(),
            depth,
            content: String::new(),
            format: format.as_str().to_string(),
            title: capture.title.clone(),
            links_found,
            error: Some(error.to_string()),
            filter_reason: None,
            backend: None,
            http_status: capture.http_status,
            local_storage: capture.local_storage.clone(),
            meta,
            links: Vec::new(),
            content_hash: capture.content_hash.clone(),
            etag: capture.etag.clone(),
            last_modified: capture.last_modified.clone(),
            unchanged: false,
        }
    }
}

/// Freshness state of a previously persisted page (6.7).
#[derive(Debug, Clone, Default)]
pub struct PageFreshness {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_hash: Option<String>,
    pub pipeline_version: Option<String>,
}

/// Summary of a finished crawl, passed to `CrawlOutput::finish_job`.
#[derive(Debug, Clone, Copy, Default)]
pub struct JobStats {
    pub total: usize,
    pub successful: usize,
    pub unchanged: usize,
    pub filtered: usize,
    pub errors: usize,
    /// True when the crawl itself failed (e.g. a sink error).
    pub failed: bool,
}

/// Abstract output sink for crawl results.
#[async_trait::async_trait]
pub trait CrawlOutput: Send + Sync + std::fmt::Debug {
    async fn emit_results(&self, results: &[CrawlResult]) -> Result<()>;

    /// Called once before the first batch. Default: no-op.
    async fn begin_job(&self, _seed_url: &str) -> Result<()> {
        Ok(())
    }

    /// Called once after the last batch with final counts. Default: no-op.
    async fn finish_job(&self, _stats: JobStats) -> Result<()> {
        Ok(())
    }

    /// Freshness of a previously persisted page, if the sink tracks one.
    /// Crawlers probe this before fetching: a matching ETag skips the fetch
    /// entirely; a matching content hash skips re-chunking/re-embedding.
    /// Default: None (no freshness tracking).
    async fn freshness(&self, _url: &str) -> Option<PageFreshness> {
        None
    }

    /// Current extraction pipeline version, if the sink tracks one. A Layer-1
    /// freshness skip must also match this: a pipeline change (extractor or
    /// chunker fix) invalidates stored content even when the source HTML is
    /// unchanged. Default: None (no pipeline tracking).
    fn pipeline_version(&self) -> Option<String> {
        None
    }
}

/// Append URLs (one per line) to a text file.
#[derive(Debug, Clone)]
pub struct UrlListOutput {
    path: PathBuf,
}

impl UrlListOutput {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

#[async_trait::async_trait]
impl CrawlOutput for UrlListOutput {
    async fn emit_results(&self, results: &[CrawlResult]) -> Result<()> {
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .await
            .map_err(|e| {
                crate::Error::InvalidInput(format!("failed to open URL list file: {e}"))
            })?;

        for result in results {
            if result.error.is_none() && result.filter_reason.is_none() {
                let line = format!("{}\n", result.url);
                file.write_all(line.as_bytes())
                    .await
                    .map_err(|e| crate::Error::InvalidInput(format!("failed to write URL: {e}")))?;
            }
        }
        Ok(())
    }
}

/// Print results as JSON Lines to stdout.
#[derive(Debug)]
pub struct StdoutOutput;

#[async_trait::async_trait]
impl CrawlOutput for StdoutOutput {
    async fn emit_results(&self, results: &[CrawlResult]) -> Result<()> {
        for result in results {
            println!("{}", serde_json::to_string(result).unwrap_or_default());
        }
        Ok(())
    }
}

/// Write results to a directory with a manifest.json.
///
/// Numbering and the manifest persist across `emit_results` calls, so batches
/// never overwrite each other. If the directory already contains a manifest
/// from a previous run, numbering continues after the highest existing index.
#[derive(Debug, Clone)]
pub struct DirectoryOutput {
    dir: PathBuf,
    ext: String,
    state: std::sync::Arc<tokio::sync::Mutex<DirectoryState>>,
}

#[derive(Debug, Default)]
struct DirectoryState {
    next_index: usize,
    manifest: Vec<serde_json::Value>,
    initialized: bool,
}

impl DirectoryOutput {
    pub fn new(dir: PathBuf, ext: impl Into<String>) -> Self {
        Self {
            dir,
            ext: ext.into(),
            state: std::sync::Arc::new(tokio::sync::Mutex::new(DirectoryState::default())),
        }
    }
}

#[async_trait::async_trait]
impl CrawlOutput for DirectoryOutput {
    async fn emit_results(&self, results: &[CrawlResult]) -> Result<()> {
        tokio::fs::create_dir_all(&self.dir).await.map_err(|e| {
            crate::Error::InvalidInput(format!("failed to create output directory: {e}"))
        })?;

        // Initialize once. The manifest read happens outside the lock and the
        // result is re-checked under it, so no `MutexGuard` is held across I/O.
        if !self.state.lock().await.initialized {
            let existing = read_existing_manifest(&self.dir).await;
            let mut state = self.state.lock().await;
            if !state.initialized {
                state.next_index = existing
                    .iter()
                    .filter_map(|entry| {
                        entry
                            .get("file")
                            .and_then(|f| f.as_str())
                            .and_then(|f| f.split('.').next()?.parse::<usize>().ok())
                    })
                    .max()
                    .unwrap_or(0);
                state.manifest = existing;
                state.initialized = true;
            }
        }

        for result in results {
            if result.filter_reason.is_some() {
                continue;
            }
            // Reserve the filename under the lock, write the file with the
            // lock released, then record it only once the write succeeded.
            let filename = {
                let mut state = self.state.lock().await;
                state.next_index += 1;
                format!("{:04}.{}", state.next_index, self.ext)
            };
            let filepath = self.dir.join(&filename);
            tokio::fs::write(&filepath, &result.content)
                .await
                .map_err(|e| crate::Error::InvalidInput(format!("failed to write file: {e}")))?;
            self.state
                .lock()
                .await
                .manifest
                .push(build_manifest_entry(result, &filename));
        }

        // Flush under the lock so concurrent emits cannot overwrite a newer
        // manifest with a stale snapshot. Only this one small write stays
        // inside the guard; the per-page I/O above is the part that must not.
        let state = self.state.lock().await;
        write_manifest(&self.dir, &state.manifest).await
    }
}

async fn read_existing_manifest(dir: &std::path::Path) -> Vec<serde_json::Value> {
    let path = dir.join("manifest.json");
    let Ok(json) = tokio::fs::read_to_string(&path).await else {
        return Vec::new();
    };
    serde_json::from_str(&json).unwrap_or_default()
}

pub fn build_manifest_entry(result: &CrawlResult, filename: &str) -> serde_json::Value {
    serde_json::json!({
        "url": result.url,
        "file": filename,
        "depth": result.depth,
        "title": result.title,
        "links_found": result.links_found,
        "error": result.error,
        "filter_reason": result.filter_reason,
    })
}

pub async fn write_manifest(dir: &std::path::Path, manifest: &[serde_json::Value]) -> Result<()> {
    let path = dir.join("manifest.json");
    let json = serde_json::to_string_pretty(manifest)
        .map_err(|e| crate::Error::InvalidInput(format!("failed to serialize manifest: {e}")))?;
    tokio::fs::write(&path, json)
        .await
        .map_err(|e| crate::Error::InvalidInput(format!("failed to write manifest: {e}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_result(url: &str, content: &str) -> CrawlResult {
        CrawlResult {
            url: url.to_string(),
            requested_url: String::new(),
            depth: 0,
            content: content.to_string(),
            format: "markdown".to_string(),
            title: None,
            links_found: 0,
            error: None,
            filter_reason: None,
            backend: None,
            http_status: Some(200),
            local_storage: None,
            meta: None,
            links: Vec::new(),
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        }
    }

    #[tokio::test]
    async fn test_directory_output_batches_do_not_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let output = DirectoryOutput::new(dir.path().to_path_buf(), "md");

        let batch1: Vec<CrawlResult> = (1..=50)
            .map(|i| make_result(&format!("https://example.com/{i}"), &format!("page {i}")))
            .collect();
        let batch2: Vec<CrawlResult> = (51..=101)
            .map(|i| make_result(&format!("https://example.com/{i}"), &format!("page {i}")))
            .collect();

        output.emit_results(&batch1).await.unwrap();
        output.emit_results(&batch2).await.unwrap();

        for i in 1..=101 {
            let path = dir.path().join(format!("{i:04}.md"));
            assert!(path.exists(), "missing {path:?}");
            let content = std::fs::read_to_string(&path).unwrap();
            assert_eq!(content, format!("page {i}"));
        }

        let manifest: Vec<serde_json::Value> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest.len(), 101);
        assert_eq!(manifest[0]["file"], "0001.md");
        assert_eq!(manifest[100]["file"], "0101.md");
    }

    #[tokio::test]
    async fn test_directory_output_resumes_after_existing_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let output = DirectoryOutput::new(dir.path().to_path_buf(), "md");

        let batch1 = vec![make_result("https://example.com/1", "page 1")];
        output.emit_results(&batch1).await.unwrap();

        // A fresh sink instance (new process/run) must continue numbering.
        let output2 = DirectoryOutput::new(dir.path().to_path_buf(), "md");
        let batch2 = vec![make_result("https://example.com/2", "page 2")];
        output2.emit_results(&batch2).await.unwrap();

        assert!(dir.path().join("0001.md").exists());
        assert!(dir.path().join("0002.md").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("0001.md")).unwrap(),
            "page 1"
        );

        let manifest: Vec<serde_json::Value> = serde_json::from_str(
            &std::fs::read_to_string(dir.path().join("manifest.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(manifest.len(), 2);
    }
}
