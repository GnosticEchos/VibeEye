//! High-fidelity Markdown distillation from rendered HTML.
//!
//! Uses `html-to-markdown-rs` (astral-tl parser) for robust heading/link/list/table/code
//! conversion. Replaces the primitive `strip_html` stub from pre-WP06.

use crate::{Error, Result};

/// Convert raw HTML into clean Markdown.
///
/// Handles headings, paragraphs, links, lists, tables, code blocks,
/// blockquotes and inline emphasis.
pub fn html_to_markdown(html: &str) -> Result<String> {
    // Disable the converter's metadata pass: by default it prepends a YAML
    // frontmatter block (meta-description/title/etc.) to the content, which
    // leaks into stored pages and becomes junk search chunks. Page metadata
    // is extracted separately (extraction::dom), not from the markdown.
    let options = html_to_markdown_rs::options::ConversionOptions {
        extract_metadata: false,
        ..Default::default()
    };
    let result = html_to_markdown_rs::convert(html, options)
        .map_err(|e| Error::Extraction(format!("markdown conversion: {e}")))?;

    Ok(result.content.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_heading_and_paragraph() {
        let html = "<h1>Hello</h1><p>World</p>";
        let md = html_to_markdown(html).unwrap();
        assert!(md.contains("# Hello"));
        assert!(md.contains("World"));
    }

    #[test]
    fn test_link() {
        let html = r#"<a href="https://example.com">click me</a>"#;
        let md = html_to_markdown(html).unwrap();
        assert!(md.contains("[click me](https://example.com)"));
    }

    #[test]
    fn test_list() {
        let html = "<ul><li>one</li><li>two</li></ul>";
        let md = html_to_markdown(html).unwrap();
        assert!(md.contains("- one"));
        assert!(md.contains("- two"));
    }

    #[test]
    fn test_code_block() {
        let html = "<pre><code>fn main() {}</code></pre>";
        let md = html_to_markdown(html).unwrap();
        assert!(md.contains("```"));
        assert!(md.contains("fn main()"));
    }

    #[test]
    fn test_no_yaml_frontmatter() {
        // A full document with head metadata must not gain a YAML frontmatter
        // block — that leaked into stored content and produced junk chunks.
        let html = r##"<html><head><title>WebGPU - The Servo Book</title>
            <meta name="description" content="WebGPU docs">
            <meta name="theme-color" content="#ffffff"></head>
            <body><h1>WebGPU</h1><p>Real content here.</p></body></html>"##;
        let md = html_to_markdown(html).unwrap();
        assert!(!md.contains("---"), "no frontmatter delimiters: {md}");
        assert!(!md.contains("meta-description"), "no meta keys: {md}");
        assert!(!md.contains("meta-theme-color"), "no meta keys: {md}");
        assert!(md.contains("# WebGPU"), "body content preserved: {md}");
        assert!(
            md.contains("Real content here."),
            "body content preserved: {md}"
        );
    }
}
