# Servo Engine & Experimental Feature Optimization Guide

> **Status (2026-12-14):** reference guide, audited against Servo 0.8.0; the
> project now pins Servo 0.9.0. Adopted since the audit: `load_web_resource`
> subresource filtering, console-message diagnostics, headless preferences, and
> periodic cache/cookie clearing. Still open: pre-page-load script injection
> (`UserContentManager`/`UserScript`) and a condvar-based waker — see
> `docs/BACKLOG.md`.
>
> **Audit Date**: 2026-11-19  
> **Sources**: Crawled Servo Book corpus in SurrealDB (`group = 'book_servo_org'`, 65 pages / 489 chunks queried via `vibe-eye db hybrid` & `vibe-eye db vector`) cross-referenced with the `servo 0.8.0` and `servo-config 0.8.0` crate sources.

---

## 1. Current VibeEye Servo Integration Baseline

In `Cargo.toml:30` and `crates/vibeeye-app/src/browser/engine.rs`, VibeEye currently embeds `servo 0.8.0` as follows:
* **Cargo features**: `servo = { version = "0.8.0", features = ["subtlecrypto", "brotli-compression-stream"] }` (which also pulls in default features `["bundled", "clipboard", "js_jit", "multiprocess"]`).
* **`Preferences` (`engine.rs:217-227`)**: Uses `..Preferences::default()`, overriding only `network_http_proxy_uri`, `network_https_proxy_uri`, `devtools_server_enabled`, and `devtools_server_listen_address`.
* **`HeadlessWebViewDelegate` (`engine.rs:469-487`)**: Implements only `notify_url_changed`, `notify_load_status_changed`, `notify_new_frame_ready`, and `notify_crashed` as debug/warn log lines.
* **Lifecycle (`engine.rs:345-358`)**: Drops the previous `WebView` before building a new `WebView` per navigation on a single process-wide `Servo` instance and `SoftwareRenderingContext`.

---

## 2. Evaluation of Experimental Web Platform Features (`servo::Preferences`)

From `https://book.servo.org/design-documentation/experimental-features.html` and `servo-config-0.8.0/prefs.rs`, Servo has partial or complete implementations of modern Web APIs that are disabled by default (`false` in `Preferences::const_default()`).

### Why Experimental Preferences Matter for Headless SPA Crawling
When a modern React / Vike / Mantine / Astro / Next.js / Lit page loads in Servo, its client bundle executes hydration (`hydrateRoot`). If a component calls `new IntersectionObserver(...)`, `shadowRoot.adoptedStyleSheets = ...`, `element.animate(...)`, `window.visualViewport`, or `document.fonts.ready` and the API is disabled (`undefined`), JavaScript throws an uncaught `ReferenceError` or `TypeError`. In React 18/19, an uncaught error during hydration without a root `ErrorBoundary` unmounts the entire component tree and wipes the server-rendered `<div id="root"></div>` empty.

### A. Experimental Preferences Recommended to ENABLE (`true`)

| Feature | `Preferences` Field (`servo 0.8.0`) | Default | Impact on Crawling & Content Extraction |
| :--- | :--- | :---: | :--- |
| **IntersectionObserver API** | `dom_intersection_observer_enabled` | `false` | **Critical.** Used across almost all modern docs sites and SPAs for lazy-loading sections, code blocks, and TOC scroll-spy. Prevents `ReferenceError: IntersectionObserver is not defined` during hydration. |
| **Adopted Stylesheets** | `dom_adoptedstylesheet_enabled` | `false` | **Critical for Web Components.** Required by Lit, Shoelace, FAST, and Starlight search/UI components (`Document.adoptedStyleSheets` / `ShadowRoot.adoptedStyleSheets`). Prevents custom elements from failing in `connectedCallback`. |
| **CSS Font Loading API** | `dom_fontface_enabled` | `false` | Exposes `document.fonts` and `FontFace`. Prevents hangs or exceptions on sites that await `document.fonts.ready` before revealing content. |
| **VisualViewport API** | `dom_visual_viewport_enabled` | `false` | Exposes `window.visualViewport`. Required by UI frameworks such as **Mantine** (used by `surrealdb.com`), Radix UI, and Floating UI during layout measurement. |
| **Web Animations API** | `dom_web_animations_enabled` | `false` | Exposes `Element.prototype.animate()` and `getAnimations()`. Required by Framer Motion, Motion One, and Mantine transitions (`MotionLayer` on `surrealdb.com`). |
| **CSS Container Queries** | `layout_css_container_queries_enabled` | `false` | Enables `@container` queries in Stylo (`layout.css.container-queries.enabled`), increasingly standard in modern documentation layouts. |
| **CSS Multicol & Variable Fonts** | `layout_css_columns_enabled`, `layout_css_font_variations_enabled` | `false` | Standard flags in Servo's `--enable-experimental-web-platform-features` preset; improves layout calculation fidelity. |
| **MathML Core** | `mathml_core_enabled` | `false` | Enables native `<math>` DOM and layout support on technical/scientific documentation sites. |
| **IndexedDB & Storage Manager** | `dom_indexeddb_enabled`, `dom_storage_manager_api_enabled` | `false` | Prevents client-side search indexes and storage wrappers (Dexie, localForage) from throwing when probing `window.indexedDB` or `navigator.storage`. |
| **Permissions & Sanitizer APIs** | `dom_permissions_enabled`, `dom_sanitizer_enabled` | `false` | Safe DOM APIs included in Servo's experimental preset that satisfy feature-detection checks. |
| **Async HTML Tokenizer & Module Preload** | `dom_servoparser_async_html_tokenizer_enabled`, `dom_allow_preloading_module_descendants` | `false` | Offloads HTML tokenization and preloads ES module import graphs (`<link rel="modulepreload">`), helping bundle-heavy SPAs settle within `settle_ms`. |

### B. Preferences That Must Be Explicitly DISABLED (`false`) in Headless Mode

| Feature | `Preferences` Field (`servo 0.8.0`) | Default | Reason to Keep or Force `false` |
| :--- | :--- | :---: | :--- |
| **WebXR** | `dom_webxr_enabled`, `dom_webxr_glwindow_enabled`, `dom_webxr_openxr_enabled` | **`true`** | **Currently `true` by default in `Preferences::const_default()`!** Force to `false` in headless mode so XR subsystems are never exposed to page scripts. |
| **Gamepad API** | `dom_gamepad_enabled` | **`true`** | **Currently `true` by default!** Force to `false` in headless mode. |
| **WebGL2 & WebGPU** | `dom_webgl2_enabled`, `dom_webgpu_enabled` | `false` | Keep `false` (and keep `webgl`/`webgpu` Cargo features off). With `SoftwareRenderingContext`, returning `null` from `canvas.getContext('webgl')` is spec-compliant and avoids painter/surfman panics. |
| **ServiceWorker** | `dom_serviceworker_enabled` | `false` | Keep `false`. Many sites (including `surrealdb.com`) call `navigator.serviceWorker.register('/sw.js')`; keeping ServiceWorkers disabled prevents background workers from outliving `WebView` teardown or serving stale cached responses. |
| **WebRTC, Bluetooth, Geolocation, Notifications, WakeLock, Async Clipboard** | `dom_webrtc_enabled`, `dom_bluetooth_enabled`, `dom_geolocation_enabled`, `dom_notification_enabled`, `dom_wakelock_enabled`, `dom_async_clipboard_enabled` | `false` | Keep `false`. Hardware/permission APIs add attack surface and D-Bus/OS calls with no benefit to text/DOM extraction. |

---

## 3. High-Impact Servo Embedder APIs to Adopt

### 3.1 Network Subresource Filtering (`WebViewDelegate::load_web_resource`)
* **API**: `WebViewDelegate::load_web_resource(&self, _webview: WebView, load: WebResourceLoad)` (`servo-0.8.0/webview_delegate.rs:1060-1067`).
* **Current Gap**: VibeEye does not override `load_web_resource`, so Servo fetches every image (`.png`, `.jpg`, `.webp`, `.gif`), web font (`.woff2`, `.ttf`), media stream (`.mp4`, `.webm`), and third-party analytics script (`googletagmanager.com`, `google-analytics.com`, `analytics.twitter.com`, `t.co`, `posthog`, `sentry`) on every crawled page. Worse, `WebView::load_status()` waits for subresources before transitioning to `LoadStatus::Complete`, causing 15-second timeouts on marketing pages (`surrealdb.com/careers`, `surrealdb.com/events`).
* **How to Utilize**:
  * Inspect `load.request().destination` (`content_security_policy::Destination`) and `load.request().url`.
  * Cancel non-content destinations (`Destination::Image`, `Destination::Font`, `Destination::Audio`, `Destination::Video`, `Destination::Track`) and known analytics/tracker hosts via:
    ```rust
    let response = WebResourceResponse::new(load.request().url.clone());
    load.intercept(response).cancel();
    ```
  * **Benefit**: Eliminates wasted bandwidth and image/font decoding CPU, reduces memory churn in `ImageCache` and `FontCache`, and prevents third-party tracker hangs from delaying `LoadStatus::Complete`.

### 3.2 Pre-Page-Load Script Injection (`UserContentManager` & `UserScript`)
* **API**: `UserContentManager::new(&servo)`, `ucm.add_script(Rc::new(UserScript::from(...)))`, and `WebViewBuilder::user_content_manager(ucm)` (`servo-0.8.0/user_content_manager.rs:17-69`).
* **Current Gap**: `WebView::evaluate_javascript` only executes *after* `LoadStatus::Complete`, when page scripts have already run.
* **How to Utilize**:
  * Register a shared `Rc<UserContentManager>` on `WebViewBuilder` with a lightweight pre-execution `UserScript` that:
    1. Stubs blocking browser dialogs/calls (`window.print = () => {};`).
    2. Captures a pre-hydration snapshot of non-empty SSR containers (`#root`, `#app`, `main`) on `DOMContentLoaded` so that if a client-side SPA error unmounts the root container, the SSR DOM is preserved in-memory.

### 3.3 Page Console & Uncaught Error Diagnostics (`WebViewDelegate::show_console_message`)
* **API**: `WebViewDelegate::show_console_message(&self, _webview: WebView, level: ConsoleLogLevel, message: String)` (`servo-0.8.0/webview_delegate.rs:1072-1074`).
* **How to Utilize**:
  * Route `ConsoleLogLevel::Error` and `ConsoleLogLevel::Warn` to `tracing::debug!(?level, %message, "webview console")` inside `HeadlessWebViewDelegate`.
  * **Benefit**: When running `vibe-eye -v extract <url>`, any JavaScript exception thrown during SPA hydration is immediately visible in debug logs.

### 3.4 Long-Crawl Memory Reclamation (`NetworkManager` & `SiteDataManager`)
* **APIs**:
  * `servo.network_manager().clear_cache()` (`servo-0.8.0/network_manager.rs:81-84`)
  * `servo.site_data_manager().clear_cookies(None)` and `servo.site_data_manager().clear_site_data(&sites, StorageType::all())` (`servo-0.8.0/site_data_manager.rs:210-253`)
  * `webview.clear_session_history()` (`servo-0.8.0/webview.rs:1026-1030`)
* **Current Gap**: Dropping `WebView` between pages reclaims that pipeline's DOM and JS heap, but `Servo`'s `ResourceThreads` (in-memory HTTP cache of up to `network_http_cache_size: 5000` responses) and `StorageThreads` (cookies, `localStorage`, and `sessionStorage` across origins) persist for the lifetime of the process. On 80,000+ page crawls (`pi_dev`), this accumulates hundreds of megabytes of cached responses and origin storage.
* **How to Utilize**:
  * Add an `EngineCommand::ClearCaches` (or trigger automatically in `navigate_cmd` every 250 navigations) that invokes `servo.network_manager().clear_cache()` and clears `SiteDataManager` storage.

---

## 4. Headless Performance, Event-Loop & Memory Tuning

From `https://book.servo.org/design-documentation/canvas.html`, `design-documentation/accessibility/webview-internals.html`, and `servo-config-0.8.0/prefs.rs`:

1. **`Preferences` Tuning for Headless Text/DOM Extraction (`engine.rs:217`)**:
   * `session_history_max_length: 1` (default `20` — prevents back/forward cache retention of inactive pipelines).
   * `editing_caret_blink_time: 0` (default `600` ms — disables the continuous caret blink timer).
   * `gfx_text_antialiasing_enabled: false` and `gfx_subpixel_text_antialiasing_enabled: false` (default `true` — skips glyph antialiasing raster work since VibeEye extracts DOM text rather than presenting pixels).
   * `thread_pool_canvas_workers: 0` (default `3` — uses single-threaded `vello_cpu` and avoids spawning a 2D canvas worker threadpool).
   * `dom_allow_scripts_to_close_windows: false` (default `false`).

2. **Cargo Feature Slimming (`Cargo.toml:30`)**:
   * In `servo 0.8.0`, `default = ["bundled", "clipboard", "js_jit", "multiprocess"]`.
   * Changing `Cargo.toml:30` to:
     ```toml
     servo = { version = "0.8.0", default-features = false, features = ["bundled", "js_jit", "devtools", "subtlecrypto", "brotli-compression-stream"] }
     ```
     retains `"devtools"` (required by `--devtools` / `devtools_server_enabled`) while eliminating the `clipboard` feature (`arboard` X11/Wayland clipboard integration) and `multiprocess` feature (`gaol` OS sandboxing and multiprocess fork/IPC code that is unused in single-process headless mode).

---

## 5. Next-Generation Capabilities Documented in the Servo Book

### 5.1 Semantic Accessibility Tree Snapshots (`AccessKit` Integration)
* **Servo Book Reference**: `https://book.servo.org/design-documentation/accessibility/for-embedders.html` & `tree.html`.
* **Mechanism**:
  * Setting `preferences.accessibility_enabled = true` and calling `webview.set_accessibility_active(true)` causes Servo's layout engine (`layout::AccessibilityTree`) to emit structured `accesskit::TreeUpdate` graphs via `WebViewDelegate::notify_accessibility_tree_update`.
* **Opportunity for VibeEye**:
  * Provides a native semantic tree of roles (`Heading`, `Main`, `Article`, `Navigation`, `Link`, `Code`, `Button`), names, and hierarchy directly from Servo's layout tree (including Shadow DOM content).
  * Can power a compact, low-token `vibe-eye snapshot --a11y` / MCP `browser_a11y_snapshot` mode purpose-built for LLM agent browsing.

### 5.2 Built-in Readiness-Synchronized Screenshots (`WebView::take_screenshot`)
* **Servo API**: `WebView::take_screenshot(rect: Option<WebViewRect>, callback: impl FnOnce(Result<RgbaImage, ScreenshotCaptureError>) + 'static)` (`servo-0.8.0/webview.rs:760-768`).
* **Mechanism**: Waits for all frames to fire `load`, all render-blocking stylesheets and web fonts to complete, and all pending frames to render into `SoftwareRenderingContext`, returning an `image::RgbaImage`.
* **Opportunity for VibeEye**: Enables a `vibe-eye screenshot <url> -o out.png` CLI/MCP tool with zero external headless browser dependencies.

---

## 6. Recommended `Preferences` Configuration Snippet for `engine.rs`

```rust
let preferences = Preferences {
    // Networking & DevTools
    network_http_proxy_uri: String::new(),
    network_https_proxy_uri: String::new(),
    devtools_server_enabled: devtools_enabled,
    devtools_server_listen_address: if devtools_enabled {
        "127.0.0.1:0".to_string()
    } else {
        String::new()
    },

    // Safe Experimental Web Platform APIs for SPA & Docs Hydration
    dom_intersection_observer_enabled: true,
    dom_adoptedstylesheet_enabled: true,
    dom_fontface_enabled: true,
    dom_visual_viewport_enabled: true,
    dom_web_animations_enabled: true,
    dom_indexeddb_enabled: true,
    dom_storage_manager_api_enabled: true,
    dom_permissions_enabled: true,
    dom_sanitizer_enabled: true,
    dom_servoparser_async_html_tokenizer_enabled: true,
    dom_allow_preloading_module_descendants: true,
    layout_css_container_queries_enabled: true,
    layout_css_columns_enabled: true,
    layout_css_font_variations_enabled: true,
    mathml_core_enabled: true,

    // Explicitly Disable Headed / Hardware / Persistent Worker Subsystems
    dom_webxr_enabled: false,
    dom_webxr_glwindow_enabled: false,
    dom_webxr_openxr_enabled: false,
    dom_gamepad_enabled: false,
    dom_serviceworker_enabled: false,
    dom_webgl2_enabled: false,
    dom_webgpu_enabled: false,

    // Headless CPU & Memory Tuning
    session_history_max_length: 1,
    editing_caret_blink_time: 0,
    gfx_text_antialiasing_enabled: false,
    gfx_subpixel_text_antialiasing_enabled: false,
    thread_pool_canvas_workers: 0,

    ..Preferences::default()
};
```
