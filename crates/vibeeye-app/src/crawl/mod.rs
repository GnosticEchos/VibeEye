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

mod links;
pub mod robots;
pub mod sitemap;
#[cfg(feature = "spider-crawl")]
pub mod spider_driver;
pub mod validator;

pub use crate::output;
pub use crate::output::{CrawlResult, build_manifest_entry, write_manifest};
pub use links::{extract_links, is_same_origin, normalize_url};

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
    pub outputs: Vec<std::sync::Arc<dyn output::CrawlOutput>>,
}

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
    let mut total_errors = 0usize;

    let mut session = BrowserSession::queued()
        .await
        .map_err(|e| crate::Error::Browser(e.to_string()))?;

    for output in &opts.outputs {
        output.begin_job(&opts.url).await?;
    }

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
            continue;
        }

        if total_crawled > 0 && total_crawled.is_multiple_of(25) {
            session.restart_if_unhealthy().await?;
        }

        apply_rate_limit(&url, &opts, &mut host_last_request).await;

        let result = crawl_one_page(
            &url,
            depth,
            &base_url,
            &opts,
            &mut visited,
            &mut queue,
            &mut session,
        )
        .await;
        total_crawled += 1;
        if result.error.is_some() {
            total_errors += 1;
        } else {
            total_successful += 1;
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
    for output in &opts.outputs {
        if let Err(e) = output
            .finish_job(crate::output::JobStats {
                total: total_crawled,
                successful: total_successful,
                errors: total_errors,
                failed,
            })
            .await
        {
            tracing::error!(error = %e, "finish_job failed");
            if first_emit_error.is_none() {
                first_emit_error = Some(e);
            }
        }
    }

    info!(
        total = total_crawled,
        successful = total_successful,
        errors = total_errors,
        "crawl complete"
    );

    if let Some(e) = first_emit_error {
        return Err(e);
    }

    Ok(())
}

async fn build_queue(
    opts: &CrawlOptions,
    seed_url: &str,
) -> (VecDeque<(String, u32)>, HashSet<String>) {
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();

    if opts.use_sitemap {
        // Fetch sitemap from the seed URL path (e.g., https://example.com/docs → https://example.com/docs/sitemap.xml)
        for url in sitemap::fetch_sitemap(seed_url).await {
            let normalized = normalize_url(&url);
            if !visited.contains(&normalized)
                && opts.max_pages.is_none_or(|max| visited.len() < max)
            {
                visited.insert(normalized.clone());
                queue.push_back((normalized, 0));
            }
        }
    }

    // Use curated seed URLs when provided, otherwise fall back to single url
    let seeds: Vec<String> = if opts.seed_urls.is_empty() {
        vec![opts.url.clone()]
    } else {
        opts.seed_urls.clone()
    };

    for url in &seeds {
        let seed = normalize_url(url);
        if !visited.contains(&seed) {
            visited.insert(seed.clone());
            queue.push_back((seed, 0));
        }
    }

    (queue, visited)
}

async fn load_robots(opts: &CrawlOptions, origin: &str) -> robots::RobotsTxt {
    if opts.respect_robots {
        robots::RobotsTxt::fetch(origin).await
    } else {
        robots::RobotsTxt::default()
    }
}

/// Origin identity including non-default port: http://host[:port].
pub(crate) fn origin_key(url: &Url) -> String {
    let mut key = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""));
    if let Some(port) = url.port() {
        key.push_str(&format!(":{port}"));
    }
    key
}

fn should_crawl_page(
    depth: u32,
    url: &str,
    robots: &robots::RobotsTxt,
    opts: &CrawlOptions,
) -> bool {
    if let Some(max_depth) = opts.max_depth
        && depth > max_depth
    {
        return false;
    }
    !robots_blocks(robots, url)
}

fn robots_blocks(robots: &robots::RobotsTxt, url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let allowed = robots.is_allowed(parsed.path());
    if !allowed {
        tracing::debug!(%url, "blocked by robots.txt");
    }
    !allowed
}

async fn apply_rate_limit(
    url: &str,
    opts: &CrawlOptions,
    host_last_request: &mut HashMap<String, Instant>,
) {
    let Ok(parsed) = Url::parse(url) else { return };
    let host = parsed.host_str().unwrap_or("").to_string();
    let min_interval = Duration::from_secs_f64(1.0 / opts.requests_per_second.max(0.01));
    if let Some(last) = host_last_request.get(&host) {
        let elapsed = last.elapsed();
        if elapsed < min_interval {
            tokio::time::sleep(min_interval - elapsed).await;
        }
    }
    host_last_request.insert(host, Instant::now());
}

async fn fetch_with_session(
    url: &str,
    session: &mut BrowserSession,
    opts: &CrawlOptions,
) -> Result<PageCapture> {
    let result = tokio::time::timeout(
        Duration::from_secs(opts.timeout_secs),
        do_fetch(
            url,
            session,
            opts.settle_ms,
            Duration::from_secs(opts.timeout_secs),
        ),
    )
    .await;

    match result {
        Ok(Ok(c)) => Ok(c),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(crate::Error::Navigation("timeout".into())),
    }
}

async fn do_fetch(
    url: &str,
    session: &mut BrowserSession,
    settle_ms: u64,
    load_timeout: Duration,
) -> Result<PageCapture> {
    // Crawl policy: settle with the crawl's configured time and snapshot
    // localStorage. The capture mechanism itself is shared (tools::common).
    crate::tools::common::capture_page(
        session,
        url,
        crate::tools::common::CaptureOptions {
            settle_ms,
            capture_local_storage: true,
            load_timeout: Some(load_timeout),
        },
    )
    .await
}

fn error_result(url: &str, depth: u32, format: &ContentFormat, err: &crate::Error) -> CrawlResult {
    CrawlResult {
        url: url.to_string(),
        depth,
        content: String::new(),
        format: format_name(format),
        title: None,
        links_found: 0,
        error: Some(err.to_string()),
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

#[cfg(test)]
fn enqueue_discovered(
    html: &str,
    depth: u32,
    base_url: &Url,
    opts: &CrawlOptions,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, u32)>,
) {
    if let Some(max_depth) = opts.max_depth
        && depth >= max_depth
    {
        return;
    }
    let links = extract_links(html, base_url);
    enqueue_discovered_links(&links, depth, base_url, opts, visited, queue);
}

/// Metrics for understanding link discovery behavior.
#[derive(Debug, Default)]
struct LinkDiscoveryMetrics {
    total_links: usize,
    same_origin_filtered: usize,
    already_visited: usize,
    max_discovered_limited: usize,
    enqueued: usize,
}

impl LinkDiscoveryMetrics {
    fn log(&self, url: &str) {
        if self.total_links == 0 {
            return;
        }
        debug!(
            url,
            total = self.total_links,
            same_origin_filtered = self.same_origin_filtered,
            already_visited = self.already_visited,
            max_limited = self.max_discovered_limited,
            enqueued = self.enqueued,
            "link discovery metrics"
        );
    }
}

fn enqueue_discovered_links(
    links: &[String],
    depth: u32,
    base_url: &Url,
    opts: &CrawlOptions,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, u32)>,
) {
    if let Some(max_depth) = opts.max_depth
        && depth >= max_depth
    {
        return;
    }

    let mut metrics = LinkDiscoveryMetrics {
        total_links: links.len(),
        ..Default::default()
    };

    for link in links {
        if opts.same_origin && !is_same_origin(link, base_url) {
            metrics.same_origin_filtered += 1;
            continue;
        }
        let normalized = normalize_url(link);
        let can_enqueue = !visited.contains(&normalized)
            && opts
                .max_discovered_urls
                .is_none_or(|max| visited.len() < max);

        if !can_enqueue {
            if visited.contains(&normalized) {
                metrics.already_visited += 1;
            } else {
                metrics.max_discovered_limited += 1;
            }
            continue;
        }

        visited.insert(normalized.clone());
        queue.push_back((normalized, depth + 1));
        metrics.enqueued += 1;
    }

    metrics.log(base_url.as_str());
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
    // Incremental crawl, layer 1 (6.7): if a freshness-tracking sink knows
    // this page and the HTTP probe returns the same ETag, skip the fetch.
    // Unchanged results carry no content (sinks that don't track freshness
    // return None and always get full fetches).
    if let Some(meta) = crate::tools::common::resolve_url_metadata(url).await {
        for output in &opts.outputs {
            if let Some(fresh) = output.freshness(url).await {
                let etag_hit = meta.etag.is_some() && fresh.etag.as_deref() == meta.etag.as_deref();
                let lm_hit = meta.last_modified.is_some()
                    && fresh.last_modified.as_deref() == meta.last_modified.as_deref();
                if etag_hit || lm_hit {
                    debug!(%url, etag_hit, lm_hit, "unchanged (freshness match), skipping fetch");
                    // Skip rendering, not discovery: the probe's static body
                    // still feeds the BFS frontier.
                    let page_url = Url::parse(url).unwrap_or_else(|_| base_url.clone());
                    let links: Vec<String> = meta
                        .static_html
                        .as_deref()
                        .map(|h| extract_links(h, &page_url))
                        .unwrap_or_default();
                    enqueue_discovered_links(&links, depth, base_url, opts, visited, queue);
                    let links_found = links.len();
                    return CrawlResult {
                        url: url.to_string(),
                        depth,
                        content: String::new(),
                        format: format_name(&opts.format),
                        title: None,
                        links_found,
                        error: None,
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

    let capture = match fetch_with_session(url, session, opts).await {
        Ok(c) => c,
        Err(err) => return error_result(url, depth, &opts.format, &err),
    };

    // Run page validation before any further processing
    let validator = validator::PageValidator::default();
    if let Err(reason) = validator.validate(&capture) {
        return CrawlResult {
            url: url.to_string(),
            depth,
            content: String::new(),
            format: format_name(&opts.format),
            title: capture.title,
            links_found: 0,
            error: Some(reason),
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

    // Compare raw HTML links vs live DOM links to decide if page is SPA-rendered
    let raw_links = extract_links(&capture.html, &page_url);
    let dom_links = session.get_dom_links().await.unwrap_or_default();
    let use_dom = dom_links.len() > raw_links.len().saturating_mul(2) && dom_links.len() > 5;

    if use_dom {
        debug!(%url, raw = raw_links.len(), dom = dom_links.len(), "using rendered DOM links");
        enqueue_discovered_links(&dom_links, depth, base_url, opts, visited, queue);
    } else {
        enqueue_discovered_links(&raw_links, depth, base_url, opts, visited, queue);
    }

    // Same-origin-filtered, normalized links for relation persistence.
    let chosen: &[String] = if use_dom { &dom_links } else { &raw_links };
    let links: Vec<String> = chosen
        .iter()
        .map(|l| normalize_url(l))
        .filter(|l| !opts.same_origin || is_same_origin(l, base_url))
        .collect();

    let meta = extract_structured_meta(session).await.ok();
    let mut result = extract_and_build(url, depth, capture, opts.format, meta);
    result.links = links;
    result
}

pub(crate) fn extract_and_build(
    _url: &str,
    depth: u32,
    capture: PageCapture,
    format: ContentFormat,
    meta: Option<serde_json::Value>,
) -> CrawlResult {
    let page_url =
        Url::parse(&capture.url).unwrap_or_else(|_| Url::parse("http://localhost").unwrap());
    let links_found = extract_links(&capture.html, &page_url).len();

    match extraction::extract(&capture.html, format) {
        Ok(content) => CrawlResult {
            url: capture.url.clone(),
            depth,
            content,
            format: format_name(&format),
            title: capture.title,
            links_found,
            error: None,
            http_status: capture.http_status,
            local_storage: capture.local_storage,
            meta,
            links: Vec::new(),
            content_hash: capture.content_hash.clone(),
            etag: capture.etag.clone(),
            last_modified: capture.last_modified.clone(),
            unchanged: false,
        },
        Err(e) => CrawlResult {
            url: capture.url,
            depth,
            content: String::new(),
            format: format_name(&format),
            title: capture.title,
            links_found,
            error: Some(e.to_string()),
            http_status: capture.http_status,
            local_storage: capture.local_storage,
            meta,
            links: Vec::new(),
            content_hash: capture.content_hash.clone(),
            etag: capture.etag.clone(),
            last_modified: capture.last_modified.clone(),
            unchanged: false,
        },
    }
}

pub(crate) fn format_name(fmt: &ContentFormat) -> String {
    match fmt {
        ContentFormat::Markdown => "markdown".to_string(),
        ContentFormat::Html => "html".to_string(),
        ContentFormat::Text => "text".to_string(),
    }
}

#[cfg(test)]
fn file_extension(fmt: &ContentFormat) -> &'static str {
    match fmt {
        ContentFormat::Markdown => "md",
        ContentFormat::Html => "html",
        ContentFormat::Text => "txt",
    }
}

async fn extract_structured_meta(session: &BrowserSession) -> Result<serde_json::Value> {
    let json_ld = session
        .eval_js(
            r#"
            JSON.stringify(
                Array.from(document.querySelectorAll('script[type="application/ld+json"]'))
                    .map(s => { try { return JSON.parse(s.innerText); } catch(e) { return null; }})
                    .filter(x => x !== null)
            )
        "#,
        )
        .await
        .unwrap_or_else(|_| "[]".to_string());

    let og = session
        .eval_js(
            r#"
            const props = {};
            document.querySelectorAll('meta[property^="og:"]').forEach(m => {
                props[m.getAttribute('property')] = m.getAttribute('content');
            });
            JSON.stringify(props);
        "#,
        )
        .await
        .unwrap_or_else(|_| "{}".to_string());

    Ok(serde_json::json!({
        "json_ld": serde_json::from_str::<serde_json::Value>(&json_ld).unwrap_or(serde_json::Value::Null),
        "open_graph": serde_json::from_str::<serde_json::Value>(&og).unwrap_or(serde_json::Value::Null),
    }))
}

pub(crate) async fn emit_results(results: &[CrawlResult], opts: &CrawlOptions) -> Result<()> {
    for output in &opts.outputs {
        output.emit_results(results).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[test]
    fn test_format_name() {
        assert_eq!(format_name(&ContentFormat::Markdown), "markdown");
        assert_eq!(format_name(&ContentFormat::Html), "html");
        assert_eq!(format_name(&ContentFormat::Text), "text");
    }

    #[test]
    fn test_file_extension() {
        assert_eq!(file_extension(&ContentFormat::Markdown), "md");
        assert_eq!(file_extension(&ContentFormat::Html), "html");
        assert_eq!(file_extension(&ContentFormat::Text), "txt");
    }

    #[test]
    fn test_should_crawl_page_depth_limit() {
        let robots = robots::RobotsTxt::default();
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        assert!(should_crawl_page(0, "https://example.com/", &robots, &opts));
        assert!(should_crawl_page(2, "https://example.com/", &robots, &opts));
        assert!(!should_crawl_page(
            3,
            "https://example.com/",
            &robots,
            &opts
        ));
    }

    #[test]
    fn test_should_crawl_page_respects_robots() {
        let robots = robots::RobotsTxt::parse("User-agent: *\nDisallow: /private/\n");
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: true,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        assert!(should_crawl_page(
            0,
            "https://example.com/public",
            &robots,
            &opts
        ));
        assert!(!should_crawl_page(
            0,
            "https://example.com/private/page",
            &robots,
            &opts
        ));
    }

    #[test]
    fn test_enqueue_discovered_adds_links() {
        let html = r#"
            <html><body>
            <a href="/page1">Page 1</a>
            <a href="/page2">Page 2</a>
            <a href="https://other.com/page">External</a>
            </body></html>
        "#;
        let base_url = Url::parse("https://example.com").unwrap();
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert("https://example.com/".to_string());

        enqueue_discovered(html, 0, &base_url, &opts, &mut visited, &mut queue);

        // Two internal links should be enqueued
        assert_eq!(queue.len(), 2);
        let urls: Vec<_> = queue.iter().map(|(u, _)| u.as_str()).collect();
        assert!(urls.contains(&"https://example.com/page1"));
        assert!(urls.contains(&"https://example.com/page2"));
        // External link should be skipped due to same_origin=true
        assert!(!urls.contains(&"https://other.com/page"));
    }

    #[test]
    fn test_enqueue_discovered_allows_external_when_same_origin_false() {
        let html = r#"
            <html><body>
            <a href="https://other.com/page">External</a>
            </body></html>
        "#;
        let base_url = Url::parse("https://example.com").unwrap();
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: false,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert("https://example.com/".to_string());

        enqueue_discovered(html, 0, &base_url, &opts, &mut visited, &mut queue);

        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].0, "https://other.com/page");
    }

    #[test]
    fn test_enqueue_discovered_respects_max_depth() {
        let html = r#"<html><body><a href="/page1">Page 1</a></body></html>"#;
        let base_url = Url::parse("https://example.com").unwrap();
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert("https://example.com/".to_string());

        // At depth == max_depth, no new links should be enqueued
        enqueue_discovered(html, 2, &base_url, &opts, &mut visited, &mut queue);
        assert!(queue.is_empty());
    }

    #[test]
    fn test_enqueue_discovered_deduplicates() {
        let html = r#"
            <html><body>
            <a href="/page1">Page 1</a>
            <a href="/page1">Page 1 again</a>
            </body></html>
        "#;
        let base_url = Url::parse("https://example.com").unwrap();
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };
        let mut visited = HashSet::new();
        let mut queue = VecDeque::new();
        visited.insert("https://example.com/".to_string());

        enqueue_discovered(html, 0, &base_url, &opts, &mut visited, &mut queue);

        // Same link twice should only enqueue once
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn test_error_result_format() {
        let err = crate::Error::Navigation("timeout".to_string());
        let result = error_result("https://example.com/", 1, &ContentFormat::Markdown, &err);
        assert_eq!(result.url, "https://example.com/");
        assert_eq!(result.depth, 1);
        assert_eq!(result.format, "markdown");
        assert!(result.error.is_some());
        assert!(result.content.is_empty());
        assert_eq!(result.links_found, 0);
    }

    use crate::crawl::output::CrawlOutput;

    #[tokio::test]
    async fn test_write_to_directory_creates_files() {
        let temp_dir = tempfile::tempdir().unwrap();
        let output_dir = temp_dir.path().join("output");

        let results = vec![
            CrawlResult {
                url: "https://example.com/".to_string(),
                depth: 0,
                content: "page 1 content".to_string(),
                format: "md".to_string(),
                title: Some("Page 1".to_string()),
                links_found: 2,
                error: None,
                http_status: None,
                local_storage: None,
                meta: None,
                links: Vec::new(),
                content_hash: None,
                etag: None,
                last_modified: None,
                unchanged: false,
            },
            CrawlResult {
                url: "https://example.com/page2".to_string(),
                depth: 1,
                content: "page 2 content".to_string(),
                format: "md".to_string(),
                title: Some("Page 2".to_string()),
                links_found: 0,
                error: None,
                http_status: None,
                local_storage: None,
                meta: None,
                links: Vec::new(),
                content_hash: None,
                etag: None,
                last_modified: None,
                unchanged: false,
            },
        ];

        let output = output::DirectoryOutput::new(output_dir.clone(), "md");
        output.emit_results(&results).await.unwrap();

        assert!(output_dir.exists());
        assert!(output_dir.join("0001.md").exists());
        assert!(output_dir.join("0002.md").exists());
        assert!(output_dir.join("manifest.json").exists());

        let content = std::fs::read_to_string(output_dir.join("0001.md")).unwrap();
        assert_eq!(content, "page 1 content");

        let manifest = std::fs::read_to_string(output_dir.join("manifest.json")).unwrap();
        let manifest_json: serde_json::Value = serde_json::from_str(&manifest).unwrap();
        let arr = manifest_json.as_array().unwrap();
        assert_eq!(arr.len(), 2);
        assert_eq!(arr[0]["url"], "https://example.com/");
        assert_eq!(arr[1]["url"], "https://example.com/page2");
    }

    #[test]
    fn test_build_queue_without_sitemap() {
        let opts = CrawlOptions {
            url: "https://example.com".to_string(),
            seed_urls: vec![],
            max_depth: Some(2),
            max_pages: Some(10),
            max_discovered_urls: None,
            format: ContentFormat::Markdown,
            respect_robots: false,
            requests_per_second: 100.0,
            same_origin: true,
            timeout_secs: 5,
            use_sitemap: false,
            settle_ms: 2000,
            outputs: vec![std::sync::Arc::new(output::StdoutOutput)],
        };

        let rt = tokio::runtime::Runtime::new().unwrap();
        let (queue, visited) =
            rt.block_on(async { build_queue(&opts, "https://example.com").await });

        assert_eq!(queue.len(), 1);
        assert_eq!(queue[0].0, "https://example.com/");
        assert_eq!(queue[0].1, 0);
        assert!(visited.contains("https://example.com/"));
    }

    #[test]
    fn test_extract_and_build_success() {
        let capture = PageCapture {
            url: "https://example.com/".to_string(),
            html: "<html><head><title>Test Page</title></head><body>Hello</body></html>"
                .to_string(),
            title: Some("Test Page".to_string()),
            http_status: None,
            local_storage: None,
            etag: None,
            last_modified: None,
            content_hash: None,
        };

        let result = extract_and_build(
            "https://example.com/",
            0,
            capture,
            ContentFormat::Markdown,
            None,
        );
        assert_eq!(result.url, "https://example.com/");
        assert_eq!(result.depth, 0);
        assert_eq!(result.title, Some("Test Page".to_string()));
        assert!(result.error.is_none());
        assert_eq!(result.format, "markdown");
    }
}
