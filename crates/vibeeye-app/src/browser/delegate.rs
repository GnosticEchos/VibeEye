//! Headless `WebViewDelegate` and event-loop waker.
//!
//! The delegate is intentionally minimal: it surfaces crash/console
//! diagnostics and filters non-content subresources (images, fonts, media,
//! third-party analytics) so crawls don't hang on trackers or waste bandwidth
//! on bytes that never reach the extracted text.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use content_security_policy::Destination;
use servo::{
    ConsoleLogLevel, EventLoopWaker, WebResourceLoad, WebResourceResponse, WebView, WebViewDelegate,
};
use tracing::{debug, trace, warn};
use url::Url;

/// Third-party analytics/telemetry hosts whose subresources are cancelled.
/// Domain patterns match exact host or subdomain; posthog/sentry also match
/// as substrings (they appear under many customer subdomains).
const ANALYTICS_DOMAINS: &[&str] = &[
    "googletagmanager.com",
    "google-analytics.com",
    "analytics.twitter.com",
    "t.co",
];
const ANALYTICS_SUBSTRINGS: &[&str] = &["posthog", "sentry"];

fn is_analytics_host(host: &str) -> bool {
    ANALYTICS_DOMAINS
        .iter()
        .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
        || ANALYTICS_SUBSTRINGS
            .iter()
            .any(|pattern| host.contains(pattern))
}

/// Non-content destinations that never contribute to extracted text/DOM.
fn is_non_content_destination(destination: Destination) -> bool {
    matches!(
        destination,
        Destination::Image
            | Destination::Font
            | Destination::Audio
            | Destination::Video
            | Destination::Track
    )
}

#[derive(Clone)]
pub(crate) struct EventLoopWakerImpl(pub(crate) Arc<AtomicBool>);

impl EventLoopWaker for EventLoopWakerImpl {
    fn clone_box(&self) -> Box<dyn EventLoopWaker> {
        Box::new(self.clone())
    }

    fn wake(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[derive(Default)]
pub(crate) struct HeadlessWebViewDelegate;

impl WebViewDelegate for HeadlessWebViewDelegate {
    fn notify_url_changed(&self, _webview: WebView, _url: Url) {
        debug!("URL changed");
    }

    fn notify_load_status_changed(&self, _webview: WebView, status: servo::LoadStatus) {
        debug!(?status, "load status changed");
    }

    fn notify_new_frame_ready(&self, _webview: WebView) {
        // Fires per rendered frame; trace-only to avoid unbounded DEBUG volume
        // during crawls (observed: 6.6 GB of logs for one crawl).
        trace!("new frame ready");
    }

    fn notify_crashed(&self, _webview: WebView, _reason: String, _backtrace: Option<String>) {
        warn!("webview crashed: {_reason}");
    }

    fn show_console_message(&self, _webview: WebView, level: ConsoleLogLevel, message: String) {
        // Route page console output to tracing so JS hydration exceptions are
        // observable with `vibe-eye -v extract <url>`. Errors/warnings at debug
        // (visible under -v); the rest at trace to avoid log flooding.
        match level {
            ConsoleLogLevel::Error | ConsoleLogLevel::Warn => {
                debug!(?level, %message, "webview console");
            }
            _ => trace!(?level, %message, "webview console"),
        }
    }

    fn load_web_resource(&self, _webview: WebView, load: WebResourceLoad) {
        // Never block the main document or its redirects.
        if load.request.is_for_main_frame {
            return;
        }
        let host = load.request.url.host_str().unwrap_or("");
        if is_non_content_destination(load.request.destination) || is_analytics_host(host) {
            let url = load.request.url.clone().into_url();
            // Intercept then cancel → network error for this subresource only.
            load.intercept(WebResourceResponse::new(url)).cancel();
        }
        // Otherwise drop the load: the default responder sends DoNotIntercept.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytics_host_matching() {
        assert!(is_analytics_host("www.googletagmanager.com"));
        assert!(is_analytics_host("google-analytics.com"));
        assert!(is_analytics_host("region1.google-analytics.com"));
        assert!(is_analytics_host("app.posthog.com"));
        assert!(is_analytics_host("o123.ingest.sentry.io"));
        assert!(!is_analytics_host("example.com"));
        assert!(!is_analytics_host("surrealdb.com"));
        assert!(!is_analytics_host("static.content.com"));
    }

    #[test]
    fn non_content_destinations() {
        assert!(is_non_content_destination(Destination::Image));
        assert!(is_non_content_destination(Destination::Font));
        assert!(is_non_content_destination(Destination::Video));
        assert!(!is_non_content_destination(Destination::Script));
        assert!(!is_non_content_destination(Destination::Document));
        assert!(!is_non_content_destination(Destination::Style));
    }
}
