# VibeEye Architectural Patterns

Distilled from the research corpus in `docs/RESEARCH/` (code-quality review, crawl
comparison, SurrealDB schema review, hybrid-search findings, Spider analyses, crawl
improvements). These are the patterns we commit to; the research documents explain
*why* each one exists.

---

## 1. Layering and crate boundaries

**Pattern: thin UIs over a shared core.**

- `vibeeye-core` — domain types and the single unified error type (`VibeError`). No logic.
- `vibeeye-app` — all capability logic, exactly once.
- `vibeeye-cli` / `vibeeye-mcp` — thin adapters; no duplicated tool definitions or business logic.

Rules:

- A capability is implemented once in `vibeeye-app` and consumed by both UIs.
- The `ToolRegistry` is the single source of truth for tool metadata; the CLI help-tree
  and MCP `tools/list` are both generated from it. The parity test must keep passing.
- Generated CLI suggestions (e.g. MCP `NeedsCli.suggested_cli`) are built from one
  shared command specification and validated with `Cli::try_parse_from` — never
  hand-assembled shell strings.

## 2. Truthful results — no silent data loss

**Pattern: success means everything committed; anything less is a structured partial.**

- Persistence and output errors are propagated, never logged-and-swallowed.
- A crawl returning `Ok` means every selected sink committed every result.
- Partial outcomes use an explicit structured result (`Partial { crawled, failed, message }`)
  and a nonzero CLI exit status.
- Per-URL failures are first-class records (fetch error, validation error, HTTP status,
  depth, backend), not just absent pages. Successful-page-only output hides the failure
  set and is not acceptable.
- Never truncate collections silently (e.g. the 500-chunk cap); process everything or
  fail loudly.
- Validate external responses before writing: embedding batch counts and dimensions are
  checked against the request before any persistence.

## 3. Never destroy data implicitly

**Pattern: destructive operations are explicit, confirmed, and scoped.**

- No automatic global deletion during normal operation (e.g. an embedding-dimension
  change must never `DELETE chunk` unscoped).
- Changing the embedding space requires an explicit, separately confirmed migration
  command.
- Destructive DB operations are CLI-only with confirmation; MCP must refuse them
  (return `NeedsCli`), matching the responsibility matrix in `ARCHITECTURE.md`.
- "Reset data" and "remove schema" are separate, explicitly named operations.
- Multi-step destructive or replacing operations (reset, chunk replacement, migrations)
  run in transactions or another recoverable boundary. A failed insert must not destroy
  the previous valid generation.

## 4. Database access discipline

**Pattern: every write is checked; identity is explicit; queries use record IDs.**

- Every multi-statement or write request ends in `response.check()?` (or
  `take_errors()`), via a shared write helper. `.await?` alone is insufficient —
  statement-level errors ride inside an `Ok(Response)`.
- Migrations, resets, and chunk replacement are transactional.
- Identity and uniqueness are declared in the schema:
  - page: unique `(url, group)`;
  - chunk: unique `(page, chunk_index)` (or `(page, chunk_index, model)` if multi-model);
  - relation retries have defined semantics (update metadata, return existing, or fail
    visibly) — never "error ignored".
- Queries carry `RecordId` (page IDs) end-to-end, never URLs as join keys. URL-keyed
  pipelines mix scores across groups and defeat the `(page, chunk_index)` index.
- Vector values are exposed as `vector_distance` (or a documented similarity formula);
  BM25 scores and distances are never silently combined.
- Reserved-looking identifiers (`` `group` ``, `` `key` ``, `` `value` ``) are quoted
  consistently in schema and queries.

## 5. Retrieval architecture

**Pattern: independent retrieval paths, fused by rank, with a common identity.**

- BM25 and vector search run as **independent** candidate producers; results are fused
  with page-level `search::rrf()` over page record IDs.
- Vector candidates are aggregated to pages (best chunk per page) before fusion, so one
  page's many chunks cannot crowd the fused list.
- After fusion, hydrate best chunks and expand adjacent context via
  `WHERE page = $page_id` — batched per unique page, never N+1 queries per result.
- The legacy BM25-gated cascade may remain as an optional mode only if benchmarks
  justify it.
- Exact cosine reranking over a bounded candidate set is the adaptive alternative to a
  highly selective HNSW walk; the threshold between exact and HNSW is benchmark-derived,
  not guessed.
- HNSW readiness (`INFO FOR INDEX`) is checked before reporting ingestion complete or
  running benchmarks.
- Fusion cannot compensate for ingestion gaps — crawl correctness is a prerequisite for
  retrieval work.

## 6. Crawl engine strategy

**Pattern: HTTP-first traversal, browser as selective rendering backend.**

- Spider (or an equivalent HTTP-first engine) owns traversal: sitemap recursion, BFS,
  retries, bounded real concurrency, conditional requests.
- Servo is retained for pages that genuinely need rendering (SPA fallback), plus the
  interactive single-page tools (`navigate`, `snapshot`, `extract`).
- The crawl engine sits behind a boundary trait (conceptually `CrawlDriver::stream_pages`)
  so engines are swappable and A/B benchmarkable. Spider types never leak outside the
  navigation adapter.
- Page streams are consumed incrementally — never collect a whole domain into memory
  before processing.
- VibeEye keeps ownership of: validation, extraction, `CrawlResult`, output sinks,
  chunking, embeddings, search. Engine output is always validated locally.

Pipeline shape:

```text
engine page stream
  → PageCapture conversion
  → PageValidator
  → extract_and_build
  → ordered CrawlOutput batching
  → optional embedding
```

## 7. Validation is parsing, not substring matching

**Pattern: semantics come from structured parsing of the actual directive.**

- Robots-meta decisions parse real `<meta name="robots" content="...">` elements and
  inspect only their `content`. Body text mentioning `noindex` (e.g. the SurrealQL
  keyword `WITH NOINDEX`) is irrelevant.
- Static-vs-rendered capture is compared by signal (link count, content size); an empty
  rendered root falls back to static HTML rather than trusting the browser blindly.
- Configuration is validated with typed enums and explicit errors. Fail-open fallbacks
  (unknown format → markdown, missing named config → defaults, unused options) are bugs,
  not conveniences.
- Documented defaults and actual defaults must match; `0` never means "unlimited" —
  use `Option`.

## 8. Output sinks are equivalent and ordered

**Pattern: one ordered writer; every sink represents the same crawl data.**

- Output uses a single ordered writer with a persistent counter or content/URL-derived
  unique filenames. Enumeration never restarts per batch; manifests are written once
  (or updated incrementally) after page writes succeed.
- Concurrent emit tasks never race the same filenames.
- All sinks carry equivalent data: if `CrawlResult` has a field (`local_storage`,
  `meta`), every sink either persists it or documents the omission. Stdout must not be
  the only complete representation.
- Export is a versioned, full-fidelity format (page IDs/links, vectors, metadata, group
  semantics), deterministic in order, keyset-paginated — and proven by a round-trip
  test: export → import into empty DB → verify counts → run BM25/KNN/hybrid queries.

## 9. Browser engine lifecycle

**Pattern: one engine, honest lifecycle, no fake concurrency.**

- The process-wide Servo singleton stays, but:
  - the engine loop blocks on commands (condition/waker-based) instead of busy-spinning;
  - health/restart thresholds are evaluated during long jobs (at checkpoints and after
    navigation failures), not only at session construction;
  - MCP sessions queue for the engine through an async mutex/queue instead of failing
    with "already in use".
- `concurrency` is either real (worker engines/processes) or removed as an option. A
  semaphore around a single `&mut` session is dishonest API surface.
- Timeouts are configurable end-to-end and engine commands are cancellable; no
  hard-coded inner timeouts that disagree with the outer one.
- Logging is scoped: no unbounded per-frame DEBUG output.

## 10. Shared page-capture mechanism

**Pattern: one capture function, policy in the callers.**

A single `capture_page(session, url, CaptureOptions)` owns redirect resolution,
navigation, HTTP-status capture, HTML capture, SPA settling, title/final-URL capture,
optional localStorage, and timeout/error conversion. Crawl, batch, and the single-page
tools keep their differing *policies* (validation, rate limiting, robots, link
discovery) but share the *mechanism*. Fixes to capture behavior land in exactly one
place.

Intentional policy differences between crawl and batch are written down; everything
else is treated as drift from duplication and consolidated.

## 11. Incremental crawling and metadata

**Pattern: jobs, URL observations, and relations are separate records; hashing is layered.**

- `crawl_job` — one record per invocation (config snapshot, timing, status, counts).
- `crawl_url` — current state per URL per job (requested/normalized/final URL, status,
  redirect chain, content hash, ETag/Last-Modified, backend, attempts, `index_status`,
  errors). Rejected URLs get full diagnostics without entering the searchable `page`
  table.
- `fetch_attempt` — optional attempt history for transient-failure forensics.
- `discovered` — kept for complete many-to-many link provenance; `crawl_url.referer`
  holds only the first/primary source.
- Skip logic is layered: conditional HTTP (ETag/If-Modified-Since) → raw SHA-256 →
  optional normalized-content hash. Skip identity includes the pipeline version
  (`content_hash + extractor_version + chunker_version + embedding_space`); an unchanged
  page is reprocessed when the pipeline changed.

## 12. Embedding spaces

**Pattern: one declared embedding space; multi-model is an explicit future design.**

- One active embedding model/dimension per database (or namespace); incompatible writes
  are rejected; changing it requires explicit migration.
- When multi-model support is truly needed, design around an `embedding_space` concept
  (model + dimensions + metric + tokenizer/chunker version + assigned groups) — not
  per-dimension tables. Same-dimension models are still incompatible spaces.
- Prefer fixed-length vector fields (`array<float, N>`) so the database itself rejects
  malformed vectors.

## 13. Testing philosophy

**Pattern: tests pin intended behavior before refactoring.**

- Regression tests for known failure modes come first (101-result directory output,
  failing sinks, short embedding responses, >500 chunks, cross-group dimensions,
  export/re-import round trip).
- Feature-combination compilation is CI-checked: no features, `surrealdb` alone,
  `embeddings` alone, Servo alone, all features.
- CI runs all suites, plus `cargo audit` and coverage; real-Servo smoke tests run in a
  controlled job (stubbed e2e tests don't count as engine coverage).
- CRAP/complexity reduction and cosmetic refactors happen only after tests define which
  behavior is intended. Do not refactor around current behavior.
- Benchmarks precede retrieval tuning: exact-name/conceptual/mixed recall, short-result
  rates, p50/p95 latency, index build time — measured on SurrealDB 4.0 with realistic
  dimensions and a ready index.

## 14. Feature gates

**Pattern: features compose independently.**

- `surrealdb` and `embeddings` must compile and test without Servo. Shared types
  (e.g. `CrawlResult`, `CrawlOutput`) live outside engine-gated modules.
- Feature-gated code must not change semantics of ungated paths (e.g. a
  SurrealDB-only build must still delete chunks on reset if chunks may exist).

---

## Priority order (standing rule)

1. **Correctness** — response checking, transactions, uniqueness, validators, error
   propagation, export fidelity.
2. **Observability** — per-URL error records, job metadata, index readiness, tracing.
3. **Retrieval quality** — page-ID pipeline, RRF prototype, measured bake-off.
4. **Engine strategy** — Spider integration behind the driver boundary, A/B benchmarked.
5. **Cosmetics** — CRAP reduction, renames, doc reconciliation — last, and only against
   pinned behavior.

The key principle: **retrieval quality starts with correct crawling and complete source
data.** No fusion strategy, index tuning, or engine swap compensates for silent loss
upstream.
