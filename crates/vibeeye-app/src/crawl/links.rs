//! Link extraction and URL normalization for the BFS crawler.

use scraper::{Html, Selector};
use url::Url;

/// Extract all valid `<a href="...">` links from HTML, resolving relative
/// URLs against the base and filtering out non-HTTP schemes.
pub fn extract_links(html: &str, base_url: &Url) -> Vec<String> {
    let document = Html::parse_document(html);
    let selector = Selector::parse("a[href]").expect("static selector is valid");

    let mut links = Vec::new();
    for element in document.select(&selector) {
        if let Some(href) = element.value().attr("href")
            && let Some(absolute) = resolve_link(href, base_url)
        {
            links.push(absolute);
        }
    }
    links
}

/// Extract Markdown link targets (`[text](target)`) from a Markdown body,
/// resolving relative URLs against the base. Images (`![alt](src)`) and
/// non-navigable schemes are skipped, mirroring [`extract_links`] semantics.
/// Fenced code blocks are ignored so sample code doesn't seed the frontier.
pub fn extract_markdown_links(md: &str, base_url: &Url) -> Vec<String> {
    let mut links = Vec::new();
    let mut in_fence = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'['
                && (i == 0 || bytes[i - 1] != b'!')
                && let Some(close) = find_close_bracket(line, i)
                && line[close + 1..].starts_with('(')
                && let Some(end) = line[close + 2..].find(')')
            {
                let target = line[close + 2..close + 2 + end].trim();
                // Strip an optional link title: [t](url "title")
                let target = target.split_whitespace().next().unwrap_or("");
                if let Some(absolute) = resolve_link(target, base_url) {
                    links.push(absolute);
                }
                i = close + 2 + end + 1;
                continue;
            }
            i += 1;
        }
    }
    links
}

/// Index of the `]` closing the `[` at `open`, accounting for one nesting
/// level (e.g. `[![img](src)](target)` inner brackets).
fn find_close_bracket(line: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, ch) in line.char_indices().skip_while(|(i, _)| *i < open) {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// Resolve a potentially-relative link against a base URL.
///
/// Returns `None` for fragments, `javascript:`, `mailto:`, `tel:`,
/// and other non-HTTP(S) schemes.
fn resolve_link(raw: &str, base: &Url) -> Option<String> {
    if is_non_navigable(raw) {
        return None;
    }

    let resolved = base.join(raw).ok()?;
    if !is_http_scheme(resolved.scheme()) {
        return None;
    }

    Some(normalize_url(resolved.as_ref()))
}

fn is_non_navigable(raw: &str) -> bool {
    if raw.starts_with('#') || raw.is_empty() {
        return true;
    }
    let lower = raw.to_ascii_lowercase();
    lower.starts_with("javascript:")
        || lower.starts_with("mailto:")
        || lower.starts_with("tel:")
        || lower.starts_with("data:")
}

fn is_http_scheme(scheme: &str) -> bool {
    matches!(scheme.to_ascii_lowercase().as_str(), "http" | "https")
}

/// Normalize a URL for deduplication:
/// - strip fragment
/// - collapse duplicate slashes in path
/// - remove default port
/// - lowercase scheme and host
pub fn normalize_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_string();
    };

    let scheme = parsed.scheme().to_ascii_lowercase();
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();

    let port = parsed.port_or_known_default();
    let port_str = match port {
        Some(80) if scheme == "http" => String::new(),
        Some(443) if scheme == "https" => String::new(),
        Some(p) => format!(":{p}"),
        None => String::new(),
    };

    let path = parsed.path();
    let path = path.replace("//", "/");

    let query = parsed.query();
    let query_str = query.map_or(String::new(), |q| format!("?{q}"));

    format!("{scheme}://{host}{port_str}{path}{query_str}")
}

/// Return true when `url` shares the same origin (scheme + host + effective
/// port) as `origin_url`.
pub fn is_same_origin(url: &str, origin_url: &Url) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let scheme = parsed.scheme().to_ascii_lowercase();
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();

    let origin_scheme = origin_url.scheme().to_ascii_lowercase();
    let origin_host = origin_url.host_str().unwrap_or("").to_ascii_lowercase();

    scheme == origin_scheme
        && host == origin_host
        && parsed.port_or_known_default() == origin_url.port_or_known_default()
}

/// Site scope for sitemap seeds: the seed host and any of its subdomains
/// (www-normalized, same scheme + effective port). A sitemap is the site's
/// own declaration of where its content lives — tauri.app's index
/// legitimately points at v2.tauri.app — so subdomains listed there are
/// trusted even under `same_origin = true`. Link discovery stays strict
/// same-origin. Lookalike hosts (`eviltauri.app`) never match: the suffix
/// must start at a dot boundary.
pub fn is_same_site(url: &str, seed: &Url) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != seed.scheme()
        || parsed.port_or_known_default() != seed.port_or_known_default()
    {
        return false;
    }
    let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
    let base = seed.host_str().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let base = base.strip_prefix("www.").unwrap_or(&base);
    host == base || host.ends_with(&format!(".{base}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_url_strips_fragment() {
        assert_eq!(
            normalize_url("https://example.com/page#section"),
            "https://example.com/page"
        );
    }

    #[test]
    fn test_normalize_url_collapses_slashes() {
        assert_eq!(
            normalize_url("https://example.com//foo//bar"),
            "https://example.com/foo/bar"
        );
    }

    #[test]
    fn test_normalize_url_lowercases_host() {
        assert_eq!(
            normalize_url("HTTPS://Example.COM/Page"),
            "https://example.com/Page"
        );
    }

    #[test]
    fn test_normalize_url_keeps_query() {
        assert_eq!(
            normalize_url("https://example.com/search?q=rust&lang=en"),
            "https://example.com/search?q=rust&lang=en"
        );
    }

    #[test]
    fn test_is_same_origin() {
        let origin = Url::parse("https://example.com").unwrap();
        assert!(is_same_origin("https://example.com/page", &origin));
        assert!(is_same_origin("https://example.com:443/page", &origin));
        assert!(!is_same_origin("https://other.com/page", &origin));
        assert!(!is_same_origin("https://example.com:8443/page", &origin));
        let local = Url::parse("http://localhost:8000/").unwrap();
        assert!(is_same_origin("http://localhost:8000/a", &local));
        assert!(!is_same_origin("http://localhost:9000/a", &local));
        assert!(!is_same_origin("http://example.com/page", &origin));
    }

    #[test]
    fn test_is_same_site_allows_subdomains() {
        let root = Url::parse("https://tauri.app").unwrap();
        // The seed host itself and any subdomain are trusted branches.
        assert!(is_same_site("https://tauri.app/start/", &root));
        assert!(is_same_site("https://v2.tauri.app/ja/", &root));
        assert!(is_same_site("https://v1.tauri.app/", &root));
        assert!(is_same_site("https://deep.sub.tauri.app/x", &root));
        // www-normalization: www seed and apex host are the same site.
        let www = Url::parse("https://www.tauri.app").unwrap();
        assert!(is_same_site("https://tauri.app/x", &www));
        assert!(is_same_site("https://v2.tauri.app/x", &www));
    }

    #[test]
    fn test_is_same_site_rejects_unrelated_and_lookalike() {
        let root = Url::parse("https://tauri.app").unwrap();
        // Unrelated hosts and suffix lookalikes must not match (dot boundary).
        assert!(!is_same_site("https://evil.com/x", &root));
        assert!(!is_same_site("https://eviltauri.app/x", &root));
        assert!(!is_same_site("https://tauri.app.evil.com/x", &root));
        assert!(!is_same_site("https://nottauri.app/x", &root));
        // Scheme and effective port still matter.
        assert!(!is_same_site("http://tauri.app/x", &root));
        assert!(!is_same_site("https://tauri.app:8443/x", &root));
        // A subdomain seed does not pull in its parent or siblings.
        let sub = Url::parse("https://v2.tauri.app").unwrap();
        assert!(is_same_site("https://v2.tauri.app/x", &sub));
        assert!(!is_same_site("https://tauri.app/x", &sub));
        assert!(!is_same_site("https://v1.tauri.app/x", &sub));
    }

    #[test]
    fn test_extract_markdown_links() {
        let md = "# Doc\n\nSee [install](./install.md) and [API](https://example.com/api).\n\
                  ![logo](logo.png)\n\
                  [anchor](#section) [mail](mailto:a@b.c)\n\
                  ```md\n[fake](https://fake.example)\n```\n\
                  [titled](page.md \"Title\")\n";
        let base = Url::parse("https://example.com/docs/guide.md").unwrap();
        let links = extract_markdown_links(md, &base);
        assert!(links.contains(&"https://example.com/docs/install.md".to_string()));
        assert!(links.contains(&"https://example.com/api".to_string()));
        assert!(links.contains(&"https://example.com/docs/page.md".to_string()));
        assert_eq!(
            links.len(),
            3,
            "images, anchors, mailto, fenced code skipped: {links:?}"
        );
    }

    #[test]
    fn test_extract_links_basic() {
        let html = "
            <a href=\"/page1\">Page 1</a>
            <a href=\"https://example.com/page2\">Page 2</a>
            <a href=\"//other.com/page3\">Page 3</a>
            <a href=\"#fragment\">Skip</a>
            <a href=\"mailto:test@example.com\">Skip</a>
            <a href=\"javascript:void(0)\">Skip</a>
        ";
        let base = Url::parse("https://example.com").unwrap();
        let links = extract_links(html, &base);

        assert!(links.contains(&"https://example.com/page1".to_string()));
        assert!(links.contains(&"https://example.com/page2".to_string()));
        // protocol-relative //other.com should resolve to https://other.com
        assert!(links.contains(&"https://other.com/page3".to_string()));
        assert_eq!(links.len(), 3);
    }
}
