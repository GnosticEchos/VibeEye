//! Page validation layer — filters out error pages, soft-404s, and low-quality content.

use crate::tools::common::PageCapture;

/// Configurable rules for rejecting pages before persistence.
#[derive(Debug, Clone)]
pub struct PageValidator {
    /// Reject pages with HTTP status >= 400.
    pub reject_4xx: bool,
    /// Reject pages with HTTP status >= 500.
    pub reject_5xx: bool,
    /// Title substrings that indicate a soft-404 (200 OK but not found).
    pub soft_404_patterns: Vec<String>,
    /// Minimum content length (in chars) after extraction.
    pub min_content_length: usize,
    /// Reject pages with `<meta name="robots" content="noindex">`.
    pub check_robots_noindex: bool,
    /// Reject short anti-bot interstitials (Netlify/Cloudflare challenge pages
    /// served with HTTP 200).
    pub check_bot_challenge: bool,
}

impl Default for PageValidator {
    fn default() -> Self {
        Self {
            reject_4xx: true,
            reject_5xx: true,
            soft_404_patterns: vec![
                "page not found".to_string(),
                "file not found".to_string(),
                "not found".to_string(),
                "no such".to_string(),
                "404".to_string(),
            ],
            min_content_length: 50,
            check_robots_noindex: true,
            check_bot_challenge: true,
        }
    }
}

impl PageValidator {
    /// Validate a captured page. Returns `Ok(())` if the page passes all checks,
    /// or `Err(reason)` describing the first failure.
    pub fn validate(&self, capture: &PageCapture) -> Result<(), String> {
        if let Some(status) = capture.http_status {
            self.check_http_status(status)?;
        }
        if let Some(ref title) = capture.title {
            self.check_soft_404(title)?;
        }
        self.check_content_length(capture.html.len())?;
        self.check_error_content(&capture.html)?;
        self.check_robots_noindex(&capture.html)?;
        if self.check_bot_challenge {
            check_bot_challenge(&capture.html)?;
        }
        Ok(())
    }

    fn check_http_status(&self, status: u16) -> Result<(), String> {
        if self.reject_4xx && (400..500).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        if self.reject_5xx && status >= 500 {
            return Err(format!("HTTP {status}"));
        }
        Ok(())
    }

    fn check_soft_404(&self, title: &str) -> Result<(), String> {
        let lower = title.to_lowercase();
        for pat in &self.soft_404_patterns {
            if lower.contains(pat) {
                return Err(format!("soft 404 (title contains \"{pat}\")"));
            }
        }
        Ok(())
    }

    fn check_content_length(&self, len: usize) -> Result<(), String> {
        if len < self.min_content_length {
            return Err(format!(
                "content too short ({len} chars, min {})",
                self.min_content_length
            ));
        }
        Ok(())
    }

    fn check_error_content(&self, html: &str) -> Result<(), String> {
        let lower = html.to_lowercase();
        for marker in [
            "unknown content type",
            "error loading page",
            "could not load the requested page",
        ] {
            if lower.contains(marker) {
                return Err(format!("error page content contains \"{marker}\""));
            }
        }
        Ok(())
    }

    fn check_robots_noindex(&self, html: &str) -> Result<(), String> {
        if !self.check_robots_noindex {
            return Ok(());
        }
        let document = scraper::Html::parse_document(html);
        let selector = scraper::Selector::parse("meta").expect("static meta selector is valid");
        for el in document.select(&selector) {
            let element = el.value();
            let name = element.attr("name").unwrap_or("");
            if !name.eq_ignore_ascii_case("robots") {
                continue;
            }
            let Some(content) = element.attr("content") else {
                continue;
            };
            let is_noindex = content
                .split(',')
                .map(|d| d.trim().to_lowercase())
                .any(|d| d == "noindex" || d == "none");
            if is_noindex {
                return Err("robots noindex".to_string());
            }
        }
        Ok(())
    }
}

/// Anti-bot interstitial signatures (Netlify, Cloudflare, generic captcha).
/// These pages arrive with HTTP 200 and a benign title, so title-based
/// soft-404 checks miss them.
const BOT_CHALLENGE_SIGNATURES: &[&str] = &[
    "verifying your connection",
    "security by netlify",
    "checking your browser before accessing",
    "enable javascript and cookies to continue",
    "ddos protection by cloudflare",
    "attention required! | cloudflare",
    "please complete the security check",
    "verify you are human",
];

/// Challenge bodies are tiny; the length guard keeps legitimate articles
/// *about* these services from being rejected.
const BOT_CHALLENGE_MAX_HTML: usize = 8000;

pub fn filter_reason(reason: &str) -> Option<&'static str> {
    (reason == "robots noindex").then_some("robots-noindex")
}

fn check_bot_challenge(html: &str) -> Result<(), String> {
    if html.len() > BOT_CHALLENGE_MAX_HTML {
        return Ok(());
    }
    let lower = html.to_lowercase();
    for sig in BOT_CHALLENGE_SIGNATURES {
        if lower.contains(sig) {
            return Err(format!("bot challenge page ({sig})"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_capture(title: &str, html: &str, status: Option<u16>) -> PageCapture {
        PageCapture {
            url: "https://example.com".to_string(),
            html: html.to_string(),
            title: Some(title.to_string()),
            http_status: status,
            local_storage: None,
            etag: None,
            last_modified: None,
            content_hash: None,
            content_type: None,
        }
    }

    #[test]
    fn test_rejects_404_status() {
        let v = PageValidator::default();
        let cap = make_capture("OK", "<html><body>content</body></html>", Some(404));
        assert_eq!(v.validate(&cap), Err("HTTP 404".to_string()));
    }

    #[test]
    fn test_rejects_500_status() {
        let v = PageValidator::default();
        let cap = make_capture("OK", "<html><body>content</body></html>", Some(500));
        assert_eq!(v.validate(&cap), Err("HTTP 500".to_string()));
    }

    #[test]
    fn test_accepts_200_status() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            "<html><body>this is a real page with plenty of content here that exceeds fifty characters</body></html>",
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_rejects_soft_404_title() {
        let v = PageValidator::default();
        let cap = make_capture(
            "Page not found · GitHub Pages",
            "<html><body>content</body></html>",
            Some(200),
        );
        assert_eq!(
            v.validate(&cap),
            Err("soft 404 (title contains \"page not found\")".to_string())
        );
    }

    #[test]
    fn test_rejects_short_content() {
        let v = PageValidator::default();
        let cap = make_capture("OK", "hi", Some(200));
        assert_eq!(
            v.validate(&cap),
            Err("content too short (2 chars, min 50)".to_string())
        );
    }

    #[test]
    fn test_rejects_engine_error_content() {
        let v = PageValidator::default();
        let cap = make_capture(
            "",
            "Unknown content type (text/markdown;charset=utf-8).",
            Some(200),
        );
        assert!(
            v.validate(&cap)
                .is_err_and(|reason| reason.contains("unknown content type"))
        );
    }

    #[test]
    fn test_rejects_noindex() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><meta name="robots" content="noindex"></head><body>content</body></html>"#,
            Some(200),
        );
        assert_eq!(v.validate(&cap), Err("robots noindex".to_string()));
    }

    #[test]
    fn test_rejects_netlify_challenge() {
        let v = PageValidator::default();
        let cap = make_capture(
            "tauri.app",
            "<html><body><h1>tauri.app</h1><p>We are verifying your connection. This will only take a few seconds...</p><p>Security by Netlify</p></body></html>",
            Some(200),
        );
        assert!(v.validate(&cap).unwrap_err().starts_with("bot challenge"));
    }

    #[test]
    fn test_rejects_cloudflare_challenge() {
        let v = PageValidator::default();
        let cap = make_capture(
            "Just a moment...",
            "<html><body>Checking your browser before accessing example.com. Enable JavaScript and cookies to continue.</body></html>",
            Some(200),
        );
        assert!(v.validate(&cap).unwrap_err().starts_with("bot challenge"));
    }

    #[test]
    fn test_long_article_about_challenges_passes() {
        let v = PageValidator::default();
        let body = format!(
            "<html><body>{}<p>Cloudflare shows \"Enable JavaScript and cookies to continue\" on challenge pages.</p></body></html>",
            "<p>Real documentation content.</p>".repeat(400)
        );
        let cap = make_capture("Bot protection explained", &body, Some(200));
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_bot_challenge_check_can_be_disabled() {
        let v = PageValidator {
            check_bot_challenge: false,
            ..Default::default()
        };
        let cap = make_capture(
            "tauri.app",
            "<html><body>We are verifying your connection. Security by Netlify. Padding to reach the minimum length.</body></html>",
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_allows_index_follow_with_noindex_in_body() {
        let v = PageValidator::default();
        let cap = make_capture(
            "SELECT statement",
            r#"<html><head><meta name="robots" content="index, follow"></head><body>CREATE INDEX ... WITH NOINDEX is a SurrealQL keyword used to build indexes concurrently without blocking</body></html>"#,
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_rejects_noindex_nofollow() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><meta name="robots" content="noindex, nofollow"></head><body>content</body></html>"#,
            Some(200),
        );
        assert_eq!(v.validate(&cap), Err("robots noindex".to_string()));
    }

    #[test]
    fn test_rejects_none_directive() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><meta name="robots" content="none"></head><body>content</body></html>"#,
            Some(200),
        );
        assert_eq!(v.validate(&cap), Err("robots noindex".to_string()));
    }

    #[test]
    fn test_allows_mixed_tokens_without_noindex() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><meta name="robots" content="index, follow, noarchive"></head><body>content</body></html>"#,
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_ignores_robots_and_noindex_outside_meta() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><body><p>Search engines use robots directives like noindex to control indexing behavior of crawlers</p></body></html>"#,
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_rejects_uppercase_robots_meta() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><META NAME="ROBOTS" CONTENT="NOINDEX"></head><body>content</body></html>"#,
            Some(200),
        );
        assert_eq!(v.validate(&cap), Err("robots noindex".to_string()));
    }

    #[test]
    fn test_ignores_noindex_on_other_bot_meta() {
        let v = PageValidator::default();
        let cap = make_capture(
            "OK",
            r#"<html><head><meta name="googlebot" content="noindex"><meta name="robots" content="index, follow"></head><body>content</body></html>"#,
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }

    #[test]
    fn test_accepts_valid_page() {
        let v = PageValidator::default();
        let cap = make_capture(
            "Good Page",
            "<html><body>this is a real page with plenty of content here</body></html>",
            Some(200),
        );
        assert!(v.validate(&cap).is_ok());
    }
}
