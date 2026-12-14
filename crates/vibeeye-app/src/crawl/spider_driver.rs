//! Phase 6.4 prototype: Spider HTTP-first crawl driver.
//!
//! Spider owns traversal (BFS, politeness, redirects); VibeEye keeps
//! validation, extraction, `CrawlResult`, and all output sinks. Servo remains
//! the default engine; this module exists for A/B benchmarking (6.5) behind
//! `--engine spider`.

use crate::Result;
use crate::crawl::validator::PageValidator;
use crate::crawl::{CrawlOptions, CrawlResult, begin_jobs, emit_results, finish_jobs, format_name};
use crate::tools::common::PageCapture;
use spider::website::Website;
use tracing::{debug, info, warn};

/// Crawl with Spider (HTTP-first, no rendering). Streaming: pages are
/// validated/extracted/emitted as Spider yields them.
pub async fn run(opts: CrawlOptions) -> Result<()> {
    let mut website = Website::new(&opts.url);

    if let Some(pattern) = opts.url_rules.exclusion(&opts.url) {
        warn!(
            url = %opts.url,
            pattern,
            "seed URL matches an exclusion rule; crawling it anyway"
        );
    }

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

    begin_jobs(&opts.outputs, &opts.url).await?;

    let mut rx = website.subscribe(64);

    let crawl_task = tokio::spawn(async move { website.crawl().await });

    let validator = PageValidator::default();
    let mut results: Vec<CrawlResult> = Vec::new();
    let mut total = 0usize;
    let mut successful = 0usize;
    let mut unchanged = 0usize;
    let mut filtered = 0usize;
    let mut errors = 0usize;
    let mut rerendered = 0usize;
    let mut render_fallback_failed = 0usize;
    // Lazily created Servo session for JS-suspect pages (auto-split).
    let mut servo_session: Option<crate::browser::BrowserSession> = None;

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
        if let Some(reason) = opts.language_policy.path_rejection(&url) {
            filtered += 1;
            results
                .push(CrawlResult::filtered(&url, 0, &opts.format, &reason).with_backend("spider"));
            if results.len() >= 50 {
                emit_results(&results, &opts).await?;
                results.clear();
            }
            continue;
        }
        let html = page.get_html();
        let status = page.status_code.as_u16();

        // Freshness metadata (6.7) for the static path too: without it the
        // next crawl cannot ETag/Last-Modified-skip these pages.
        let hdr = |name: reqwest::header::HeaderName| {
            page.headers
                .as_ref()
                .and_then(|h| h.get(&name))
                .and_then(|v| v.to_str().ok())
                .map(|s| s.to_string())
        };
        let capture = PageCapture {
            url: url.clone(),
            etag: hdr(reqwest::header::ETAG),
            last_modified: hdr(reqwest::header::LAST_MODIFIED),
            content_type: hdr(reqwest::header::CONTENT_TYPE),
            content_hash: Some(crate::tools::common::content_hash(&html)),
            html,
            title: None,
            http_status: Some(status),
            local_storage: None,
        };

        // Same content policy as the Servo path: never persist stylesheets,
        // scripts, media, or binaries as pages. Document/archive (Extract)
        // bodies need raw bytes + xberg, which the HTTP-first spider driver
        // does not carry — skip them here (the Servo/BFS engine extracts them).
        if matches!(
            crate::tools::content_type::classify(capture.content_type.as_deref(), &capture.html),
            crate::tools::content_type::BodyKind::Skip
                | crate::tools::content_type::BodyKind::Extract
        ) {
            tracing::debug!(%url, ct = ?capture.content_type, "spider: filtered non-content type");
            filtered += 1;
            results.push(
                CrawlResult::filtered(
                    &url,
                    0,
                    &opts.format,
                    &format!(
                        "non-content type ({})",
                        capture.content_type.as_deref().unwrap_or("unknown")
                    ),
                )
                .with_backend("spider"),
            );
            if results.len() >= 50 {
                emit_results(&results, &opts).await?;
                results.clear();
            }
            continue;
        }

        // Exclusion rules. The BFS driver applies these at queue time (zero
        // requests); spider's Configuration only offers an exact-URL
        // blacklist, so this gate runs post-fetch — excluded pages still cost
        // one request here, but are never extracted, embedded, or persisted.
        if let Some(pattern) = opts.url_rules.exclusion(&url) {
            tracing::debug!(%url, pattern, "spider: filtered by exclusion rule");
            filtered += 1;
            results.push(CrawlResult::filtered(
                &url,
                0,
                &opts.format,
                &format!("excluded by rule: {pattern}"),
            ));
            if results.len() >= 50 {
                emit_results(&results, &opts).await?;
                results.clear();
            }
            continue;
        }

        // Language policy: skip locales outside the allowed set. The spider
        // driver has no separate probe, so the gate runs on the fetched
        // headers + body — before chunking, embedding, or persistence.
        if let Some(reason) = opts.language_policy.rejection(
            hdr(reqwest::header::CONTENT_LANGUAGE).as_deref(),
            Some(&capture.html),
        ) {
            tracing::debug!(%url, %reason, "spider: filtered by language policy");
            filtered += 1;
            results
                .push(CrawlResult::filtered(&url, 0, &opts.format, &reason).with_backend("spider"));
            if results.len() >= 50 {
                emit_results(&results, &opts).await?;
                results.clear();
            }
            continue;
        }

        // Layer 1 (6.7): ETag/Last-Modified match against a freshness-tracking
        // sink → skip rendering and extraction entirely (BUG-7).
        let mut layer1: Option<CrawlResult> = None;
        for output in &opts.outputs {
            if let Some(fresh) = output.freshness(&url).await {
                let etag_hit =
                    crate::crawl::etag_weak_eq(fresh.etag.as_deref(), capture.etag.as_deref());
                let lm_hit =
                    capture.last_modified.is_some() && fresh.last_modified == capture.last_modified;
                // Pipeline change invalidates stored content even if the source
                // is unchanged; only skip when the pipeline also matches.
                let pipeline_ok = match output.pipeline_version() {
                    Some(current) => fresh.pipeline_version.as_deref() == Some(current.as_str()),
                    None => true,
                };
                if (etag_hit || lm_hit) && pipeline_ok {
                    debug!(%url, etag_hit, lm_hit, "unchanged (freshness match), skipping render");
                    let page_url = url::Url::parse(&url)
                        .unwrap_or_else(|_| url::Url::parse("http://localhost").unwrap());
                    let links: Vec<String> = crate::crawl::extract_links(&capture.html, &page_url)
                        .iter()
                        .map(|l| crate::crawl::normalize_url(l))
                        .filter(|l| !opts.same_origin || crate::crawl::is_same_origin(l, &page_url))
                        .collect();
                    layer1 = Some(CrawlResult {
                        url: url.clone(),
                        requested_url: url.clone(),
                        depth: 0,
                        content: String::new(),
                        format: format_name(&opts.format),
                        title: None,
                        links_found: links.len(),
                        error: None,
                        filter_reason: None,
                        backend: None,
                        http_status: Some(status),
                        local_storage: None,
                        meta: None,
                        links,
                        content_hash: fresh.content_hash,
                        etag: capture.etag.clone(),
                        last_modified: capture.last_modified.clone(),
                        unchanged: true,
                    });
                    break;
                }
            }
        }
        let mut result = if let Some(r) = layer1 {
            unchanged += 1;
            r
        } else {
            // Auto-split: JS-suspect pages (scripts present, link-poor static
            // DOM) are re-rendered through Servo. Render failure falls back to
            // the static capture rather than losing the page. Spider already
            // fetched the body, so the probe metadata is reused (no second GET).
            let capture = if crate::tools::common::needs_render(&capture.html) {
                if servo_session.is_none() {
                    match crate::browser::BrowserSession::queued().await {
                        Ok(s) => servo_session = Some(s),
                        Err(e) => warn!(error = %e, "servo unavailable for auto-split"),
                    }
                }
                match &mut servo_session {
                    Some(session) => {
                        let probe = crate::tools::common::UrlMetadata {
                            final_url: url.clone(),
                            status,
                            static_html: Some(capture.html.clone()),
                            body_bytes: None,
                            etag: capture.etag.clone(),
                            last_modified: capture.last_modified.clone(),
                            content_type: capture.content_type.clone(),
                            content_language: None,
                        };
                        match crate::tools::common::capture_page_with_metadata(
                            session,
                            &url,
                            crate::tools::common::CaptureOptions {
                                settle_ms: opts.settle_ms,
                                capture_local_storage: true,
                                load_timeout: Some(std::time::Duration::from_secs(
                                    opts.timeout_secs,
                                )),
                            },
                            Some(probe),
                        )
                        .await
                        {
                            Ok(rendered) => {
                                rerendered += 1;
                                debug!(%url, "auto-split: re-rendered via servo");
                                rendered
                            }
                            Err(e) => {
                                render_fallback_failed += 1;
                                warn!(%url, error = %e, "auto-split render failed; keeping static capture");
                                capture
                            }
                        }
                    }
                    None => capture,
                }
            } else {
                capture
            };

            let capture = PageCapture {
                title: crate::extraction::extract_title(&capture.html),
                ..capture
            };

            match validator.validate(&capture) {
                Ok(()) => {
                    // Edge persistence: extract links from the (possibly
                    // re-rendered) HTML so `discovered` relations are recorded,
                    // same as the Servo path.
                    let page_url = url::Url::parse(&capture.url)
                        .unwrap_or_else(|_| url::Url::parse("http://localhost").unwrap());
                    let body_links = if crate::tools::content_type::classify(
                        capture.content_type.as_deref(),
                        &capture.html,
                    ) == crate::tools::content_type::BodyKind::Verbatim
                    {
                        crate::crawl::extract_markdown_links(&capture.html, &page_url)
                    } else {
                        crate::crawl::extract_links(&capture.html, &page_url)
                    };
                    let links: Vec<String> = body_links
                        .iter()
                        .map(|l| crate::crawl::normalize_url(l))
                        .filter(|l| !opts.same_origin || crate::crawl::is_same_origin(l, &page_url))
                        .collect();
                    let mut r =
                        crate::crawl::extract_and_build(&url, 0, capture, opts.format, None);
                    r.links = links;
                    match r.status() {
                        "failed" => errors += 1,
                        "filtered" => filtered += 1,
                        "unchanged" => unchanged += 1,
                        _ => successful += 1,
                    }
                    r
                }
                Err(reason) => {
                    let filter_reason = crate::filter_reasons::FilterReason::classify(&reason)
                        .map(|reason| reason.as_str().to_owned());
                    if filter_reason.is_some() {
                        filtered += 1;
                    } else {
                        errors += 1;
                    }
                    CrawlResult {
                        requested_url: url.clone(),
                        url,
                        depth: 0,
                        content: String::new(),
                        format: format_name(&opts.format),
                        title: capture.title,
                        links_found: 0,
                        error: filter_reason.is_none().then_some(reason),
                        filter_reason,
                        backend: None,
                        http_status: capture.http_status,
                        local_storage: None,
                        meta: None,
                        links: Vec::new(),
                        content_hash: None,
                        etag: None,
                        last_modified: None,
                        unchanged: false,
                    }
                }
            }
        };
        result.backend = Some("spider".to_string());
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

    let failed = finish_jobs(
        &opts.outputs,
        crate::output::JobStats {
            total,
            successful,
            unchanged,
            filtered,
            errors,
            failed: false,
        },
    )
    .await
    .is_some();

    info!(
        total,
        successful,
        unchanged,
        filtered,
        errors,
        rerendered,
        render_fallback_failed,
        "spider crawl complete"
    );
    if failed {
        return Err(crate::Error::InvalidInput("finish_job failed".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_needs_render() {
        let needs_render = crate::tools::common::needs_render;
        // Empty SPA root: scripts, no links → render.
        assert!(needs_render(
            r#"<html><head><script src="/app.js"></script></head><body><div id="root"></div></body></html>"#
        ));
        // Static doc with analytics script + many links → no render.
        let static_doc = format!(
            "<html><head><script>analytics()</script></head><body>{}</body></html>",
            "<a href='/x'>l</a>".repeat(10)
        );
        assert!(!needs_render(&static_doc));
        // No scripts at all → no render.
        assert!(!needs_render("<html><body>text</body></html>"));
    }
}
