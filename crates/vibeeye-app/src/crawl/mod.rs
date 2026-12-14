//! BFS web crawler built on VibeEye's Servo browser engine.
//!
//! Reuses `navigate_and_capture` for page fetching and the extraction
//! pipeline for content distillation.

use crate::Result;
use crate::browser::BrowserSession;
use crate::extraction;
use crate::tools::common::PageCapture;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use tracing::{debug, info};
use url::Url;
use vibeeye_core::ContentFormat;

mod language;
mod links;
pub mod robots;
pub mod rules;
pub mod sitemap;
#[cfg(feature = "spider-crawl")]
pub mod spider_driver;
pub mod validator;

pub use crate::output;
pub use crate::output::{CrawlResult, build_manifest_entry, write_manifest};
pub use language::LanguagePolicy;
pub use links::{
    extract_links, extract_markdown_links, is_same_origin, is_same_site, normalize_url,
};
pub use rules::UrlRules;

/// Options that drive a crawl job.
#[derive(Debug, Clone)]
pub struct CrawlOptions {
    pub url: String,
    pub seed_urls: Vec<String>,
    /// Maximum crawl depth (None = unlimited).
    pub max_depth: Option<u32>,
    /// Maximum pages to crawl (None = unlimited).
    pub max_pages: Option<usize>,
    /// Maximum URLs to discover before stopping (None = unlimited).
    pub max_discovered_urls: Option<usize>,
    pub format: ContentFormat,
    pub respect_robots: bool,
    pub requests_per_second: f64,
    pub same_origin: bool,
    pub timeout_secs: u64,
    pub use_sitemap: bool,
    pub settle_ms: u64,
    /// Which languages may enter the corpus (default: all).
    pub language_policy: LanguagePolicy,
    /// Queue-time URL exclusions (default: none).
    pub url_rules: UrlRules,
    pub outputs: Vec<std::sync::Arc<dyn output::CrawlOutput>>,
}

mod capture;
mod frontier;
#[cfg(test)]
mod tests;

use capture::*;
use frontier::*;

// Re-exported for sibling modules (batch) and the spider driver.
pub(crate) use capture::{etag_weak_eq, extract_and_build, format_name};

/// Run a BFS crawl starting from `opts.url`.
///
/// Results are either streamed as JSON Lines to stdout (when
/// `output_dir` is `None`) or written as individual files into
/// `output_dir`.
pub async fn run(opts: CrawlOptions) -> Result<()> {
    let base_url = Url::parse(&opts.url)
        .map_err(|e| crate::Error::InvalidInput(format!("invalid seed URL: {e}")))?;

    let origin = origin_key(&base_url);

    // Pass the seed URL (opts.url) to build_queue for sitemap fetching
    // This allows sitemap to be fetched from the correct path (e.g., /docs/sitemap.xml)
    let (mut queue, mut visited) = build_queue(&opts, &opts.url).await;
    // Robots rules are per-origin: with cross-origin crawling enabled, each
    // new origin's robots.txt is fetched lazily and cached.
    let mut robots_cache: HashMap<String, robots::RobotsTxt> = HashMap::new();
    robots_cache.insert(origin.clone(), load_robots(&opts, &origin).await);
    let mut host_last_request: HashMap<String, Instant> = HashMap::new();
    let mut results: Vec<CrawlResult> = Vec::new();
    let mut total_crawled = 0usize;
    let mut total_successful = 0usize;
    let mut total_unchanged = 0usize;
    let mut total_filtered = 0usize;
    let mut total_errors = 0usize;
    let mut total_rate_limit_ms = 0u128;

    let mut session = BrowserSession::queued()
        .await
        .map_err(|e| crate::Error::Browser(e.to_string()))?;

    begin_jobs(&opts.outputs, &opts.url).await?;

    const EMIT_BATCH_SIZE: usize = 50;
    let emit_semaphore = Arc::new(Semaphore::new(2));
    let mut emit_handles: Vec<tokio::task::JoinHandle<Result<()>>> = Vec::new();

    while let Some((url, depth)) = queue.pop_front() {
        if let Some(max) = opts.max_pages
            && total_crawled >= max
        {
            info!("reached max_pages limit ({}) — stopping crawl", max);
            break;
        }
        let url_origin = Url::parse(&url).map(|u| origin_key(&u)).unwrap_or_default();
        if !robots_cache.contains_key(&url_origin) {
            let policy = load_robots(&opts, &url_origin).await;
            robots_cache.insert(url_origin.clone(), policy);
        }
        let robots = &robots_cache[&url_origin];
        if !should_crawl_page(depth, &url, robots, &opts) {
            let result =
                CrawlResult::filtered(&url, depth, &opts.format, "robots").with_backend("servo");
            total_crawled += 1;
            total_filtered += 1;
            results.push(result);
            info!(url = %url, depth = depth, queue_size = queue.len(), completed = total_crawled, "filtered page");
            continue;
        }

        if total_crawled > 0 && total_crawled.is_multiple_of(25) {
            session.restart_if_unhealthy().await?;
        }

        let rate_started = Instant::now();
        apply_rate_limit(&url, &opts, &mut host_last_request).await;
        total_rate_limit_ms += rate_started.elapsed().as_millis();

        let mut result = crawl_one_page(
            &url,
            depth,
            &base_url,
            &opts,
            &mut visited,
            &mut queue,
            &mut session,
        )
        .await;
        result.backend = Some("servo".to_string());
        total_crawled += 1;
        match result.status() {
            "failed" => total_errors += 1,
            "filtered" => total_filtered += 1,
            "unchanged" => total_unchanged += 1,
            _ => total_successful += 1,
        }
        results.push(result);
        info!(
            url = %url,
            depth = depth,
            queue_size = queue.len(),
            completed = total_crawled,
            "crawled page"
        );

        // Log health status every 50 pages
        if total_crawled.is_multiple_of(50) {
            BrowserSession::log_health_status();
        }

        if results.len() >= EMIT_BATCH_SIZE {
            let batch = std::mem::take(&mut results);
            let opts = opts.clone();
            let sem = emit_semaphore.clone();
            let handle = tokio::spawn(async move {
                let _permit = sem.acquire().await;
                emit_results(&batch, &opts).await
            });
            emit_handles.push(handle);
        }
    }

    // Final batch
    if !results.is_empty() {
        emit_results(&results, &opts).await?;
    }

    // Wait for all background emit tasks; any sink failure fails the crawl.
    let mut first_emit_error: Option<crate::Error> = None;
    for handle in emit_handles {
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                tracing::error!(error = %e, "background emit failed");
                if first_emit_error.is_none() {
                    first_emit_error = Some(e);
                }
            }
            Err(e) => {
                tracing::error!(error = %e, "emit task panicked");
                if first_emit_error.is_none() {
                    first_emit_error = Some(crate::Error::InvalidInput(format!(
                        "emit task panicked: {e}"
                    )));
                }
            }
        }
    }

    let _ = session.close().await;

    let failed = first_emit_error.is_some();
    let finish_err = finish_jobs(
        &opts.outputs,
        crate::output::JobStats {
            total: total_crawled,
            successful: total_successful,
            unchanged: total_unchanged,
            filtered: total_filtered,
            errors: total_errors,
            failed,
        },
    )
    .await;
    if first_emit_error.is_none() {
        first_emit_error = finish_err;
    }

    info!(
        total = total_crawled,
        successful = total_successful,
        unchanged = total_unchanged,
        filtered = total_filtered,
        errors = total_errors,
        rate_limit_ms = total_rate_limit_ms,
        "crawl complete"
    );

    if let Some(e) = first_emit_error {
        return Err(e);
    }

    Ok(())
}

async fn crawl_one_page(
    url: &str,
    depth: u32,
    base_url: &Url,
    opts: &CrawlOptions,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, u32)>,
    session: &mut BrowserSession,
) -> CrawlResult {
    if let Some(reason) = opts.language_policy.path_rejection(url) {
        tracing::debug!(%url, %reason, "filtered by locale-path policy");
        return CrawlResult::filtered(url, depth, &opts.format, &reason).with_backend("servo");
    }

    // Single HTTP probe per page: reused for the freshness check and the
    // capture (BUG-2 — previously probed twice with separate clients).
    let probe_started = Instant::now();
    let metadata = if std::env::var_os("VIBEYE_TEST_STUB").is_some() {
        None
    } else {
        crate::tools::common::resolve_url_metadata(url).await
    };
    let probe_ms = probe_started.elapsed().as_millis();
    // Language policy gate: reject non-allowed languages from the probe alone,
    // before the freshness check and before any Servo render. The probe's
    // Content-Language header and static body carry the signals; when the probe
    // failed there is nothing to judge, so the page proceeds.
    if let Some(meta) = &metadata
        && let Some(reason) = opts.language_policy.rejection(
            meta.content_language.as_deref(),
            meta.static_html.as_deref(),
        )
    {
        tracing::debug!(%url, %reason, "skipped by language policy");
        return CrawlResult::filtered(url, depth, &opts.format, &reason).with_backend("servo");
    }

    // Incremental crawl, layer 1 (6.7): if a freshness-tracking sink knows
    // this page and the HTTP probe returns the same ETag, skip the fetch.
    // Unchanged results carry no content (sinks that don't track freshness
    // return None and always get full fetches).
    if let Some(meta) = &metadata {
        // Pages are stored under the post-redirect canonical URL, so the
        // freshness lookup must use meta.final_url, not the requested URL.
        for output in &opts.outputs {
            if let Some(fresh) = output.freshness(&meta.final_url).await {
                let etag_hit = etag_weak_eq(fresh.etag.as_deref(), meta.etag.as_deref());
                let lm_hit = meta.last_modified.is_some()
                    && fresh.last_modified.as_deref() == meta.last_modified.as_deref();
                // A pipeline change invalidates stored content even when the
                // source is unchanged, so only skip when the pipeline matches.
                let pipeline_ok = match output.pipeline_version() {
                    Some(current) => fresh.pipeline_version.as_deref() == Some(current.as_str()),
                    None => true,
                };
                if (etag_hit || lm_hit) && pipeline_ok {
                    debug!(%url, etag_hit, lm_hit, "unchanged (freshness match), skipping fetch");
                    // Skip rendering, not discovery: the probe's static body
                    // still feeds the BFS frontier.
                    let page_url = Url::parse(&meta.final_url).unwrap_or_else(|_| base_url.clone());
                    let links: Vec<String> = meta
                        .static_html
                        .as_deref()
                        .map(|h| extract_body_links(h, &page_url, meta.content_type.as_deref()))
                        .unwrap_or_default();
                    enqueue_discovered_links(&links, depth, &page_url, opts, visited, queue);
                    let links_found = links.len();
                    return CrawlResult {
                        url: meta.final_url.clone(),
                        requested_url: url.to_string(),
                        depth,
                        content: String::new(),
                        format: format_name(&opts.format),
                        title: None,
                        links_found,
                        error: None,
                        filter_reason: None,
                        backend: None,
                        http_status: Some(meta.status),
                        local_storage: None,
                        meta: None,
                        links,
                        content_hash: fresh.content_hash,
                        etag: meta.etag.clone(),
                        last_modified: meta.last_modified.clone(),
                        unchanged: true,
                    };
                }
            }
        }
    }

    let capture_started = Instant::now();
    let capture = match fetch_with_session(url, session, opts, metadata).await {
        Ok(c) => c,
        Err(err) => return error_result(url, depth, &opts.format, &err),
    };
    let capture_ms = capture_started.elapsed().as_millis();

    // Run page validation before any further processing
    let validator = validator::PageValidator::default();
    if let Err(reason) = validator.validate(&capture) {
        let filter_reason = crate::filter_reasons::FilterReason::classify(&reason)
            .map(|reason| reason.as_str().to_owned());
        return CrawlResult {
            url: url.to_string(),
            requested_url: url.to_string(),
            depth,
            content: String::new(),
            format: format_name(&opts.format),
            title: capture.title,
            links_found: 0,
            error: filter_reason.is_none().then_some(reason),
            filter_reason,
            backend: None,
            http_status: capture.http_status,
            local_storage: capture.local_storage,
            meta: None,
            links: Vec::new(),
            content_hash: None,
            etag: None,
            last_modified: None,
            unchanged: false,
        };
    }

    // Use the actual loaded page URL for resolving relative links.
    // The browser may have redirected (e.g. /book -> /book/), so capture.url
    // reflects the true base for relative href resolution.
    let page_url = Url::parse(&capture.url).unwrap_or_else(|_| base_url.clone());

    // Text-family captures (Markdown/JSON/…) bypass the DOM-link comparison:
    // there is no rendered DOM to compare against.
    let verbatim = capture.content_type.as_deref().is_some_and(|ct| {
        crate::tools::content_type::classify(Some(ct), &capture.html)
            == crate::tools::content_type::BodyKind::Verbatim
    });

    let chosen: Vec<String> = if verbatim {
        extract_body_links(&capture.html, &page_url, capture.content_type.as_deref())
    } else {
        // Compare raw HTML links vs live DOM links to decide if page is SPA-rendered
        let raw_links = extract_links(&capture.html, &page_url);
        let dom_links = session.get_dom_links().await.unwrap_or_default();
        let use_dom = dom_links.len() > raw_links.len().saturating_mul(2) && dom_links.len() > 5;
        if use_dom {
            debug!(%url, raw = raw_links.len(), dom = dom_links.len(), "using rendered DOM links");
            dom_links
        } else {
            raw_links
        }
    };
    // Same-origin is scoped to the page being crawled (matches the spider
    // driver), not the fixed seed. This lets sitemap-seeded subdomain branches
    // (e.g. v2.tauri.app from a tauri.app root) follow their own links while
    // still blocking cross-origin hops.
    enqueue_discovered_links(&chosen, depth, &page_url, opts, visited, queue);

    // Same-origin-filtered, normalized links for relation persistence.
    let links: Vec<String> = chosen
        .iter()
        .map(|l| normalize_url(l))
        .filter(|l| !opts.same_origin || is_same_origin(l, &page_url))
        .collect();

    let meta = extract_structured_meta(session).await.ok();
    let extract_started = Instant::now();
    let mut result = extract_and_build(url, depth, capture, opts.format, meta);
    result.links = links;
    tracing::debug!(
        %url,
        probe_ms,
        capture_ms,
        extract_ms = extract_started.elapsed().as_millis(),
        "page phase timings"
    );
    result
}

pub(crate) async fn emit_results(results: &[CrawlResult], opts: &CrawlOptions) -> Result<()> {
    for output in &opts.outputs {
        output.emit_results(results).await?;
    }
    Ok(())
}

/// Notify every sink that a crawl job is starting (DRY-6: shared by the BFS
/// and spider drivers).
pub(crate) async fn begin_jobs(
    outputs: &[Arc<dyn output::CrawlOutput>],
    seed_url: &str,
) -> Result<()> {
    for output in outputs {
        output.begin_job(seed_url).await?;
    }
    Ok(())
}

/// Notify every sink that the job finished, logging individual failures and
/// returning the first error (if any) so the caller can decide fatality.
pub(crate) async fn finish_jobs(
    outputs: &[Arc<dyn output::CrawlOutput>],
    stats: crate::output::JobStats,
) -> Option<crate::Error> {
    let mut first_error = None;
    for output in outputs {
        if let Err(e) = output.finish_job(stats).await {
            tracing::error!(error = %e, "finish_job failed");
            if first_error.is_none() {
                first_error = Some(e);
            }
        }
    }
    first_error
}
