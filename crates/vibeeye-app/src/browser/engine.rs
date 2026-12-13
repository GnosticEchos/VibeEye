use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

/// Global guard: once Servo initialisation fails we skip trying again.
/// Protected by a mutex so parallel tests only attempt init once.
static SERVO_POSSIBLE: Mutex<bool> = Mutex::new(true);

use servo::{RenderingContext, SoftwareRenderingContext};
use servo::{Servo, ServoBuilder, WebView, WebViewBuilder};
use tokio::sync::oneshot;
use tracing::{debug, error, info, trace, warn};
use url::Url;

use super::delegate::{EventLoopWakerImpl, HeadlessWebViewDelegate};
use super::prefs;
use crate::{Error, Result};
use vibeeye_core::Viewport;

/// Commands sent from the async `BrowserSession` to the dedicated Servo thread.
pub(crate) enum EngineCommand {
    Navigate {
        url: String,
        /// Page-load timeout; sites with never-ending trackers must not hang.
        load_timeout: Duration,
        respond: oneshot::Sender<Result<String>>,
    },
    GetHtml {
        respond: oneshot::Sender<Result<String>>,
    },
    GetText {
        respond: oneshot::Sender<Result<String>>,
    },
    EvalJs {
        script: String,
        respond: oneshot::Sender<Result<String>>,
    },
    GetDomLinks {
        respond: oneshot::Sender<Result<Vec<String>>>,
    },
    Reset {
        respond: oneshot::Sender<Result<()>>,
    },
    Shutdown,
}

/// Headless browser engine backed by Servo.
///
/// Owns a dedicated thread that houses the `Servo` instance and its
/// `SoftwareRenderingContext`. All interaction happens through async
/// methods that bridge to the thread via channels.
pub struct ServoEngine {
    cmd_tx: mpsc::Sender<EngineCommand>,
    thread: Option<thread::JoinHandle<()>>,
}

impl ServoEngine {
    /// Start a new headless Servo engine with the given viewport size.
    pub fn new(viewport: Viewport) -> Result<Self> {
        let mut possible = SERVO_POSSIBLE.lock().unwrap();
        if !*possible {
            return Err(Error::Browser(
                "Servo previously failed to initialise".to_string(),
            ));
        }

        let (cmd_tx, cmd_rx) = mpsc::channel::<EngineCommand>();
        let (ready_tx, ready_rx) = mpsc::channel::<std::result::Result<(), String>>();

        // SpiderMonkey requires large stack for thread-local storage.
        // Servo's script thread uses 8MB; we use 16MB for safety margin.
        let thread = thread::Builder::new()
            .name("servo-engine".to_string())
            .stack_size(16 * 1024 * 1024) // 16 MB
            .spawn(move || {
                if let Err(e) = run_engine(viewport, cmd_rx, ready_tx) {
                    error!(error = %e, "Servo engine thread failed");
                }
            })
            .map_err(|e| Error::Browser(format!("failed to spawn engine thread: {e}")))?;

        await_ready(ready_rx, &mut possible).map(|()| ServoEngine {
            cmd_tx,
            thread: Some(thread),
        })
    }

    /// Navigate to `url`, wait for load to complete, and return the final URL.
    pub async fn navigate(&self, url: &str) -> Result<String> {
        self.navigate_with_timeout(url, Duration::from_secs(15))
            .await
    }

    /// Navigate with an explicit page-load timeout.
    pub async fn navigate_with_timeout(&self, url: &str, load_timeout: Duration) -> Result<String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::Navigate {
                url: url.to_string(),
                load_timeout,
                respond: tx,
            })
            .map_err(|e| Error::Browser(format!("send navigate: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv navigate: {e}")))?
    }

    /// Get the current page's raw HTML.
    pub async fn get_html(&self) -> Result<String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::GetHtml { respond: tx })
            .map_err(|e| Error::Browser(format!("send get_html: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv get_html: {e}")))?
    }

    /// Get the current page's visible text.
    pub async fn get_text(&self) -> Result<String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::GetText { respond: tx })
            .map_err(|e| Error::Browser(format!("send get_text: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv get_text: {e}")))?
    }

    /// Evaluate arbitrary JavaScript in the current page context.
    pub async fn eval_js(&self, script: &str) -> Result<String> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::EvalJs {
                script: script.to_string(),
                respond: tx,
            })
            .map_err(|e| Error::Browser(format!("send eval_js: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv eval_js: {e}")))?
    }

    /// Get all link URLs from the live DOM after JavaScript execution.
    pub async fn get_dom_links(&self) -> Result<Vec<String>> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::GetDomLinks { respond: tx })
            .map_err(|e| Error::Browser(format!("send get_dom_links: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv get_dom_links: {e}")))?
    }

    pub async fn reset(&self) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.cmd_tx
            .send(EngineCommand::Reset { respond: tx })
            .map_err(|e| Error::Browser(format!("send reset: {e}")))?;
        rx.await
            .map_err(|e| Error::Browser(format!("recv reset: {e}")))?
    }

    /// Gracefully shut down the engine thread and wait for it to finish.
    pub fn shutdown(&mut self) {
        let _ = self.cmd_tx.send(EngineCommand::Shutdown);
        if let Some(thread) = self.thread.take() {
            // Poll with a 10 s timeout in case Servo's C++ threads deadlock.
            let start = std::time::Instant::now();
            while !thread.is_finished() {
                if start.elapsed() > Duration::from_secs(10) {
                    warn!("Servo engine shutdown timed out (thread still running)");
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = thread.join();
            debug!("Servo engine shutdown complete");
        }
    }
}

impl Drop for ServoEngine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Block until the engine thread signals it is ready or times out.
fn await_ready(
    ready_rx: mpsc::Receiver<std::result::Result<(), String>>,
    possible: &mut bool,
) -> Result<()> {
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            *possible = false;
            Err(Error::Browser(format!("engine init failed: {e}")))
        }
        Err(_) => {
            *possible = false;
            Err(Error::Browser(
                "engine init timed out (no Mesa / display available?)".to_string(),
            ))
        }
    }
}

/// Runs on the dedicated "servo-engine" thread.
fn run_engine(
    viewport: Viewport,
    cmd_rx: mpsc::Receiver<EngineCommand>,
    ready: mpsc::Sender<std::result::Result<(), String>>,
) -> Result<()> {
    let size = dpi::PhysicalSize {
        width: viewport.width,
        height: viewport.height,
    };

    let rendering_context: Rc<dyn RenderingContext> = Rc::new(
        SoftwareRenderingContext::new(size)
            .map_err(|e| Error::Browser(format!("SoftwareRenderingContext: {e:?}")))?,
    );

    rendering_context
        .make_current()
        .map_err(|e| Error::Browser(format!("make_current: {e:?}")))?;

    let devtools_enabled = std::env::var("VIBEYE_DEVTOOLS").is_ok();
    let preferences = prefs::build_preferences(devtools_enabled);

    // Servo defaults config_dir to None, which resolves to the process CWD —
    // IndexedDB/CacheStorage ("bottles/") would land in whatever directory the
    // user runs vibe-eye from. Point it at the VibeEye data dir instead;
    // temporary_storage keeps it disposable across runs (no stale site state).
    // Override the location with VIBEYE_SERVO_DATA_DIR.
    let servo_data_dir = std::env::var_os("VIBEYE_SERVO_DATA_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            dirs::data_dir()
                .unwrap_or_else(std::env::temp_dir)
                .join("vibe-eye")
                .join("servo")
        });
    let opts = servo::Opts {
        config_dir: Some(servo_data_dir),
        temporary_storage: true,
        ..Default::default()
    };

    // Servo's networking stack uses rustls for HTTPS.  rustls 0.23+
    // requires an explicit process-level CryptoProvider installation.
    // We use `ring` and ignore the error if already installed.
    let _ = rustls::crypto::ring::default_provider().install_default();

    let user_event_triggered = Arc::new(AtomicBool::new(false));
    let waker = Box::new(EventLoopWakerImpl(user_event_triggered.clone()));

    let servo = ServoBuilder::default()
        .opts(opts)
        .preferences(preferences)
        .event_loop_waker(waker)
        .build();

    info!("Servo engine initialized");

    if ready.send(Ok(())).is_err() {
        return Err(Error::Browser("parent dropped before ready".to_string()));
    }

    let mut active_webview: Option<WebView> = None;
    let mut navigations: u64 = 0;

    loop {
        user_event_triggered.store(false, Ordering::Relaxed);
        servo.spin_event_loop();

        while let Ok(cmd) = cmd_rx.try_recv() {
            if !handle_command(
                &servo,
                cmd,
                &mut active_webview,
                &rendering_context,
                &mut navigations,
            ) {
                return Ok(());
            }
        }

        // Idle: block until a command arrives or Servo's waker signals pending
        // work. The 50 ms cap bounds waker-to-spin latency; an idle engine no
        // longer busy-spins a core.
        match cmd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(cmd) => {
                if !handle_command(
                    &servo,
                    cmd,
                    &mut active_webview,
                    &rendering_context,
                    &mut navigations,
                ) {
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
        }
    }
}

/// Dispatch a single engine command.
/// Returns `true` to keep the loop running, `false` if the engine should shut down.
fn handle_command(
    servo: &Servo,
    cmd: EngineCommand,
    active_webview: &mut Option<WebView>,
    rendering_context: &Rc<dyn RenderingContext>,
    navigations: &mut u64,
) -> bool {
    match cmd {
        EngineCommand::Navigate {
            url,
            load_timeout,
            respond,
        } => {
            let result = navigate_cmd(
                servo,
                rendering_context.clone(),
                active_webview,
                &url,
                load_timeout,
                navigations,
            );
            let _ = respond.send(result);
            true
        }
        EngineCommand::GetHtml { respond } => {
            let result = get_html_cmd(servo, active_webview);
            let _ = respond.send(result);
            true
        }
        EngineCommand::GetText { respond } => {
            let result = get_text_cmd(servo, active_webview);
            let _ = respond.send(result);
            true
        }
        EngineCommand::EvalJs { script, respond } => {
            let result = eval_js_cmd(servo, active_webview, &script);
            let _ = respond.send(result);
            true
        }
        EngineCommand::GetDomLinks { respond } => {
            let result = get_dom_links_cmd(servo, active_webview);
            let _ = respond.send(result);
            true
        }
        EngineCommand::Reset { respond } => {
            drop(active_webview.take());
            servo.network_manager().clear_cache();
            servo.site_data_manager().clear_cookies(None);
            for _ in 0..50 {
                servo.spin_event_loop();
                std::thread::yield_now();
            }
            let _ = respond.send(Ok(()));
            true
        }
        EngineCommand::Shutdown => {
            debug!("Servo engine received shutdown");
            drop(active_webview.take());
            // Give Servo time to tear down internal C++ threads
            // (ResourceManager, FetchThread, SpiderMonkey, …).
            for _ in 0..200 {
                servo.spin_event_loop();
                std::thread::sleep(Duration::from_millis(10));
            }
            false
        }
    }
}

fn navigate_cmd(
    servo: &Servo,
    rendering_context: Rc<dyn RenderingContext>,
    active_webview: &mut Option<WebView>,
    url: &str,
    load_timeout: Duration,
    navigations: &mut u64,
) -> Result<String> {
    let parsed = Url::parse(url).map_err(|e| Error::Navigation(format!("invalid URL: {e}")))?;

    // Drop the old webview first so Servo reclaims DOM/JS/render resources;
    // without this, long crawls leak gigabytes and get OOM-killed.
    if let Some(old) = active_webview.take() {
        drop(old);
        for _ in 0..10 {
            servo.spin_event_loop();
            std::thread::yield_now();
        }
    }

    let delegate = Rc::new(HeadlessWebViewDelegate);

    let webview = WebViewBuilder::new(servo, rendering_context.clone())
        .url(parsed.clone())
        .delegate(delegate)
        .build();

    // Wait for load to complete, capped by the caller's timeout so sites
    // with never-ending ads / trackers / analytics don't hang forever.
    let start = std::time::Instant::now();
    let timeout = load_timeout;
    while webview.load_status() != servo::LoadStatus::Complete {
        if start.elapsed() > timeout {
            warn!(%url, "page load timed out, proceeding with partial content");
            break;
        }
        servo.spin_event_loop();
        std::thread::yield_now();
    }

    // Extra spins let the script thread finish stylesheet/render-blocking
    // bookkeeping before JS touches the DOM (avoids decrement_*_count asserts).
    for _ in 0..20 {
        servo.spin_event_loop();
        std::thread::yield_now();
    }

    let final_url = webview
        .url()
        .map(|u| u.to_string())
        .unwrap_or_else(|| url.to_string());

    *active_webview = Some(webview);

    // Every 250 navigations, drop HTTP cache + cookies to bound long-crawl memory.
    *navigations += 1;
    if (*navigations).is_multiple_of(250) {
        servo.network_manager().clear_cache();
        servo.site_data_manager().clear_cookies(None);
        debug!(
            navigations = *navigations,
            "cleared network cache and cookies"
        );
    }

    Ok(final_url)
}

fn get_html_cmd(servo: &Servo, active_webview: &Option<WebView>) -> Result<String> {
    let webview = active_webview
        .as_ref()
        .ok_or_else(|| Error::Browser("no active webview".to_string()))?;

    let result = crate::browser::navigation::extract_html(servo, webview)?;
    Ok(result)
}

fn get_text_cmd(servo: &Servo, active_webview: &Option<WebView>) -> Result<String> {
    let webview = active_webview
        .as_ref()
        .ok_or_else(|| Error::Browser("no active webview".to_string()))?;

    let result = crate::browser::navigation::extract_text(servo, webview)?;
    Ok(result)
}

fn eval_js_cmd(servo: &Servo, active_webview: &Option<WebView>, script: &str) -> Result<String> {
    let webview = active_webview
        .as_ref()
        .ok_or_else(|| Error::Browser("no active webview".to_string()))?;

    let js_result = crate::browser::navigation::eval_js_with_timeout(
        servo,
        webview,
        script,
        std::time::Duration::from_secs(5),
        "eval_js_cmd",
    )?;

    trace!(
        script_len = script.len(),
        result_len = js_result.len(),
        "eval_js done"
    );
    Ok(js_result)
}

fn get_dom_links_cmd(servo: &Servo, active_webview: &Option<WebView>) -> Result<Vec<String>> {
    let webview = active_webview
        .as_ref()
        .ok_or_else(|| Error::Browser("no active webview".to_string()))?;
    crate::browser::navigation::extract_dom_links(servo, webview)
}
