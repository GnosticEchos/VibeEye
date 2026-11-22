//! Servo `Preferences` construction for headless crawling.
//!
//! Two layers:
//! - Always-on headless resource tuning (disable hardware/UX APIs that add
//!   attack surface or OS calls with no benefit to text/DOM extraction).
//! - Opt-in experimental Web Platform features (partial Servo implementations
//!   that modern SPA frameworks feature-detect). Toggle with
//!   `VIBEYE_EXPERIMENTAL_PREFS=0` to isolate site-specific Servo bugs without
//!   recompiling.

use servo::Preferences;

/// Experimental Web Platform flags default ON; set `VIBEYE_EXPERIMENTAL_PREFS`
/// to `0`/`false`/`off` to disable.
fn experimental_enabled() -> bool {
    match std::env::var("VIBEYE_EXPERIMENTAL_PREFS") {
        Ok(v) => !matches!(v.to_lowercase().as_str(), "0" | "false" | "off" | "no"),
        Err(_) => true,
    }
}

/// Build headless preferences. `devtools_enabled` starts the DevTools server
/// on an ephemeral port (the `--devtools` CLI flag).
pub(crate) fn build_preferences(devtools_enabled: bool) -> Preferences {
    let mut prefs = Preferences {
        network_http_proxy_uri: String::new(),
        network_https_proxy_uri: String::new(),
        devtools_server_enabled: devtools_enabled,
        devtools_server_listen_address: if devtools_enabled {
            "127.0.0.1:0".to_string()
        } else {
            String::new()
        },
        // Headless resource tuning: no XR/gamepad hardware probing, no
        // service workers, minimal session history, no caret blink or text
        // antialiasing work, no canvas worker threadpool.
        dom_webxr_enabled: false,
        dom_gamepad_enabled: false,
        dom_serviceworker_enabled: false,
        session_history_max_length: 1,
        editing_caret_blink_time: 0,
        gfx_text_antialiasing_enabled: false,
        thread_pool_canvas_workers: 0,
        ..Preferences::default()
    };

    if experimental_enabled() {
        // Modern SPA frameworks feature-detect these; enabling them lets
        // lazy-loading, web components, and animation-driven UIs hydrate.
        prefs.dom_intersection_observer_enabled = true;
        prefs.dom_adoptedstylesheet_enabled = true;
        prefs.dom_fontface_enabled = true;
        prefs.dom_visual_viewport_enabled = true;
        prefs.dom_web_animations_enabled = true;
        prefs.layout_css_container_queries_enabled = true;
        prefs.mathml_core_enabled = true;
        prefs.dom_indexeddb_enabled = true;
    }

    prefs
}
