//! Sitemap.xml fetcher and parser (recursive: sitemap indexes are followed).

use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::HashSet;
use std::time::Duration;

/// Maximum sitemap documents fetched per call (index + children).
const MAX_SITEMAP_DOCS: usize = 51;

/// Fetch and parse a sitemap.xml, returning the list of page `<loc>` URLs.
/// Sitemap indexes (`<sitemapindex>`) are followed one level deep (children
/// may themselves be urlsets). Uses the provided base_url to construct the
/// sitemap URL.
pub async fn fetch_sitemap(base_url: &str) -> Vec<String> {
    // Construct sitemap URL from the base URL (e.g., https://example.com/docs → https://example.com/docs/sitemap.xml)
    let start = format!("{}/sitemap.xml", base_url.trim_end_matches('/'));
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::debug!(error = %e, "failed to create HTTP client for sitemap");
            return Vec::new();
        }
    };

    let mut pages = Vec::new();
    let mut pending = vec![start];
    let mut seen = HashSet::new();

    while let Some(url) = pending.pop() {
        if !seen.insert(url.clone()) || seen.len() > MAX_SITEMAP_DOCS {
            break;
        }
        let body = match client.get(&url).send().await {
            Ok(resp) if resp.status().is_success() => match resp.text().await {
                Ok(t) => t,
                Err(e) => {
                    tracing::debug!(error = %e, url, "failed to read sitemap response");
                    continue;
                }
            },
            Ok(resp) => {
                tracing::debug!(status = resp.status().as_u16(), url, "sitemap not found");
                continue;
            }
            Err(e) => {
                tracing::debug!(error = %e, url, "failed to fetch sitemap");
                continue;
            }
        };
        let (mut page_urls, children) = parse_sitemap(&body);
        pages.append(&mut page_urls);
        pending.extend(children);
    }

    pages
}

/// Parse sitemap XML text, returning (page URLs, child sitemap URLs).
fn parse_sitemap(xml: &str) -> (Vec<String>, Vec<String>) {
    let mut reader = Reader::from_str(xml);
    let mut pages = Vec::new();
    let mut children = Vec::new();
    let mut buf = Vec::new();
    let mut in_loc = false;
    let mut is_index = false;

    while let Ok(event) = reader.read_event_into(&mut buf) {
        match &event {
            Event::Eof => break,
            Event::Start(e) if e.name().0 == "sitemapindex" => is_index = true,
            Event::Start(e) if e.name().0 == "loc" => in_loc = true,
            Event::End(e) if e.name().0 == "loc" => in_loc = false,
            Event::Text(e) if in_loc => {
                let url = e.trim();
                if !url.is_empty() {
                    if is_index {
                        children.push(url.to_string());
                    } else {
                        pages.push(url.to_string());
                    }
                }
            }
            _ => {}
        }
        buf.clear();
    }

    (pages, children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_sitemap() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <url>
    <loc>https://example.com/page1</loc>
    <lastmod>2024-01-01</lastmod>
  </url>
  <url>
    <loc>https://example.com/page2</loc>
  </url>
</urlset>"#;

        let (pages, children) = parse_sitemap(xml);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0], "https://example.com/page1");
        assert_eq!(pages[1], "https://example.com/page2");
        assert!(children.is_empty());
    }

    #[test]
    fn test_parse_sitemap_empty() {
        let (pages, children) = parse_sitemap("<urlset></urlset>");
        assert!(pages.is_empty());
        assert!(children.is_empty());
    }

    #[test]
    fn test_parse_sitemap_index() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<sitemapindex xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">
  <sitemap><loc>https://example.com/sitemap-1.xml</loc></sitemap>
  <sitemap><loc>https://example.com/sitemap-2.xml</loc></sitemap>
</sitemapindex>"#;

        let (pages, children) = parse_sitemap(xml);
        assert!(pages.is_empty());
        assert_eq!(children.len(), 2);
        assert_eq!(children[0], "https://example.com/sitemap-1.xml");
    }
}
