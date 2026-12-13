//! Page fetch and result construction: session fetch wrappers, structured
//! metadata extraction, and CrawlResult building (split from crawl/mod.rs).

use super::*;

pub(super) async fn fetch_with_session(
    url: &str,
    session: &mut BrowserSession,
    opts: &CrawlOptions,
    metadata: Option<crate::tools::common::UrlMetadata>,
) -> Result<PageCapture> {
    let result = tokio::time::timeout(
        Duration::from_secs(opts.timeout_secs),
        do_fetch(
            url,
            session,
            opts.settle_ms,
            Duration::from_secs(opts.timeout_secs),
            metadata,
        ),
    )
    .await;

    match result {
        Ok(Ok(c)) => Ok(c),
        Ok(Err(e)) => Err(e),
        Err(_) => Err(crate::Error::Navigation("timeout".into())),
    }
}

pub(super) async fn do_fetch(
    url: &str,
    session: &mut BrowserSession,
    settle_ms: u64,
    load_timeout: Duration,
    metadata: Option<crate::tools::common::UrlMetadata>,
) -> Result<PageCapture> {
    // Crawl policy: settle with the crawl's configured time and snapshot
    // localStorage. The capture mechanism itself is shared (tools::common).
    crate::tools::common::capture_page_with_metadata(
        session,
        url,
        crate::tools::common::CaptureOptions {
            settle_ms,
            capture_local_storage: true,
            load_timeout: Some(load_timeout),
        },
        metadata,
    )
    .await
}

pub(super) fn error_result(
    url: &str,
    depth: u32,
    format: &ContentFormat,
    err: &crate::Error,
) -> CrawlResult {
    match err {
        crate::Error::Filtered(reason) => CrawlResult::filtered(url, depth, format, reason),
        _ => CrawlResult::failed(url, depth, format, &err.to_string()),
    }
}

pub(crate) fn extract_and_build(
    url: &str,
    depth: u32,
    capture: PageCapture,
    format: ContentFormat,
    meta: Option<serde_json::Value>,
) -> CrawlResult {
    let page_url =
        Url::parse(&capture.url).unwrap_or_else(|_| Url::parse("http://localhost").unwrap());

    // Text-family bodies are already complete documents — no HTML pipeline.
    // The stored format is the content's true type (markdown/json/…), not the
    // requested HTML-distillation format.
    let verbatim = capture.content_type.as_deref().is_some_and(|ct| {
        crate::tools::content_type::classify(Some(ct), &capture.html)
            == crate::tools::content_type::BodyKind::Verbatim
    });
    let links_found = if verbatim {
        extract_markdown_links(&capture.html, &page_url).len()
    } else {
        extract_links(&capture.html, &page_url).len()
    };

    let extracted = if verbatim {
        Ok(extraction::extract_verbatim(&capture.html, format))
    } else {
        extraction::extract(&capture.html, format)
    };

    match extracted {
        Ok(content) => CrawlResult {
            url: capture.url.clone(),
            requested_url: url.to_string(),
            depth,
            // Layer-2 skip identity: hash the deterministic extracted
            // content, not the rendered DOM (outerHTML varies across loads).
            content_hash: Some(crate::tools::common::content_hash(&content)),
            content,
            format: if verbatim {
                crate::tools::content_type::verbatim_format(capture.content_type.as_deref())
                    .to_string()
            } else {
                format_name(&format)
            },
            title: capture.title,
            links_found,
            error: None,
            filter_reason: None,
            backend: None,
            http_status: capture.http_status,
            local_storage: capture.local_storage,
            meta,
            links: Vec::new(),
            etag: capture.etag.clone(),
            last_modified: capture.last_modified.clone(),
            unchanged: false,
        },
        Err(e) => {
            let mut r = CrawlResult::from_failed_capture(
                &capture,
                depth,
                &format,
                meta,
                links_found,
                &e.to_string(),
            );
            r.requested_url = url.to_string();
            r
        }
    }
}

pub(crate) fn format_name(fmt: &ContentFormat) -> String {
    fmt.as_str().to_string()
}

/// RFC 7232 §2.3.2 weak ETag comparison: `W/"x"` and `"x"` validate the same
/// representation. The probe and the browser may negotiate different content
/// encodings (identity vs brotli/gzip), so the weak/strong prefix must not
/// defeat freshness matching. None on either side never matches.
pub(crate) fn etag_weak_eq(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a.trim_start_matches("W/") == b.trim_start_matches("W/"),
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn file_extension(fmt: &ContentFormat) -> &'static str {
    fmt.extension()
}

pub(super) async fn extract_structured_meta(session: &BrowserSession) -> Result<serde_json::Value> {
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
