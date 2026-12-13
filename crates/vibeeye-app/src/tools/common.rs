//! Common tool execution helpers

#[cfg(feature = "servo")]
use crate::browser::BrowserSession;
use crate::tools::content_type::{BodyKind, classify, is_markdown};
use crate::{Error, Result};
use std::collections::HashMap;
use std::time::Duration;

/// Result of navigating to a page and capturing basic info
#[derive(Debug, Clone)]
pub struct PageCapture {
    pub url: String,
    pub html: String,
    pub title: Option<String>,
    /// Real HTTP status from the network layer. None when unknown — never a
    /// fabricated 200.
    pub http_status: Option<u16>,
    pub local_storage: Option<HashMap<String, String>>,
    /// HTTP ETag from the probe, when present.
    pub etag: Option<String>,
    /// HTTP Last-Modified from the probe, when present.
    pub last_modified: Option<String>,
    /// SHA-256 of the final HTML.
    pub content_hash: Option<String>,
    /// Response Content-Type (full header value). Routes extraction: HTML is
    /// rendered/distilled, text-family bodies are used verbatim.
    pub content_type: Option<String>,
}

/// Outcome of the lightweight HTTP probe: final URL after redirects, the
/// authoritative HTTP status, and the static HTML body (capped — huge
/// bodies are skipped).
pub(crate) struct UrlMetadata {
    pub final_url: String,
    pub status: u16,
    pub static_html: Option<String>,
    /// Raw body bytes, retained for binary documents (xberg extraction) and
    /// for sniffing bodies that are not valid UTF-8. None for text/HTML.
    pub body_bytes: Option<Vec<u8>>,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub content_type: Option<String>,
    /// Response Content-Language — the most authoritative language signal.
    pub content_language: Option<String>,
}

/// Bodies larger than this are not retained by the probe. Sized to cover
/// pathological pages (web-scraping.dev/huge-page is ~50 MB).
const MAX_PROBE_BODY: u64 = 64 * 1024 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(60);

/// Process-wide HTTP client: connection pooling and TLS session reuse across
/// probes, robots.txt, and sitemap fetches (per-request timeouts apply).
pub(crate) fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(concat!("vibe-eye/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::limited(10))
            .pool_idle_timeout(Duration::from_secs(90))
            .build()
            .expect("reqwest client construction")
    })
}

/// Lightweight HTTP GET that follows redirects and reports the final URL,
/// real HTTP status, and static HTML body. Compensates for Servo headless
/// mode not updating `window.location.href` after server-side redirects, and
/// for Servo's `responseStatus` being unreliable (previously fabricated as
/// 200). The retained body enables the static fallback when Servo renders an
/// empty root (6.1).
pub(crate) async fn resolve_url_metadata(url: &str) -> Option<UrlMetadata> {
    let response = http_client()
        .get(url)
        .timeout(PROBE_TIMEOUT)
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let last_modified = response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let content_language = response
        .headers()
        .get(reqwest::header::CONTENT_LANGUAGE)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());
    let final_url = response.url().to_string();
    // Binary documents need raw bytes (xberg); ambiguous headers need bytes
    // for sniffing. Everything else decodes to text (charset-aware).
    let kind = classify(content_type.as_deref(), "");
    let want_bytes = kind == BodyKind::Extract
        || crate::tools::content_type::needs_sniff(content_type.as_deref());
    let over_cap = matches!(response.content_length(), Some(len) if len > MAX_PROBE_BODY);
    let (static_html, body_bytes) = if over_cap {
        (None, None)
    } else if want_bytes {
        match response.bytes().await.ok() {
            Some(b) => {
                let v = b.to_vec();
                (String::from_utf8(v.clone()).ok(), Some(v))
            }
            None => (None, None),
        }
    } else {
        (response.text().await.ok(), None)
    };
    // Preserve the caller's URL string when nothing actually changed
    // (Url::parse normalizes "https://example.com" to ".../").
    let unchanged =
        matches!((url::Url::parse(url), url::Url::parse(&final_url)), (Ok(a), Ok(b)) if a == b);
    Some(UrlMetadata {
        final_url: if unchanged {
            url.to_string()
        } else {
            final_url
        },
        status,
        static_html,
        body_bytes,
        etag,
        last_modified,
        content_type,
        content_language,
    })
}

/// SHA-256 hex of page HTML — the content-level skip identity.
pub(crate) fn content_hash(html: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(html.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Navigate to a URL and capture page data. Single-page tools capture with a
/// fixed 2 s settle and no localStorage; use `capture_page` directly for
/// crawl/batch policy control.
#[cfg(feature = "servo")]
pub async fn navigate_and_capture(url: &str) -> Result<PageCapture> {
    let mut session = BrowserSession::queued()
        .await
        .map_err(|e| Error::Browser(e.to_string()))?;
    let result = capture_page(
        &mut session,
        url,
        CaptureOptions {
            settle_ms: 2000,
            capture_local_storage: false,
            load_timeout: None,
        },
    )
    .await;
    session.close().await.ok();
    result
}

/// Policy knobs for a page capture. The mechanism is shared; crawl, batch,
/// and single-page tools differ only in these options.
#[cfg(feature = "servo")]
#[derive(Debug, Clone, Copy)]
pub struct CaptureOptions {
    /// Settle time for SPA content in milliseconds.
    pub settle_ms: u64,
    /// Whether to snapshot localStorage.
    pub capture_local_storage: bool,
    /// Page-load timeout (default 15 s when None).
    pub load_timeout: Option<Duration>,
}

/// The one capture implementation: HTTP probe (final URL + real status) →
/// Servo navigate → SPA settle → title/localStorage capture. Callers that
/// already probed (crawl freshness check) pass the metadata through
/// `capture_page_with_metadata` instead of paying a second GET.
#[cfg(feature = "servo")]
pub async fn capture_page(
    session: &mut BrowserSession,
    url: &str,
    opts: CaptureOptions,
) -> Result<PageCapture> {
    // Test-stub mode has no real page; skip the network probe entirely.
    let metadata = if std::env::var_os("VIBEYE_TEST_STUB").is_some() {
        None
    } else {
        resolve_url_metadata(url).await
    };
    capture_page_with_metadata(session, url, opts, metadata).await
}

/// Capture with pre-fetched probe metadata (single-probe crawl path).
#[cfg(feature = "servo")]
pub(crate) async fn capture_page_with_metadata(
    session: &mut BrowserSession,
    url: &str,
    opts: CaptureOptions,
    metadata: Option<UrlMetadata>,
) -> Result<PageCapture> {
    let etag = metadata.as_ref().and_then(|m| m.etag.clone());
    let last_modified = metadata.as_ref().and_then(|m| m.last_modified.clone());
    let resolved_url = metadata
        .as_ref()
        .map(|m| m.final_url.clone())
        .unwrap_or_else(|| url.to_string());
    // Authoritative status from the HTTP layer; None when the probe failed.
    let http_status = metadata.as_ref().map(|m| m.status);
    let content_type = metadata.as_ref().and_then(|m| m.content_type.clone());
    let body_bytes = metadata.as_ref().and_then(|m| m.body_bytes.clone());

    // Header-based routing first: known non-content types (CSS/JS/media/
    // binaries) are skipped without rendering or persisting.
    let mut content_type = content_type;
    let probe_body = metadata
        .as_ref()
        .and_then(|m| m.static_html.as_deref())
        .unwrap_or("");
    if classify(content_type.as_deref(), probe_body) == BodyKind::Skip {
        return Err(Error::Filtered(format!(
            "skipped non-content type ({})",
            content_type.as_deref().unwrap_or("unknown")
        )));
    }
    // Absent/generic header: let Magika classify the raw bytes (works for
    // binary bodies too, where the UTF-8 text decode is None).
    if crate::tools::content_type::needs_sniff(content_type.as_deref()) {
        let sniff_bytes = body_bytes.as_deref().or_else(|| {
            metadata
                .as_ref()
                .and_then(|m| m.static_html.as_deref())
                .map(str::as_bytes)
        });
        if let Some(bytes) = sniff_bytes
            && let Some(s) = crate::tools::sniff::sniff(bytes).await
        {
            let kind = crate::tools::content_type::route_sniffed(&s.group, &s.label, s.score);
            tracing::debug!(
                group = %s.group, label = %s.label, score = s.score, ?kind,
                "magika sniff routed ambiguous content"
            );
            match kind {
                BodyKind::Skip => {
                    return Err(Error::Filtered(format!(
                        "skipped non-content body (magika: {}/{})",
                        s.group, s.label
                    )));
                }
                BodyKind::Verbatim | BodyKind::Extract => content_type = Some(s.mime_type),
                BodyKind::Render => {}
            }
        }
    }

    // Document/archive extraction (Step 4b): xberg reads the probe body bytes
    // and returns text that flows through the normal Markdown page pipeline.
    if classify(content_type.as_deref(), "") == BodyKind::Extract {
        #[cfg(feature = "xberg-extract")]
        {
            if let Some(status) = http_status
                && status >= 400
            {
                return Err(Error::Navigation(format!("HTTP {status}")));
            }
            let Some(bytes) = body_bytes else {
                return Err(Error::Extraction(
                    "no body bytes available for document extraction".into(),
                ));
            };
            let mime = content_type
                .as_deref()
                .unwrap_or("application/octet-stream");
            let asset = crate::tools::asset::extract_asset(bytes, mime, &resolved_url).await?;
            let hash = content_hash(&asset.content);
            return Ok(PageCapture {
                url: resolved_url,
                html: asset.content,
                title: asset.title,
                http_status,
                local_storage: None,
                etag,
                last_modified,
                content_hash: Some(hash),
                // Present as Markdown so downstream chunk/embed treats it as
                // a complete text document, not HTML to distill.
                content_type: Some("text/markdown".to_string()),
            });
        }
        #[cfg(not(feature = "xberg-extract"))]
        {
            return Err(Error::Filtered(format!(
                "skipped document type ({}); build with --features xberg-extract",
                content_type.as_deref().unwrap_or("unknown")
            )));
        }
    }

    // MIME-aware fast path: text-family bodies (Markdown, JSON, CSV, …) are
    // complete documents already fetched by the probe. Servo cannot render
    // them (it paints "Unknown content type"), so skip navigation entirely.
    if let Some(body) = metadata.as_ref().and_then(|m| m.static_html.clone())
        && classify(content_type.as_deref(), &body) == BodyKind::Verbatim
    {
        if let Some(status) = http_status
            && status >= 400
        {
            return Err(Error::Navigation(format!("HTTP {status}")));
        }
        let title = if is_markdown(content_type.as_deref()) {
            crate::extraction::markdown_title(&body)
        } else {
            None
        };
        let hash = content_hash(&body);
        return Ok(PageCapture {
            url: resolved_url,
            html: body,
            title,
            http_status,
            local_storage: None,
            etag,
            last_modified,
            content_hash: Some(hash),
            content_type,
        });
    }

    if metadata.as_ref().is_some_and(|meta| {
        classify(meta.content_type.as_deref(), "") == BodyKind::Verbatim
            && meta.static_html.is_none()
    }) {
        return Err(Error::Navigation(
            "probe body unavailable for verbatim content".to_string(),
        ));
    }

    let load_timeout = opts.load_timeout.unwrap_or(Duration::from_secs(15));
    session
        .navigate_with_timeout(&resolved_url, load_timeout)
        .await
        .map_err(|e| Error::Navigation(e.to_string()))?;

    if let Some(status) = http_status
        && status >= 400
    {
        return Err(Error::Navigation(format!("HTTP {status}")));
    }

    let static_html = metadata.and_then(|m| m.static_html);

    let mut used_stall_fallback = false;
    let mut html = match session.get_html().await {
        Ok(h) => h,
        Err(e) => {
            // Extraction stall fallback (6.9): pathological DOMs can saturate
            // SpiderMonkey so eval callbacks never fire. Use the probe's
            // static body rather than losing the page.
            match static_html.clone() {
                Some(s) => {
                    tracing::info!(%url, error = %e, "rendered extraction stalled; using static HTML fallback");
                    used_stall_fallback = true;
                    s
                }
                None => return Err(Error::Browser(e.to_string())),
            }
        }
    };

    // BUG-1: settle only pages that look like unhydrated SPA shells. A
    // link-rich static/SSR body whose rendered DOM already has anchors skips
    // the settle sleep entirely (0 ms overhead). The stall fallback already
    // uses the static body, so settling it would be pointless.
    let spa_shell = static_html.as_deref().is_none_or(needs_render)
        || rendered_looks_empty(&html, static_html.as_deref().unwrap_or(""));
    if !used_stall_fallback
        && opts.settle_ms > 0
        && spa_shell
        && let Ok(settled) = session.settle_and_get_html(opts.settle_ms).await
    {
        html = settled;
    }

    // Static fallback (6.1): Servo sometimes renders an empty root for SPAs
    // (0 anchors where static HTML has many). Trust the probe body instead.
    if let Some(static_html) = static_html
        && rendered_looks_empty(&html, &static_html)
    {
        tracing::info!(%url, "rendered DOM empty; using static HTML fallback");
        html = static_html;
    }

    let title = crate::extraction::extract_title(&html);
    let current_url = session.current_url().unwrap_or(&resolved_url).to_string();

    let local_storage = if opts.capture_local_storage {
        session
            .eval_js(
                r#"
                (() => {
                    const items = {};
                    for (let i = 0; i < localStorage.length; i++) {
                        const key = localStorage.key(i);
                        items[key] = localStorage.getItem(key);
                    }
                    return JSON.stringify(items);
                })()
                "#,
            )
            .await
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    } else {
        None
    };

    let hash = content_hash(&html);
    Ok(PageCapture {
        url: current_url,
        html,
        title,
        http_status,
        local_storage,
        etag,
        last_modified,
        content_hash: Some(hash),
        content_type,
    })
}

/// True when a page looks JS-dependent: script-bearing but link-poor static
/// DOM — the empty-root signature where rendering adds real content.
#[cfg(feature = "servo")]
pub(crate) fn needs_render(html: &str) -> bool {
    html.to_lowercase().contains("<script") && html.matches("<a ").count() < 5
}

/// True when the rendered DOM looks empty (no anchors) while the static
/// HTML is link-rich — the signature of a SPA root Servo failed to render.
#[cfg(feature = "servo")]
fn rendered_looks_empty(rendered: &str, static_html: &str) -> bool {
    let rendered_anchors = rendered.matches("<a ").count();
    let static_anchors = static_html.matches("<a ").count();
    rendered_anchors == 0 && static_anchors > 5
}

#[cfg(all(test, feature = "servo"))]
mod tests {
    #[test]
    fn test_rendered_looks_empty() {
        let static_html = format!("<html>{}</html>", "<a href='/x'>l</a>".repeat(10));
        assert!(super::rendered_looks_empty(
            "<html><div id=root></div></html>",
            &static_html
        ));
        assert!(!super::rendered_looks_empty(&static_html, &static_html));
        assert!(!super::rendered_looks_empty(
            "<html><a href='/x'>l</a></html>",
            &static_html
        ));
    }
}
