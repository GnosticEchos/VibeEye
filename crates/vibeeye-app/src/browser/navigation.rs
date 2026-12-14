//! Blocking navigation helpers that run on the Servo engine thread.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo::{Servo, WebView};
use tracing::trace;

use crate::{Error, Result};

/// Evaluate a JavaScript snippet on the Servo engine thread and wait for the
/// callback, with a configurable timeout.  DRY helper used by `extract_html`,
/// `extract_text`, and the engine's `eval_js_cmd`.
pub fn eval_js_with_timeout(
    servo: &Servo,
    webview: &WebView,
    script: &str,
    timeout: Duration,
    context: &str,
) -> Result<String> {
    let result_slot: Arc<
        Mutex<Option<std::result::Result<String, servo::JavaScriptEvaluationError>>>,
    > = Arc::new(Mutex::new(None));

    let slot = result_slot.clone();
    webview.evaluate_javascript(script, move |result| {
        let mut guard = slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *guard = Some(result.map(|v| match v {
            servo::JSValue::String(s) => s,
            other => format!("{other:?}"),
        }));
    });

    let start = Instant::now();
    while result_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .is_none()
    {
        if start.elapsed() > timeout {
            return Err(crate::Error::Extraction(format!(
                "{context} timed out (JS callback never fired)"
            )));
        }
        servo.spin_event_loop();
        std::thread::yield_now();
    }

    // The evaluation callback can fire before Servo finishes cleaning up
    // after the script, so queued microtasks may still be pending. Drain a
    // bounded window so DOM reads observe microtask-driven mutations; the
    // bound keeps a runaway microtask chain from hanging the engine thread.
    for _ in 0..10 {
        servo.spin_event_loop();
        std::thread::yield_now();
    }

    let guard = result_slot
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let js_result = guard
        .as_ref()
        .expect("result populated by callback")
        .as_ref()
        .map_err(|e| Error::Extraction(format!("JS eval error: {e:?}")))?
        .clone();

    Ok(js_result)
}

/// Extract raw HTML via JavaScript `document.documentElement.outerHTML`.
///
/// The eval timeout scales with DOM size: serializing a ~50 MB DOM does not
/// fit in a fixed 5 s window (observed on web-scraping.dev/huge-page).
pub fn extract_html(servo: &Servo, webview: &WebView) -> Result<String> {
    // Cheap size probe first; scales the serialization timeout. Node count,
    // not outerHTML.length — the latter itself serializes the whole DOM.
    let size: usize = eval_js_with_timeout(
        servo,
        webview,
        "document.getElementsByTagName('*').length",
        Duration::from_secs(5),
        "extract_html_size_probe",
    )
    .ok()
    .and_then(|s| s.trim().parse().ok())
    .unwrap_or(0);
    // 5s base + ~1s per 10k nodes, capped at 120s.
    let timeout = Duration::from_secs(5 + (size / 10_000) as u64).min(Duration::from_secs(120));

    let js_result = eval_js_with_timeout(
        servo,
        webview,
        "document.documentElement.outerHTML",
        timeout,
        "extract_html",
    )?;
    trace!(html_len = js_result.len(), "extracted html");
    Ok(js_result)
}

/// Extract visible text via JavaScript `document.body.innerText`.
pub fn extract_text(servo: &Servo, webview: &WebView) -> Result<String> {
    let text = eval_js_with_timeout(
        servo,
        webview,
        "document.body ? document.body.innerText : ''",
        Duration::from_secs(5),
        "extract_text",
    )?;
    trace!(text_len = text.len(), "extracted text");
    Ok(text)
}

/// Extract all link URLs from the live DOM (post-JavaScript execution).
pub fn extract_dom_links(servo: &Servo, webview: &WebView) -> Result<Vec<String>> {
    // Serialize as JSON instead of reading the JSValue debug form: the debug
    // string joins array elements with commas, which corrupts any URL that
    // legally contains one.
    let script = r#"
        JSON.stringify(
            Array.from(document.querySelectorAll('a[href]'))
                .map(a => a.href)
                .filter(h => h && !h.startsWith('javascript:') && !h.startsWith('#'))
        )
    "#;
    let result = eval_js_with_timeout(
        servo,
        webview,
        script,
        Duration::from_secs(5),
        "extract_dom_links",
    )?;

    let links = parse_dom_links(&result)?;

    trace!(link_count = links.len(), "extracted dom links");
    Ok(links)
}

/// Parse the JSON array emitted by `extract_dom_links`, dropping non-HTTP(S)
/// schemes. Split out so the comma-in-URL regression is testable without Servo.
fn parse_dom_links(json: &str) -> Result<Vec<String>> {
    let links: Vec<String> = serde_json::from_str(json)
        .map_err(|e| Error::Extraction(format!("dom links JSON parse: {e}")))?;
    Ok(links
        .into_iter()
        .filter(|link| link.starts_with("http"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_dom_links_keeps_commas_in_urls() {
        let json =
            r##"["https://example.com/a,b","https://example.com/c","javascript:void(0)","#frag"]"##;
        assert_eq!(
            parse_dom_links(json).unwrap(),
            vec!["https://example.com/a,b", "https://example.com/c"]
        );
    }

    #[test]
    fn parse_dom_links_rejects_malformed_json() {
        assert!(parse_dom_links("https://a.com,https://b.com").is_err());
    }
}
