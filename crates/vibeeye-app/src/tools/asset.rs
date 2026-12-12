//! Document/asset extraction via the xberg Rust core (Step 4b).
//!
//! Binary documents (PDF, Office, spreadsheets) and archives (zip/tar/7z)
//! carry page text that Servo cannot render and verbatim capture cannot read.
//! xberg extracts that text from the already-fetched probe body — no second
//! download — and the result flows through the normal page → chunk → embed
//! pipeline like any Markdown page.
//!
//! Only the Rust core is used (never the `surrealdb-xberg` Python package).
//! The feature set is text-extraction only: no OCR/ONNX/LLM, so scanned/image
//! PDFs yield little or no text and are skipped downstream as empty.

use crate::{Error, Result};

/// Extracted text plus an optional document title.
pub(crate) struct ExtractedAsset {
    pub content: String,
    pub title: Option<String>,
}

/// Upper bounds so a single archive cannot dominate memory or the index.
const MAX_MEMBERS: usize = 500;
const MAX_TOTAL_CHARS: usize = 2_000_000;

/// Extract text from a document/archive body.
///
/// `mime` is the probed Content-Type essence; `url` supplies a filename hint
/// for xberg's MIME detection and a fallback title.
pub(crate) async fn extract_asset(bytes: Vec<u8>, mime: &str, url: &str) -> Result<ExtractedAsset> {
    let filename = url
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let input = xberg::ExtractInput::from_bytes(bytes, mime, filename.clone());
    let config = xberg::ExtractionConfig::default();
    let output = xberg::extract(input, &config)
        .await
        .map_err(|e| Error::Extraction(format!("xberg extraction failed: {e}")))?;

    let mut parts: Vec<String> = Vec::new();
    let mut title: Option<String> = None;
    let mut total = 0usize;
    let mut members = 0usize;

    for doc in &output.results {
        if title.is_none() {
            title = doc.metadata.title.clone().filter(|t| !t.trim().is_empty());
        }
        match &doc.children {
            // Archive: emit each member under its path as a heading.
            Some(children) => {
                for entry in children {
                    if members >= MAX_MEMBERS || total >= MAX_TOTAL_CHARS {
                        break;
                    }
                    let text = entry.result.content.trim();
                    if text.is_empty() {
                        continue;
                    }
                    members += 1;
                    total += text.len();
                    parts.push(format!("## {}\n\n{}", entry.path, text));
                }
            }
            // Single document.
            None => {
                let text = doc.content.trim();
                if !text.is_empty() {
                    total += text.len();
                    parts.push(text.to_string());
                }
            }
        }
        if total >= MAX_TOTAL_CHARS {
            break;
        }
    }

    let content = parts.join("\n\n");
    if content.trim().is_empty() {
        return Err(Error::Extraction(
            "xberg extracted no text (scanned/image-only document?)".into(),
        ));
    }
    if title.is_none() {
        title = filename.map(|f| f.trim_end_matches(".pdf").to_string());
    }
    Ok(ExtractedAsset { content, title })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn fetch(url: &str) -> Vec<u8> {
        reqwest::get(url)
            .await
            .expect("fetch asset")
            .bytes()
            .await
            .expect("read bytes")
            .to_vec()
    }

    /// Opt-in live extraction test (network required). Skipped unless
    /// VIBEYE_XBERG_TEST=1. Verifies real PDF + archive extraction end to end.
    #[tokio::test]
    async fn live_pdf_and_archive_extraction() {
        if std::env::var("VIBEYE_XBERG_TEST").as_deref() != Ok("1") {
            eprintln!("VIBEYE_XBERG_TEST not set; skipping live xberg test");
            return;
        }
        let pdf = fetch("https://www.orimi.com/pdf-test.pdf").await;
        let asset = extract_asset(pdf, "application/pdf", "https://www.orimi.com/pdf-test.pdf")
            .await
            .expect("pdf extraction");
        assert!(asset.content.contains("PDF"), "pdf text missing");
        assert!(asset.content.len() > 50);

        let zip = fetch(
            "https://www.learningcontainer.com/wp-content/uploads/2020/05/sample-zip-file.zip",
        )
        .await;
        let asset = extract_asset(zip, "application/zip", "https://x/sample-zip-file.zip")
            .await
            .expect("zip extraction");
        // Archive members are emitted under their path as a heading.
        assert!(
            asset.content.contains("## "),
            "archive member heading missing"
        );
    }
}
