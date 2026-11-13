//! Batch fetch tool: process a list of URLs without link discovery or BFS.

use crate::Result;
use crate::browser::BrowserSession;
use crate::crawl::output::CrawlOutput;
use crate::crawl::{CrawlResult, extract_and_build};
use crate::tools::common::PageCapture;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use tracing::{info, warn};
use vibeeye_core::ContentFormat;

/// Options that drive a batch fetch job.
#[derive(Debug, Clone)]
pub struct BatchOptions {
    pub urls: Vec<String>,
    pub format: ContentFormat,
    pub timeout_secs: u64,
    pub settle_ms: u64,
    pub concurrency: usize,
    pub outputs: Vec<Arc<dyn CrawlOutput>>,
}

/// Fetch and process every URL in `opts.urls` without discovering or following links.
///
/// Each URL is fetched with the same concurrency and timeout semantics as the crawler,
/// but there is no BFS queue, no depth limit, and no `same_origin` filtering.
pub async fn run(opts: BatchOptions) -> Result<()> {
    let semaphore = Arc::new(Semaphore::new(opts.concurrency.max(1)));
    let mut results: Vec<CrawlResult> = Vec::new();
    let mut total_success = 0usize;
    let mut total_error = 0usize;

    let mut session = BrowserSession::new().map_err(|e| crate::Error::Browser(e.to_string()))?;

    for (idx, url) in opts.urls.iter().enumerate() {
        let permit = match semaphore.clone().acquire_owned().await {
            Ok(p) => p,
            Err(_) => {
                warn!("semaphore closed unexpectedly, stopping batch");
                break;
            }
        };

        let result = fetch_one(url, &mut session, &opts).await;
        drop(permit);

        if result.error.is_some() {
            total_error += 1;
        } else {
            total_success += 1;
        }

        results.push(result);

        if results.len() >= 50 {
            emit_results(&results, &opts.outputs).await?;
            results.clear();
        }

        info!(
            progress = idx + 1,
            total = opts.urls.len(),
            total_success,
            total_error,
            "batch progress"
        );
    }

    if !results.is_empty() {
        emit_results(&results, &opts.outputs).await?;
    }

    info!(
        total_success,
        total_error,
        total = opts.urls.len(),
        "batch complete"
    );
    Ok(())
}

async fn fetch_one(url: &str, session: &mut BrowserSession, opts: &BatchOptions) -> CrawlResult {
    let capture = match tokio::time::timeout(
        Duration::from_secs(opts.timeout_secs),
        do_fetch(url, session, opts.settle_ms),
    )
    .await
    {
        Ok(Ok(c)) => c,
        Ok(Err(e)) => {
            return error_result(url, &opts.format, &e);
        }
        Err(_) => {
            return error_result(
                url,
                &opts.format,
                &crate::Error::Navigation("timeout".into()),
            );
        }
    };

    extract_and_build(url, 0, capture, opts.format, None)
}

async fn do_fetch(url: &str, session: &mut BrowserSession, settle_ms: u64) -> Result<PageCapture> {
    // Batch policy: same capture mechanism as crawl (tools::common), with
    // redirect resolution and localStorage snapshot. Batch previously skipped
    // the HTTP probe; it now gets the real HTTP status too.
    crate::tools::common::capture_page(
        session,
        url,
        crate::tools::common::CaptureOptions {
            settle_ms,
            capture_local_storage: true,
        },
    )
    .await
}

fn error_result(url: &str, format: &ContentFormat, err: &crate::Error) -> CrawlResult {
    let format_str = match format {
        ContentFormat::Markdown => "markdown",
        ContentFormat::Html => "html",
        ContentFormat::Text => "text",
    };
    CrawlResult {
        url: url.to_string(),
        depth: 0,
        content: String::new(),
        format: format_str.to_string(),
        title: None,
        links_found: 0,
        error: Some(err.to_string()),
        http_status: None,
        local_storage: None,
        meta: None,
        links: Vec::new(),
    }
}

async fn emit_results(results: &[CrawlResult], outputs: &[Arc<dyn CrawlOutput>]) -> Result<()> {
    for output in outputs {
        output.emit_results(results).await?;
    }
    Ok(())
}
