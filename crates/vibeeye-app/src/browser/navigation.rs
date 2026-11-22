//! Blocking navigation helpers that run on the Servo engine thread.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use servo::{Servo, WebView};
use tracing::{debug, trace, warn};

use crate::{Error, Result};

/// Spin the event loop until the webview reports `LoadStatus::Complete`.
pub fn wait_for_load(servo: &Servo, webview: &WebView) {
    let start = Instant::now();
    while webview.load_status() != servo::LoadStatus::Complete {
        if start.elapsed() > Duration::from_secs(15) {
            warn!("page load timed out after 15s");
            break;
        }
        servo.spin_event_loop();
        std::thread::yield_now();
    }
    debug!("page load complete");
}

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
        let mut guard = slot.lock().unwrap();
        *guard = Some(result.map(|v| match v {
            servo::JSValue::String(s) => s,
            other => format!("{other:?}"),
        }));
    });

    let start = Instant::now();
    while result_slot.lock().unwrap().is_none() {
        if start.elapsed() > timeout {
            return Err(crate::Error::Extraction(format!(
                "{context} timed out (JS callback never fired)"
            )));
        }
        servo.spin_event_loop();
        std::thread::yield_now();
    }

    let guard = result_slot.lock().unwrap();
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
    let script = r#"
        Array.from(document.querySelectorAll('a[href]'))
            .map(a => a.href)
            .filter(h => h && !h.startsWith('javascript:') && !h.startsWith('#'))
    "#;
    let result = eval_js_with_timeout(
        servo,
        webview,
        script,
        Duration::from_secs(5),
        "extract_dom_links",
    )?;

    // The result is a JS array serialized by SpiderMonkey.
    // In practice servo::JSValue::to_string() on arrays gives something like
    // "https://a.com,https://b.com" or "a,b" — handle both.
    let links: Vec<String> = result
        .trim_matches(['[', ']'])
        .split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty() && s.starts_with("http"))
        .collect();

    trace!(link_count = links.len(), "extracted dom links");
    Ok(links)
}
