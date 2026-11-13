//! Phase 6.4 prototype: Spider HTTP-first crawl driver.
//!
//! Spider owns traversal (BFS, politeness, redirects); VibeEye keeps
//! validation, extraction, `CrawlResult`, and all output sinks. Servo remains
//! the default engine; this module exists for A/B benchmarking (6.5) behind
//! `--engine spider`.

use crate::Result;
use crate::crawl::validator::PageValidator;
use crate::crawl::{CrawlOptions, CrawlResult, emit_results, format_name};
use crate::tools::common::PageCapture;
use spider::website::Website;
use tracing::{info, warn};

/// Crawl with Spider (HTTP-first, no rendering). Streaming: pages are
/// validated/extracted/emitted as Spider yields them.
pub async fn run(opts: CrawlOptions) -> Result<()> {
    let mut website = Website::new(&opts.url);

    let mut cfg = spider::configuration::Configuration::new();
    if let Some(d) = opts.max_depth {
        cfg.with_depth(d as usize);
    }
    if let Some(p) = opts.max_pages {
        cfg.with_limit(p as u32);
    }
    cfg.with_respect_robots_txt(opts.respect_robots)
        .with_subdomains(false)
        .with_tld(false)
        .with_user_agent(Some("vibe-eye/0.1 (spider driver prototype)"))
        .with_delay(
            opts.requests_per_second
                .recip()
                .max(0.0)
                .mul_add(1000.0, 0.0) as u64,
        );
    *website.configuration = cfg;

    for output in &opts.outputs {
        output.begin_job(&opts.url).await?;
    }

    let mut rx = website.subscribe(64);

    let crawl_task = tokio::spawn(async move { website.crawl().await });

    let validator = PageValidator::default();
    let mut results: Vec<CrawlResult> = Vec::new();
    let mut total = 0usize;
    let mut successful = 0usize;
    let mut errors = 0usize;

    loop {
        let page = match rx.recv().await {
            Ok(p) => p,
            // Lagged: keep going (counts are diagnostic); Closed: crawl done.
            Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => {
                warn!(skipped = n, "spider page receiver lagged");
                continue;
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };
        total += 1;
        let url = page.get_url().to_string();
        let html = page.get_html();
        let status = page.status_code.as_u16();

        let capture = PageCapture {
            url: url.clone(),
            html,
            title: None,
            http_status: Some(status),
            local_storage: None,
        };
        let capture = PageCapture {
            title: crate::extraction::extract_title(&capture.html),
            ..capture
        };

        let result = match validator.validate(&capture) {
            Ok(()) => {
                let r = crate::crawl::extract_and_build(&url, 0, capture, opts.format, None);
                if r.error.is_none() {
                    successful += 1;
                } else {
                    errors += 1;
                }
                r
            }
            Err(reason) => {
                errors += 1;
                CrawlResult {
                    url,
                    depth: 0,
                    content: String::new(),
                    format: format_name(&opts.format),
                    title: capture.title,
                    links_found: 0,
                    error: Some(reason),
                    http_status: capture.http_status,
                    local_storage: None,
                    meta: None,
                    links: Vec::new(),
                }
            }
        };
        results.push(result);

        if results.len() >= 50 {
            emit_results(&results, &opts).await?;
            results.clear();
        }
    }

    if !results.is_empty() {
        emit_results(&results, &opts).await?;
    }

    match &mut crawl_task.await {
        Ok(_) => {}
        Err(e) => warn!(error = %e, "spider crawl task join failed"),
    }

    let mut failed = false;
    for output in &opts.outputs {
        if let Err(e) = output
            .finish_job(crate::output::JobStats {
                total,
                successful,
                errors,
                failed,
            })
            .await
        {
            tracing::error!(error = %e, "finish_job failed");
            failed = true;
        }
    }

    info!(total, successful, errors, "spider crawl complete");
    if failed {
        return Err(crate::Error::InvalidInput("finish_job failed".into()));
    }
    Ok(())
}
