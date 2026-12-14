# Known Issues

Issues are tracked externally. For the current list of known bugs, limitations, and
planned improvements, see [GitHub Issues](https://github.com/GnosticEchos/VibeEye/issues).

## Notable limitations

- **Authentication:** No built-in support for login forms or session-based auth.
  Only publicly accessible content is supported.
- **Batched imports:** SurQL imports execute in bounded transactional batches. If a
  later batch fails, earlier batches remain committed; imports are resumable/idempotent
  but not one all-or-nothing transaction.
- **Large text probes:** Text-family responses use a 60-second probe timeout and
  never fall back to Servo when the probe body is unavailable; this avoids storing
  Servo's `Unknown content type` error page in place of a large verbatim document.
- **Large chunk replacements:** Pages whose chunk payload exceeds the SurrealDB
  request limit are written to `chunk_stage` in bounded batches, then swapped in a
  small server-side transaction. Existing chunks remain available if staging or the
  swap fails.
- **Cargo audit:** `cargo audit` still reports five transitive advisories in
  `cookie`, `crypto-bigint`, `curve25519-dalek`, `libsqlite3-sys`, and `rsa`.
  Their patched versions are blocked by the current Servo 0.9.0 and SurrealDB
  4.0.0 dependency constraints; compatible lockfile updates are applied.
- **Servo alpha quality:** Servo 0.9.0 is pre-1.0. Some sites may render differently
  than Chromium. Mitigated with `libc::_exit(0)` to avoid SpiderMonkey segfault on
  process exit.
- **SPA edge cases:** Some client-side rendering patterns (Astro partial hydration,
  heavy WASM) may not settle fully. The SPA settle loop handles most cases.
- **Anti-bot blocking:** Challenge interstitials (Netlify "verifying your connection",
  Cloudflare "checking your browser") are detected by content signature and dropped —
  but **not solved**. Servo 0.9.0 renders the Cloudflare challenge widget, but its
  verification still does not pass. There is no interactive browser, and the HTTP probe
  and Servo keep separate cookie jars, so a challenge solved elsewhere does not authorize
  the crawler. Sites that hard-block (GitHub) yield 0 chunks; that is expected.
- **Memory:** A single Servo instance grows over long crawls (5–7 GB observed past
  2,300 pages). In-process restart is unsupported; under memory pressure VibeEye
  performs a bounded soft reset (drops the active WebView, clears HTTP cache and
  cookies) and continues. It is a mitigation, not a restart — size the machine for
  the crawl.
- **Document extraction:** Text-based PDFs and Office files only. There is no OCR, so
  scanned or image-only documents extract no text and are skipped.
- **Language policy:** Rejected languages are emitted as failed results, so they are
  counted in the crawl summary's `errors=`. A large error count on a localized site
  is the filter working, not a failure. Use `RUST_LOG=vibeeye_app=debug` for reasons.
- **CPU embeddings:** The fastembed backend is CPU-only; large crawls are
  embedding-bound.
