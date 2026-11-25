//! Content-type routing policy for captured responses.
//!
//! Header-first: a specific `Content-Type` decides whether a body is rendered
//! through Servo (HTML) or used verbatim (text-family documents such as
//! Markdown, JSON, CSV). Rendering a `text/markdown` response in a browser
//! yields an "Unknown content type" error page, so those bodies must bypass
//! the engine entirely.
//!
//! This module is the seam for content sniffing: when headers are absent,
//! generic (`application/octet-stream`), or lying, a sniffer (Magika) can
//! classify the body bytes here without touching the capture path.

/// What to do with a response body.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BodyKind {
    /// Render through the browser (HTML, or anything unrecognized).
    Render,
    /// Use the fetched body verbatim — no browser navigation needed.
    Verbatim,
    /// Extract text from a binary document/archive via xberg (PDF, Office,
    /// spreadsheets, zip/tar, …). Requires the `xberg-extract` feature;
    /// without it these are skipped.
    Extract,
    /// Not page content (stylesheets, scripts, media, images, fonts): do not
    /// render or persist.
    Skip,
}

/// Text-family MIME types whose bodies are already complete documents.
const VERBATIM_TYPES: &[&str] = &[
    "text/markdown",
    "text/plain",
    "text/csv",
    "text/xml",
    "application/xml",
    "application/json",
    "application/x-ndjson",
    "text/yaml",
    "application/yaml",
    "application/toml",
];

/// Non-content MIME types: browser resources and media that never carry
/// page text. Prefix matches cover families (image/*, font/*, …).
const SKIP_TYPES: &[&str] = &[
    "text/css",
    "application/javascript",
    "text/javascript",
    "application/wasm",
    "image/",
    "font/",
    "audio/",
    "video/",
];

/// Binary document/archive types routed to the xberg extraction pipeline.
/// Prefix matches cover the OOXML family (`…officedocument.*`).
const EXTRACT_TYPES: &[&str] = &[
    "application/pdf",
    "application/zip",
    "application/gzip",
    "application/x-tar",
    "application/x-7z-compressed",
    "application/vnd.openxmlformats-officedocument",
    "application/msword",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/epub+zip",
    "application/vnd.oasis.opendocument",
    "application/rtf",
];

/// MIME essence: the part before `;` (parameters like `charset=utf-8`),
/// trimmed. Comparison is ASCII-case-insensitive.
fn essence(content_type: &str) -> &str {
    content_type.split(';').next().unwrap_or("").trim()
}

/// Route a response body by its Content-Type header.
///
/// `body` guards against lying headers: a `text/plain` response that actually
/// starts with HTML markup is still rendered, not stored verbatim.
pub(crate) fn classify(content_type: Option<&str>, body: &str) -> BodyKind {
    let Some(ct) = content_type else {
        return BodyKind::Render;
    };
    let mime = essence(ct);
    if SKIP_TYPES
        .iter()
        .any(|t| mime.eq_ignore_ascii_case(t) || (t.ends_with('/') && mime.starts_with(t)))
    {
        return BodyKind::Skip;
    }
    if EXTRACT_TYPES
        .iter()
        .any(|t| mime.eq_ignore_ascii_case(t) || mime.starts_with(t))
    {
        return BodyKind::Extract;
    }
    if VERBATIM_TYPES.iter().any(|t| mime.eq_ignore_ascii_case(t)) && !looks_like_html(body) {
        BodyKind::Verbatim
    } else {
        BodyKind::Render
    }
}

/// True when the header is absent or too generic to route on — the case
/// where content sniffing (Magika) adds signal.
pub(crate) fn needs_sniff(content_type: Option<&str>) -> bool {
    match content_type {
        None => true,
        Some(ct) => essence(ct).eq_ignore_ascii_case("application/octet-stream"),
    }
}

/// Route a body by a Magika sniff result (group + label + confidence).
///
/// Keys on the *group*, never the exact mime string: labels are unstable
/// across model versions and low-confidence predictions fall back to
/// filename labels. CSS/JS are `code` but are browser resources, not content.
pub(crate) fn route_sniffed(group: &str, label: &str, score: f32) -> BodyKind {
    if score < 0.5 {
        return BodyKind::Skip;
    }
    match group {
        "text" | "code" => {
            if matches!(label, "css" | "javascript") {
                BodyKind::Skip
            } else {
                BodyKind::Verbatim
            }
        }
        // document/archive → xberg extraction; everything else (image, font,
        // executable, inode, unknown, …) is not page content.
        "document" | "archive" => BodyKind::Extract,
        _ => BodyKind::Skip,
    }
}

/// True when the body is Markdown (title extraction applies).
pub(crate) fn is_markdown(content_type: Option<&str>) -> bool {
    content_type.is_some_and(|ct| essence(ct).eq_ignore_ascii_case("text/markdown"))
}

/// Truthful format label for verbatim content, stored as `page.format`.
pub(crate) fn verbatim_format(content_type: Option<&str>) -> &'static str {
    let mime = content_type.map(essence).unwrap_or("");
    if mime.eq_ignore_ascii_case("text/markdown") {
        "markdown"
    } else if mime.eq_ignore_ascii_case("application/json")
        || mime.eq_ignore_ascii_case("application/x-ndjson")
    {
        "json"
    } else if mime.eq_ignore_ascii_case("text/csv") {
        "csv"
    } else if mime.eq_ignore_ascii_case("text/xml") || mime.eq_ignore_ascii_case("application/xml")
    {
        "xml"
    } else if mime.eq_ignore_ascii_case("text/yaml")
        || mime.eq_ignore_ascii_case("application/yaml")
    {
        "yaml"
    } else if mime.eq_ignore_ascii_case("application/toml") {
        "toml"
    } else {
        "text"
    }
}

/// Cheap HTML signature check on the body head — protects against servers
/// that label HTML as `text/plain`.
fn looks_like_html(body: &str) -> bool {
    let head: String = body.trim_start().chars().take(256).collect();
    let lower = head.to_ascii_lowercase();
    lower.starts_with("<!doctype html") || lower.starts_with("<html")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_family_is_verbatim() {
        for ct in [
            "text/markdown",
            "text/markdown; charset=utf-8",
            "TEXT/PLAIN",
            "application/json",
            "text/csv",
            "application/xml",
            "text/yaml",
            "application/toml",
        ] {
            assert_eq!(
                classify(Some(ct), "# doc\n\nbody"),
                BodyKind::Verbatim,
                "{ct}"
            );
        }
    }

    #[test]
    fn html_and_unknown_render() {
        for ct in [
            "text/html",
            "text/html; charset=utf-8",
            "application/xhtml+xml",
            "application/octet-stream",
        ] {
            assert_eq!(
                classify(Some(ct), "<html></html>"),
                BodyKind::Render,
                "{ct}"
            );
        }
        assert_eq!(classify(None, "<html></html>"), BodyKind::Render);
    }

    #[test]
    fn lying_plain_text_html_still_renders() {
        assert_eq!(
            classify(
                Some("text/plain"),
                "<!DOCTYPE html><html><body>hi</body></html>"
            ),
            BodyKind::Render
        );
        assert_eq!(
            classify(Some("text/plain"), "\n  <html lang=en><head></head></html>"),
            BodyKind::Render
        );
    }

    #[test]
    fn markdown_with_html_example_is_still_verbatim() {
        // An HTML code sample later in the doc must not flip the routing.
        let body = "# Guide\n\n```html\n<html><body>x</body></html>\n```\n";
        assert_eq!(classify(Some("text/markdown"), body), BodyKind::Verbatim);
    }

    #[test]
    fn non_content_types_are_skipped() {
        for ct in [
            "text/css",
            "text/css; charset=utf-8",
            "application/javascript",
            "text/javascript",
            "image/png",
            "image/svg+xml",
            "font/woff2",
            "audio/mpeg",
            "video/mp4",
            "application/wasm",
        ] {
            assert_eq!(classify(Some(ct), "bytes"), BodyKind::Skip, "{ct}");
        }
    }

    #[test]
    fn document_and_archive_types_extract() {
        for ct in [
            "application/pdf",
            "application/zip",
            "application/gzip",
            "application/x-tar",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            "application/msword",
            "application/vnd.ms-excel",
            "application/epub+zip",
            "application/vnd.oasis.opendocument.text",
        ] {
            assert_eq!(classify(Some(ct), ""), BodyKind::Extract, "{ct}");
        }
    }

    #[test]
    fn sniff_needed_only_for_absent_or_generic() {
        assert!(needs_sniff(None));
        assert!(needs_sniff(Some("application/octet-stream")));
        assert!(!needs_sniff(Some("text/html")));
        assert!(!needs_sniff(Some("text/plain; charset=utf-8")));
    }

    #[test]
    fn sniffed_routing_keys_on_group() {
        use BodyKind::*;
        assert_eq!(route_sniffed("text", "markdown", 0.99), Verbatim);
        assert_eq!(route_sniffed("code", "python", 0.95), Verbatim);
        assert_eq!(route_sniffed("code", "css", 0.99), Skip);
        assert_eq!(route_sniffed("code", "javascript", 0.99), Skip);
        assert_eq!(route_sniffed("document", "pdf", 0.99), Extract);
        assert_eq!(route_sniffed("archive", "zip", 0.99), Extract);
        assert_eq!(route_sniffed("executable", "elf", 0.99), Skip);
        assert_eq!(route_sniffed("unknown", "txt", 0.99), Skip);
        // Low confidence never routes to content.
        assert_eq!(route_sniffed("text", "markdown", 0.3), Skip);
    }

    #[test]
    fn format_labels() {
        assert_eq!(
            verbatim_format(Some("text/markdown; charset=utf-8")),
            "markdown"
        );
        assert_eq!(verbatim_format(Some("application/json")), "json");
        assert_eq!(verbatim_format(Some("text/csv")), "csv");
        assert_eq!(verbatim_format(Some("text/plain")), "text");
        assert_eq!(verbatim_format(None), "text");
        assert!(is_markdown(Some("text/markdown")));
        assert!(!is_markdown(Some("text/plain")));
        assert!(!is_markdown(None));
    }
}
