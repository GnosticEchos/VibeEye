//! Content extraction from rendered DOM
//!
//! Markdown distillation and raw HTML extraction.
//! Full implementation in WP06.

use crate::Result;
use scraper::{Html, Selector};
use vibeeye_core::ContentFormat;

pub mod dom;
pub mod markdown;

/// Elements that are never page content — remove before extraction.
const NOISE_SELECTORS: &[&str] = &[
    "script",
    "style",
    "svg",
    "nav",
    "header",
    "footer",
    "aside",
    "noscript",
    "iframe",
    "canvas",
    "template",
    "img[src^=\"data:image/svg+xml\"]",
    "img[src*=\"analytics\"]",
    "img[src*=\"t.co\"]",
    "img[src*=\"twitter.com\"]",
    "a[rel=\"prev\"]",
    "a[rel=\"next\"]",
    "a[href*=\"/edit/\"]",
    "a[href*=\"/issues/new\"]",
    ".pagination",
    ".page-nav",
    ".article-nav",
    ".prev-next",
    "._page-navigation",
];

/// Strip non-content markup (scripts, styles, SVGs, nav, etc.)
/// before converting to text or markdown.
pub fn clean_html(html: &str) -> String {
    let mut document = Html::parse_document(html);
    for sel_str in NOISE_SELECTORS {
        let Ok(selector) = Selector::parse(sel_str) else {
            continue;
        };
        let nodes: Vec<_> = document.select(&selector).map(|el| el.id()).collect();
        for id in nodes {
            if let Some(mut node) = document.tree.get_mut(id) {
                node.detach();
            }
        }
    }
    document.html()
}

/// Extract content from HTML string in the requested format.
pub fn extract(html: &str, format: ContentFormat) -> Result<String> {
    let cleaned = clean_html(html);
    match format {
        ContentFormat::Html => Ok(html.to_string()),
        ContentFormat::Text => Ok(strip_html(&cleaned)),
        ContentFormat::Markdown => Ok(remove_nav_and_analytics_noise(&markdown::html_to_markdown(
            &cleaned,
        )?)),
    }
}

/// Extract content from a non-HTML body (Markdown, JSON, CSV, …) that was
/// fetched verbatim. The body is already a complete document: markdown is
/// returned as-is; other text-family formats are only distilled when plain
/// text is requested.
pub fn extract_verbatim(body: &str, format: ContentFormat) -> String {
    match format {
        ContentFormat::Text => body.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => body.to_string(),
    }
}

/// First level-1 ATX heading of a Markdown document, used as the page title
/// (there is no HTML `<title>` to read). Skips fenced code blocks so a `#`
/// comment inside a shell sample is not mistaken for a heading.
pub fn markdown_title(md: &str) -> Option<String> {
    let mut in_fence = false;
    for line in md.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence && let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// Simple HTML-to-text stripper.
///
/// Used for `ContentFormat::Text` — a fast, lossy conversion that
/// removes all tags and collapses whitespace.
pub fn strip_html(html: &str) -> String {
    let text = html
        .split('<')
        .filter_map(|s| s.split('>').nth(1))
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");

    remove_nav_and_analytics_noise(&text)
}

fn remove_nav_and_analytics_noise(text: &str) -> String {
    let mut cleaned = text.to_string();

    if let Some(idx) = cleaned.find("Edit page")
        && let Some(prev_idx) = cleaned[idx..].find("Previous")
    {
        cleaned.truncate(idx + prev_idx);
    }

    if let Some(helpful_idx) = cleaned.find("Was this page helpful")
        && let Some(prev_idx) = cleaned[helpful_idx..].find("Previous")
    {
        cleaned.truncate(helpful_idx + prev_idx);
    }

    for pattern in ["analytics.twitter.com", "t.co/1/i/adsct", "analytics."] {
        while let Some(start) = cleaned.find(pattern) {
            let end = cleaned[start..]
                .find(')')
                .map(|i| start + i + 1) // +1 to include the ')'
                .unwrap_or(cleaned.len());
            // Use exclusive range to avoid panic when end == cleaned.len()
            if start < end && end <= cleaned.len() {
                cleaned.replace_range(start..end, "");
            } else {
                break; // Safety: avoid infinite loop if pattern at end
            }
        }
    }

    // Line-preserving cleanup: trim trailing horizontal whitespace per line
    // and collapse 3+ consecutive newlines to a blank line. Full whitespace
    // collapsing would destroy Markdown headings, code blocks, and tables.
    let trimmed: Vec<&str> = cleaned
        .lines()
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect();
    let joined = trimmed.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newline_run = 0;
    for ch in joined.chars() {
        if ch == '\n' {
            newline_run += 1;
            if newline_run <= 2 {
                out.push(ch);
            }
        } else {
            newline_run = 0;
            out.push(ch);
        }
    }
    out.trim().to_string()
}

/// Extract page title from raw HTML.
///
/// Delegates to the DOM metadata extractor for robust parsing
/// (handles `<title>`, Open Graph, and JSON-LD).
pub fn extract_title(html: &str) -> Option<String> {
    dom::extract_metadata(html).ok().and_then(|meta| meta.title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_extraction_preserves_newlines_and_headings() {
        let html = "<html><body><h1>Title</h1><p>First paragraph.</p>\
                    <h2>Section</h2><p>Second paragraph.</p>\
                    <pre><code>line1\nline2</code></pre></body></html>";
        let md = extract(html, ContentFormat::Markdown).unwrap();
        assert!(md.contains('\n'), "markdown must keep line breaks: {md:?}");
        assert!(
            md.lines().any(|l| l.starts_with("# Title")),
            "heading must start a line: {md:?}"
        );
        assert!(
            md.lines().any(|l| l.starts_with("## Section")),
            "subheading must start a line: {md:?}"
        );
    }

    #[test]
    fn markdown_extraction_collapses_excess_blank_lines() {
        let html = "<html><body><p>a</p><br><br><br><br><p>b</p></body></html>";
        let md = extract(html, ContentFormat::Markdown).unwrap();
        assert!(!md.contains("\n\n\n"), "3+ newlines must collapse: {md:?}");
    }

    #[test]
    fn text_extraction_stays_single_line() {
        let html = "<html><body><h1>Title</h1><p>Some text.</p></body></html>";
        let text = extract(html, ContentFormat::Text).unwrap();
        assert!(!text.contains('\n'), "plain text stays collapsed: {text:?}");
    }

    #[test]
    fn noise_removal_keeps_multiline_structure() {
        let input = "# Heading\n\nBody text.  \n\n\n\nMore text.\t\n";
        let cleaned = remove_nav_and_analytics_noise(input);
        assert_eq!(cleaned, "# Heading\n\nBody text.\n\nMore text.");
    }

    #[test]
    fn markdown_title_reads_first_h1() {
        assert_eq!(
            markdown_title("Intro line\n\n# Real Title\n\n## Sub\n"),
            Some("Real Title".to_string())
        );
        assert_eq!(markdown_title("## Only h2\n\ntext"), None);
        assert_eq!(markdown_title(""), None);
    }

    #[test]
    fn markdown_title_skips_fenced_code() {
        let md = "```sh\n# comment not a heading\necho hi\n```\n\n# Actual Title\n";
        assert_eq!(markdown_title(md), Some("Actual Title".to_string()));
    }

    #[test]
    fn verbatim_extraction_passthrough_and_text() {
        let md = "# T\n\nbody  with\nlines\n";
        assert_eq!(extract_verbatim(md, ContentFormat::Markdown), md);
        assert_eq!(extract_verbatim(md, ContentFormat::Html), md);
        assert_eq!(
            extract_verbatim(md, ContentFormat::Text),
            "# T body with lines"
        );
    }
}
