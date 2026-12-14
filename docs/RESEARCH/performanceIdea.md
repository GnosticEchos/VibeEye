# Performance ideas

## Status

Two high-ROI changes are implemented:

1. **Embedding provider reuse** — `SurrealOutput` owns a shared lazy
   `OnceCell<Arc<EmbeddingProvider>>`. The provider/model is initialized once and
   reused across emitted batches and cloned outputs instead of being recreated for
   every 50-result batch.
2. **Locale-path prefiltering** — a shared language-code table in
   `crates/vibeeye-app/src/language_codes.rs` is used by both the language policy
   and audit normalization. Known locale segments in the first three path
   segments are rejected before the HTTP probe in the BFS path, before sitemap or
   discovered-link queueing, and before extraction in the spider path. Header/body
   language checks remain for pages without a recognized locale path.
3. **Phase timing metrics** — embedding batches log preparation, dimension-probe,
   embedding, and DB-write durations. BFS pages log probe, capture, and extraction
   durations; crawl completion aggregates rate-limit wait time.

The remaining recommendations below are not implemented.

## Current bottlenecks

1. **Fetching is still sequential.**
   - `crawl::run` processes one queue item at a time.
   - `BrowserSession` uses one process-wide Servo engine and a FIFO queue.
   - The `concurrency` config is not a fetch concurrency setting.
   - `requests_per_second` is per host, but the sequential loop prevents cross-host
     parallelism.

2. **Embedding remains expensive after provider reuse.**
   - The provider/model is now reused, but CPU inference still dominates large
     pages. The 9.7M-character SurrealDB page produced 16,884 chunks and took
     roughly 13 minutes to embed.
   - `embed_concurrency` should be tuned against available CPU cores.
   - A GPU or external embedding endpoint may be preferable for large corpora.
   - Embedding results could be cached by content hash and model/pipeline version.

3. **Some URLs are still probed before later filtering.**
   - Locale paths are now filtered before the probe when recognized.
   - Pages without a recognized locale segment still require the probe to inspect
     `Content-Language` and `<html lang>`.
   - Explicit URL exclusion rules remain queue-time and pre-fetch for sitemap and
     discovered links.

4. **HTTP and Servo can still duplicate work.**
   - The probe fetches metadata/body, then Servo may fetch/render again.
   - Static/SSR pages could use the probe body directly; Servo should be reserved
     for pages that need JavaScript or have an empty shell.

5. **Embedding and persistence remain coupled to crawl emission.**
   - Output batches still wait on embedding and DB work.
   - A bounded background embedding queue or two-phase crawl-then-embed workflow
     could keep fetching moving, but this is intentionally deferred.

## Remaining high-ROI changes

### 1. Benchmark with the new phase metrics

The crawler now records:

```text
rate_limit_ms
probe_ms
capture_ms
extract_ms
prepare_ms
probe_dimension_ms
embed_ms
write_ms
```

Use the completed Tauri and SurrealDB logs as baselines before changing capture or
embedding configuration.

### 2. Prefer static-first capture

Use the HTTP probe body for pages that are already complete HTML/SSR content. Only
invoke Servo when:

- the page looks like an SPA shell;
- the rendered root is empty;
- links/content are missing;
- JavaScript interaction is required.

The existing spider engine may be useful for static documentation sites. This needs
an A/B comparison because false negatives can lose JavaScript-rendered content.

### 3. Add real fetch parallelism

Use a worker pool with:

- one shared queue;
- per-host token buckets;
- a global concurrency cap;
- separate limits for HTTP probe and Servo rendering.

Because Servo is currently a process-wide singleton, the safest initial design is
multiple worker processes or a carefully managed engine pool—not simply spawning
more async tasks.

### 4. Decouple embedding from crawling

Run crawl/output persistence first, then process embeddings asynchronously or in a
second command. This requires durable pending-work state, retry/backoff,
backpressure, and clear job status.

### 5. Batch persistence

`upsert_crawl_urls` still emits multiple SQL statements per result, including
attempt history. Bulk attempt inserts and fewer per-page transactions could reduce
DB overhead. The staged chunk-replacement path already provides a model for
bounded writes with preserved previous generations.

### 6. Add caches and canonicalization

Potential follow-ups:

- cache embeddings by content hash, model, dimensions, and pipeline version;
- collapse `.md`/rendered-page twins when they represent the same document;
- avoid re-chunking unchanged content;
- retain only useful attempt-history rows with a prune policy.

## Recommended order

1. Benchmark the implemented provider reuse, locale-path filtering, and phase metrics.
2. Tune embedding configuration from measured baselines.
3. Implement static-first/spider routing if capture timings justify it.
4. Add content/embedding caches and duplicate canonicalization.
5. Revisit per-host parallelism, embedding decoupling, and batched DB writes only if
   measurements show they are worth the added complexity.

Do not raise global concurrency or remove rate limiting blindly; the current Servo
singleton and politeness constraints make those changes risky without per-host
controls.
