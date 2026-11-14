# VibeEye Foundation Plan

Consolidated remediation plan from the research corpus (`docs/RESEARCH/*`) and the
committed patterns (`docs/ARCHITECTURAL_PATTERNS.md`). Goal: make the crawl → persist
→ search pipeline *trustworthy* before any engine swap, retrieval redesign, or
refactoring.

**Standing rule:** regression tests pin intended behavior *before* the fix lands.
No cosmetic refactors until Phases 1–3 are green.

---

## Phase 0 — Test harness and CI groundwork

Prerequisite for everything else: the current green suite is misleading
(e2e tests stub Servo via `VIBEYE_TEST_STUB`; CI runs only the default app/core suite).

- [ ] **0.1** CI matrix: compile + test every supported feature combination —
      no features, `surrealdb` alone, `embeddings` alone, Servo alone, all features.
      (Currently `surrealdb,embeddings` without Servo fails to compile — see 1.1.)
- [ ] **0.2** Run CLI and MCP test suites in CI, not just app/core.
- [ ] **0.3** Add `cargo audit` to CI; triage the 16 known advisories for reachability.
- [ ] **0.4** Add coverage collection; regenerate the CRAP report with per-feature
      coverage before using it as a gate.
- [ ] **0.5** Controlled real-Servo smoke job (navigate + extract one static page),
      separate from the stubbed suites.

**Exit criteria:** all feature combos compile in CI; audit runs; coverage baseline exists.

---

## Phase 1 — Stop silent data loss (critical correctness)

### 1.1 Fix the feature-gate violation
- [ ] Move `CrawlResult` / `CrawlOutput` (and other shared types) out of the
      Servo-gated `crawl` module so `db/output.rs` compiles without Servo.
      (`vibeeye-app/src/lib.rs:6-16`, `db/output.rs:1-9`)
- [ ] Regression: `cargo test -p vibeeye-app -p vibeeye-core --features surrealdb,embeddings`
      compiles and passes.

### 1.2 Directory output overwrite
- [ ] Single ordered writer with a persistent counter (or URL/content-derived unique
      filenames); manifest written once after page writes succeed (or updated
      incrementally). (`crawl/output.rs:79-97`)
- [ ] Regression test: 101+ distinct results → every file exists, manifest lists all.

### 1.3 Truthful persistence
- [ ] Shared write helper: execute → `response.check()?` on every SurrealDB write path
      (migrations, metadata, `insert_discovered`, `insert_chunks`, chunk delete,
      page-meta updates, resets, HNSW index ops). (`db/ops.rs`, `db/client.rs`,
      `db/schema.rs`, `db/migrations/mod.rs`)
- [ ] Propagate background emit-task errors; embedding post-processing must not print
      an error and return `Ok(())`. (`crawl/mod.rs:146-165`, `db/output.rs:79-95`)
- [ ] Validate embedding response count/dimensions against the request before writing;
      never zip-truncate. (`db/output.rs:267-285`)
- [ ] Remove the silent 500-chunk truncation in `insert_chunks`; process everything.
      (`db/ops.rs:297-334`)
- [ ] Transactional chunk replacement (delete-old + insert-new atomic or recoverable).
- [ ] Regression tests: failing sink → crawl fails nonzero; short/mismatched embedding
      response → explicit error; >500 chunks per page → all persisted.

### 1.4 Robots-meta validator (proven false positive)
- [ ] Parse actual `<meta name="robots" content="...">` elements; inspect only
      `content`. (`crawl/validator.rs:83-91`)
- [ ] Regression tests: `index, follow` + body text `WITH NOINDEX` → allow; genuine
      `noindex`, `noindex, nofollow`, mixed tokens → correct decisions.

### 1.5 Unicode-safe search snippets
- [ ] Fix byte-offset slicing of UTF-8 content in snippet generation (char-boundary
      safe; lowercase offsets recomputed, not reused). (`db/ops.rs:31-49`)
- [ ] Regression test: non-ASCII content with matches near multibyte boundaries.

**Exit criteria:** a crawl that loses data fails loudly; the `WITH NOINDEX` pages
(SELECT reference, release notes) crawl successfully; all new regression tests pass.

---

## Phase 2 — Schema identity and safety

- [ ] **2.1** Unique chunk identity: `DEFINE INDEX ... UNIQUE` on `(page, chunk_index)`
      (single embedding space) — plus a dedupe migration for existing duplicates.
- [ ] **2.2** `DEFINE INDEX idx_discovered_group ON discovered FIELDS \`group\`;`
      (fixes `group_stats` TableScan).
- [ ] **2.3** Quote `` `group` ``, `` `key` ``, `` `value` `` consistently in schema
      and queries.
- [ ] **2.4** Define relation-retry semantics for `insert_discovered` (duplicate-edge
      statement error → defined behavior, tested).
- [ ] **2.5** Transactions for migrations, resets, chunk replacement.
- [ ] **2.6** Reset semantics: consistent across feature combos (chunk deletion must
      not be `embeddings`-gated); `reset` deletes data, separate explicit command
      removes schema; clear *all* relevant metadata including `hnsw_dimension`.
      (`db/client.rs:62-93`)
- [ ] **2.7** Persist `discovered` edges in real crawls (carry source/target/anchor
      into `SurrealOutput`; insert after page IDs are known). (`crawl/mod.rs:50-63`,
      `db/output.rs:49-76`)
- [ ] **2.8** Persist failure records: add `crawl_url` (and `crawl_job`) tables per the
      metadata model — rejected/failed URLs get full diagnostics without entering
      `page`. (Hybrid_search_findings §1–2)
- [ ] **2.9** HNSW readiness: after `ensure_hnsw_index`, poll
      `INFO FOR INDEX hnsw_chunk_embedding ON chunk` (bounded, with timeout) before
      reporting embedding complete; reconcile `db_metadata` drift (`hnsw_dimension`
      missing while index exists).

**Exit criteria:** multi-page crawl asserts relation counts/endpoints; duplicate-chunk
insert is impossible; failed URLs are queryable with error, status, depth, backend.

---

## Phase 3 — Export/import fidelity

- [ ] **3.1** Versioned export format: page IDs/links, `meta`, vectors, relation
      endpoints (project `in.url`/`out.url` explicitly), group semantics.
      (`db/export.rs:21-95`)
- [ ] **3.2** Honor `--group` in `import_surql` (or reject it explicitly — no
      silent divergence from directory imports). (`db/import.rs:19-33`)
- [ ] **3.3** Deterministic ordering + keyset pagination in exports.
- [ ] **3.4** Round-trip test: export pages/relations/chunks with non-zero vectors →
      import into empty DB → verify counts/metadata → run BM25, KNN, hybrid queries.

**Exit criteria:** export/import is a trustworthy backup mechanism.

---

## Phase 4 — Public contract correctness

- [ ] **4.0** Migrate vibeeye-mcp from rust-mcp-sdk 2.0 to official `rmcp`.
      Rationale (validated 2026-11-13): rust-mcp-sdk 2.0 hard-pins protocol
      2026-07-28 (no legacy `initialize` handshake; interim shim committed in
      f8e1bf8). rmcp implements 2026-07-28 with full 2025-xx compatibility and
      auto-negotiation. Also unlocks: Tasks (SEP-2663) for bounded crawl-as-task
      instead of blanket `needs_cli` refusal, elicitation for destructive-op
      confirmation, `#[tool_router]` macros replacing hand-rolled registry glue.
      Do 4.0 FIRST — 4.1–4.4 are rewrites on top of whichever SDK survives.
      Options considered (per rust-mcp-sdk v1→v2 migration guide):
      1. rmcp — dual-protocol, official, SEP-2663 tasks (RECOMMENDED).
      2. rust-mcp-sdk 1.x LTS (`release-1.x`, 2025-11-25) — low effort (revert
         f98b7f0-era API changes), but legacy-only protocol line, no tasks.
      3. Stay on 2.0 — REJECTED: the initialize shim alone is insufficient;
         2025-era clients omit the 2026-required per-request `_meta`, so
         tools/list and tools/call also fall through to CustomRequest. A full
         legacy dispatch shim is throwaway work.
- [ ] **4.1** MCP `call_crawl` suggestion built from a shared command spec, validated
      with `Cli::try_parse_from`; include `--surrealdb`, depth/page limits; escape
      quotes; don't suggest `--embed` without persistence. (`vibeeye-mcp/handler.rs:243-267`)
- [ ] **4.2** Fix DB tool descriptions (`export`/`import` are top-level, not `db ...`).
      (`vibeeye-mcp/tools.rs:81-107`)
- [ ] **4.3** MCP refuses destructive ops (`db_reset`, `db_reset_all` → `NeedsCli`),
      matching the architecture matrix.
- [ ] **4.4** MCP startup runs `bootstrap()` (migrations) like the CLI; `server.start()`
      errors propagate to exit code. (`vibeeye-mcp/main.rs:38-68`)
- [ ] **4.5** Config validation: unknown content format → error (typed enum); missing
      explicitly-named config file → error; `--embed` without SurrealDB → error;
      honor `BrowseInput.wait_until` or remove it.
- [ ] **4.6** Defaults match docs: `max_depth`/`max_pages` as `Option` (omitted =
      unlimited); TOML `max_depth`/`max_pages` profile fallbacks actually applied.
      (`vibeeye-cli/commands.rs:358-405`)
- [ ] **4.7** Help-tree schema: `takes_value` reflects real arg types, not
      `!is_positional()`. (`vibeeye-cli/help_tree.rs:440-458`)
- [ ] **4.8** Same-origin includes port; robots rules are per-origin when cross-origin
      crawling is enabled. (`crawl/links.rs:85-97`, `crawl/mod.rs:71-84`)

**Exit criteria:** every MCP-generated command parses; destructive MCP ops refuse;
config mistakes fail fast with clear errors.

---

## Phase 5 — Browser engine lifecycle

- [ ] **5.1** Replace busy-spin engine loop with blocking/condition-based command
      waiting; wire the waker flag. (`browser/engine.rs:239-251, 425-435`)
- [ ] **5.2** Evaluate restart thresholds during long jobs (checkpoints + after
      navigation failures), not only at session construction. (`browser/mod.rs:63-102`)
- [ ] **5.3** MCP serializes engine access via async queue/mutex instead of
      "already in use" errors.
- [ ] **5.4** `concurrency`: make it real (worker design) or remove the option and
      document sequential crawling. No fake semaphore.
- [ ] **5.5** Configurable navigation timeout end-to-end; cancellable engine commands;
      remove the hard-coded 15s inner timeout. (`browser/engine.rs:328-339`)
- [ ] **5.6** Eliminate the duplicate Reqwest redirect-prefetch (or make it the fetch
      for static pages — see Phase 6). (`tools/common.rs:19-35`)
- [ ] **5.7** Scope logging: suppress per-frame `new frame ready` DEBUG.
      (`browser/engine.rs:438-460`)
- [ ] **5.8** Consolidate the three capture paths (`crawl::do_fetch`,
      `batch::do_fetch`, `navigate_and_capture`) into one `capture_page(session, url,
      CaptureOptions)`; policy stays in callers. Document intentional crawl-vs-batch
      policy differences.
      - **Command surface decision (2026-11-13):** keep `snapshot` + `extract` as the
        two fidelity tiers (raw rendered DOM + localStorage vs cleaned content);
        **fold `navigate` into `snapshot`** — its only unique value (final URL after
        redirects) is already in `PageCapture`. After consolidation, both commands
        are ~10-line policy wrappers over `capture_page`.

**Exit criteria:** idle MCP server consumes ~0 CPU; long crawls restart an unhealthy
engine; one capture implementation.

---

- [ ] **5.9** Fix inaccurate `http_status` capture: soft-404 pages (real HTTP 404,
      "Page not found" title) are recorded as 200 in crawl_url (observed on
      book.servo.org 2026-11-13). Determine whether Reqwest prefetch or the Servo
      load event misreports; validator title-check currently masks the bad data.
      Regression test: 404 page records http_status=404 AND fails validation.

## Phase 6 — Crawl coverage and engine strategy

- [ ] **6.1** Static fallback for empty rendered roots: compare static vs rendered
      link/content signals; use static HTML when Servo renders an empty root.
- [ ] **6.2** Recursive sitemap-index parsing (nested sitemaps queued, not just
      urlset entries).
- [ ] **6.3** Remove hard-coded `MAX_DISCOVERED_URLS = 5000`; `Option` semantics.
- [ ] **6.4** `CrawlDriver` boundary trait (`stream_pages`); implement existing
      Servo driver + Spider HTTP driver prototype behind it. Spider types never leak
      outside the adapter.
- [ ] **6.5** A/B benchmark on surrealdb.com (root + `/docs` seed): canonical URL
      coverage, error classifications, recursive sitemap discovery, depth-1+
      discovery, elapsed/RSS/CPU, fallback counts, extraction quality.
      Acceptance: beats the 1,692 shared-URL baseline, no new output/DB failures.
- [ ] **6.6** Choose default engine split from evidence (crawl/batch → Spider
      HTTP-first + Servo fallback; navigate/snapshot/extract → Servo).
- [ ] **6.7** Layered incremental crawling: conditional HTTP (ETag/Last-Modified) →
      raw SHA-256 → optional normalized hash; skip identity includes pipeline version.
- [ ] **6.8** Deferred (opt-in, post-benchmark): extra link elements
      (`<link>/<area>/<iframe>/meta-refresh`), SSG manifest discovery, URL
      normalization options.

**Exit criteria:** coverage gap vs Spider closes; engine choice is benchmark-backed.

---

- [ ] **6.9** Huge-page handling: web-scraping.dev/huge-page (~50MB DOM) fails with
      `extract_html timed out (JS callback never fired)` after ~21s (observed
      2026-11-13). Servo's JS-callback HTML serialization doesn't scale to huge
      DOMs. Options: size-proportional eval timeout, chunked DOM serialization,
      or static-HTML fallback when rendered extraction stalls (pairs with 6.1).

## Phase 7 — Retrieval quality

- [ ] **7.1** Carry page `RecordId` through the whole hybrid pipeline (BM25 → KNN
      `page IN $page_ids` → expansion `page = $page_id`); batch expansion per unique
      page (no N+1). (`db/ops.rs:446-535`)
- [ ] **7.2** Rename vector `score` → `vector_distance` (or documented similarity).
- [ ] **7.3** Adaptive exact-cosine vs HNSW rerank behind a strategy boundary
      (`VectorStrategy::{Hnsw, ExactCandidates, Adaptive}`); threshold benchmark-derived.
- [ ] **7.4** Page-level RRF prototype: independent BM25 + vector lists →
      `search::rrf()` over page IDs → best chunks + adjacent context. Keep cascade as
      optional mode.
- [ ] **7.5** Retrieval bake-off: exact-name/conceptual/mixed recall, short-result
      rates, p50/p95, on a ready index with realistic dimensions.
- [ ] **7.6** Tracing around embedding, BM25, vector retrieval, fusion, expansion,
      index readiness.

**Exit criteria:** hybrid mode is true independent retrieval + fusion, benchmarked
against the cascade; the RRF query set from Hybrid_search_findings reproduces its
expected rankings.

---

## Phase 8 — Only now: cosmetics

- [ ] CRAP/complexity reduction against pinned behavior (`batch_command`,
      `crawl::run`, `embed_batch` first).
- [ ] Consolidate `error_result` / `emit_results` / format parsing / output
      construction / DB setup between crawl and batch.
- [ ] Error taxonomy cleanup (stop collapsing into `InvalidInput(String)`).
- [ ] Doc reconciliation: Servo version badges, "single code path" scope, defaults.
- [ ] Evaluate SurrealKit for schema sync/static checks/rollouts.
      **ADOPTED 2026-11-14** (surrealkit 1.0.0-rc.1): `database/schema/*.surql`
      is now the declarative source of truth; prod DB baselined
      (`rollout baseline`, 66 managed objects, zero-step plan confirms parity).
      Future schema changes: edit schema files → `rollout plan` → review
      manifest → `rollout start/complete`. App-side `bootstrap()` migrations
      remain the runtime path for embedded/test databases (mem://). Known
      upstream issue: `sync` shadow-simulation fails on `TYPE any` field
      redefinition (rc.1); use `rollout`/`apply` instead.
      Next: compound record IDs as the first real rollout.
- [ ] Evaluate `embedding_space` design only when multi-model is a real requirement.

---

## Tracking

| Phase | Theme | Blocks |
|---|---|---|
| 0 | CI/test groundwork | everything |
| 1 | Silent data loss | 2, 3, 6, 7 |
| 2 | Schema identity/safety | 3, 7 |
| 3 | Export fidelity | — (backup trust) |
| 4 | Public contracts | MCP users |
| 5 | Engine lifecycle | 6 |
| 6 | Coverage/engine strategy | 7 (RRF can't fix ingestion) |
| 7 | Retrieval quality | — |
| 8 | Cosmetics | — |

Each phase lands with its regression tests first, per `docs/ARCHITECTURAL_PATTERNS.md`
§13. Phases 1–4 are pure correctness — no behavior redesign, no new dependencies.
