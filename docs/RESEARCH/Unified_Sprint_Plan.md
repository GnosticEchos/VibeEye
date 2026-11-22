# Unified Implementation Roadmap: Sprints for Codebase Health, SurrealDB Performance & Servo 0.8.0 Optimizations

> **Updated**: 2026-11-21 (Validated against live SurrealDB `EXPLAIN` plans, `servo 0.8.0` crate sources, and reviewer validation report)  
> **Source Documents**:
> - [`docs/RESEARCH/Dry_Violations.md`](./Dry_Violations.md) — DRY violations (`DRY-1`..`DRY-9`), Modularity/CQRS ceiling breaches (6 files), SurrealDB optimizations (`S-1`..`S-10`), and correctness/performance bugs (`BUG-1`..`BUG-8`).
> - [`docs/RESEARCH/Servo_Optimizations.md`](./Servo_Optimizations.md) — Servo 0.8.0 experimental `Preferences` flags, `WebViewDelegate` network/console hooks, `UserContentManager` pre-hydration protection, cache/memory reclamation, and AccessKit/screenshot capabilities.
>
> **Core Constraints (Enforced in Every Sprint)**:
> 1. **Modularity Rule**: Every `.rs` source file MUST remain strictly `< 500` lines.
> 2. **CQRS Architecture**: Separate state-mutating database commands from read/search queries.
> 3. **DRY Principle**: Single source of truth for schema definitions, query builders, domain conversions, and engine dispatch.

---

## Validated Sprint Execution Order

```mermaid
flowchart TD
    S1["Sprint 1: High-Impact SurrealDB & Correctness Quick Wins (S-1.1..1.5, S-5, S-6, S-8, S-10, BUG-3, BUG-4, BUG-6)"]
    S2["Sprint 2: Markdown Newline Preservation, Micro-Chunk Filtering & Pipeline Version Bump (BUG-8)"]
    S3["Sprint 3: Layer-2 Incremental Crawl Redesign, Single HTTP Probe & Group Re-Crawl (BUG-2, BUG-5, BUG-7)"]
    S4["Sprint 4: Servo 0.8.0 Diagnostics, Opt-in Experimental Prefs, Subresource Filtering & Smart SPA Settle (Modularity engine.rs, Servo Sec 2-4, BUG-1, DRY-1, DRY-7)"]
    S5["Sprint 5: Database CQRS Split, Bulk Binding, Keyset Export & Schema Unification (Modularity db/ops.rs + db/output.rs, DRY-2, DRY-8, DRY-9, S-2, S-3, S-4, S-7, S-9)"]
    S6["Sprint 6: Crawl & CLI/MCP Modularity Completion (< 500 Lines) (Modularity crawl/mod.rs + commands.rs + help_tree.rs, DRY-3, DRY-4, DRY-5, DRY-6)"]

    S1 --> S2
    S2 --> S3
    S3 --> S4
    S4 --> S5
    S5 --> S6
```

### Why This Validated Ordering?
1. **Sprint 1 delivers immediate, low-risk performance & correctness quick wins (~1 day)**:
   - Replacing `FROM chunk WHERE id IN $ids` with `FROM $ids` in `expand_chunks` eliminates a 697,506-row `TableScan` on **every hybrid search** (`1,058 ms` $\rightarrow$ `40 ms`).
   - Switching `get_page_freshness`, `touch_page`, and `update_page_meta` to `FROM ONLY $id` / `UPDATE $id` eliminates full `page` table scans on incremental crawls.
   - Dropping redundant `` `group` = $group `` when `page IN $page_ids` is present (`S-8`) eliminates 657k-row bitmap scans on `idx_chunk_group`.
2. **Sprint 2 fixes `BUG-8` (newline stripping in `remove_nav_and_analytics_noise` + micro-chunk filtering) together with a `pipeline_version` bump** *before* Layer-2 skipping is turned on in Sprint 3. If Layer 2 were enabled without bumping `pipeline_version`, Layer 2 would preserve the legacy flattened single-line Markdown (`0` newlines across `2,122` `surrealdb_com` pages and `0` `heading_path`s across `38,532` chunks) forever.
3. **Sprint 3 redesigns Layer-2 incremental crawl (`BUG-5`, `BUG-7`) and eliminates the duplicate HTTP probe (`BUG-2`)**, hashing the deterministic **extracted Markdown (`result.content`)** for post-extraction skip (and optional `raw_html_hash` for pre-Servo static skip), then re-crawls `book_servo_org` and `surrealdb_com` to populate clean multi-line Markdown and `heading_path`s.
4. **Sprint 4 lands Servo 0.8.0 observability (`show_console_message`) and gates experimental `Preferences` / subresource filtering / smart `BUG-1` SPA settle**, ensuring static/SSR pages do not pay a 667 ms settle penalty while client-rendered SPAs hydrate cleanly.
5. **Sprints 5 & 6 perform the structural CQRS / `< 500`-line file splits and DRY consolidations** once behavior and data quality are locked in.

---

## Sprint 1: High-Impact SurrealDB & Correctness Quick Wins

**Objective**: Eliminate the 697k-chunk table scan in `expand_chunks`, switch point lookups to direct compound `RecordId` fetches (`ONLY $id`), remove redundant bitmap index scans in hybrid search, and fix isolated correctness bugs (`BUG-3`, `BUG-4`, `BUG-6`, `S-6`).

**References**:
- [`Dry_Violations.md` §3 S-1 (1–5), S-5, S-6, S-8, S-10](./Dry_Violations.md#s-1-missing-primary-key-lookups--prefix-range-scans-after-removing-secondary-indexes-in-009_compound_idssurql-critical)
- [`Dry_Violations.md` §4 BUG-3, BUG-4, BUG-6](./Dry_Violations.md#bug-3-unstructured-println-in-library-output-sink-dboutputrs269-medium)

### Step-by-Step Instructions

1. **Eliminate `WHERE id IN $ids` Table Scans in `expand_chunks` & `first_chunk_text` (`crates/vibeeye-app/src/db/ops.rs:803-831, 943-986`) — Fixes `S-1.5` & `S-5` (`1,058 ms` $\rightarrow$ `40 ms`)**:
   - In `expand_chunks` (`ops.rs:963-966`), change:
     ```surql
     SELECT page.url AS page_url, chunk_index, chunk_text FROM chunk WHERE id IN $ids
     ```
     to:
     ```surql
     SELECT page.url AS page_url, chunk_index, chunk_text FROM $ids
     ```
     (Live `EXPLAIN` confirms `FROM chunk WHERE id IN $ids` does a `TableScan` across all 697,506 chunks, whereas `FROM $ids` uses SurrealDB's `Values` direct-key operator).
   - Furthermore, key `expand_chunks` and `first_chunk_text` by `page_id: &RecordId` (`page:[group, url]`, which both `PageHit.id` and `vector_chunk_query` / `exact_cosine_chunks` already carry even when `group` is `None`) so both single-group and cross-group searches construct exact `chunk_id(&page_id, i)` keys and query `FROM $ids` / `FROM ONLY $id` with zero `WHERE page.url IN $urls` table scans.
   - *(Note: If opening `.surql` snippets in an editor with `surreal-language-server`, `FROM $ids` / `FROM ONLY $id` emits an informational `SELECT target could not be resolved statically` warning unless `$ids` is typed in-buffer; at runtime in SurrealDB 3.0.4 it resolves directly to the bound `Vec<RecordId>`.)*
2. **Eliminate `WHERE id IN $ids` Table Scan in `resolve_page_urls` (`crates/vibeeye-app/src/db/ops.rs:331-356`) — Fixes `S-1.5`**:
   - Extract `(group, url)` directly from the compound `RecordId` `page:[group, url]` in Rust (or query `SELECT group, url FROM $ids` instead of `FROM page WHERE id IN $ids`).
3. **Direct Compound `RecordId` Point Lookups & Updates (`crates/vibeeye-app/src/db/ops.rs:245-312`) — Fixes `S-1 (1–3)`**:
   - `get_page_freshness` (`ops.rs:275-298`): Change `FROM page WHERE group = $group AND url = $url` to `SELECT etag, last_modified, content_hash, pipeline_version FROM ONLY $id` binding `("id", super::ids::page_id(group, url))`.
   - `touch_page` (`ops.rs:301-312`): Change to `UPDATE $id SET crawled_at = time::now()` binding `("id", super::ids::page_id(group, url))`.
   - `update_page_meta` (`ops.rs:245-259`): Change to `UPDATE $id SET meta = $meta` binding `("id", super::ids::page_id(group, url))`.
4. **Compound `RecordId` Prefix Ranges for `group_stats` & Batched `reset_group` — Fixes `S-1 (4)` & `S-10`**:
   - In `group_stats` (`ops.rs:451-490`):
     - `SELECT count() FROM page:[$group]..=[$group, ..] GROUP ALL` (`CountScan`, `41 ms`).
     - `SELECT count() FROM chunk:[page:[$group], 0]..=[page:[$group, ..], ..] GROUP ALL`.
   - In `reset_group` (`crates/vibeeye-app/src/db/client.rs:68-96`):
     - **Keep the 5,000-row batch loop** from commit `2f49e8b` (to avoid large-transaction failures on 81k-page groups), but scope the batch selector to the compound key range instead of `WHERE group = $group`:
       - `DELETE (SELECT VALUE id FROM chunk:[page:[$group], 0]..=[page:[$group, ..], ..] LIMIT 5000)`
       - `DELETE (SELECT VALUE id FROM page:[$group]..=[$group, ..] LIMIT 5000)`
       - `DELETE (SELECT VALUE id FROM crawl_url:[$group]..=[$group, ..] LIMIT 5000)`
   - *(Note: Do **not** re-add `idx_page_group` on `page`; live `EXPLAIN` confirms `FullTextScan` on `idx_content` always applies a stream `Filter(group = $group)` and never intersects with a secondary index on `group`.)*
5. **Drop Redundant `` `group` = $group `` When `page IN $page_ids` Is Present (`crates/vibeeye-app/src/db/ops.rs:1054-1060, 1090-1096`) — Fixes `S-8`**:
   - In `vector_chunk_query` and `exact_cosine_chunks`, only push ``"`group` = $group"`` when `page_ids.is_none()`. When `page_ids.is_some()`, every `RecordId` in `$page_ids` (`page:[group, url]`) is already scoped to `group`, avoiding a 657k-row `BitmapIndexScan(idx_chunk_group)`.
6. **Preserve `heading_path` in `rrf_search` (`crates/vibeeye-app/src/db/ops.rs:767-831`) — Fixes `S-6`**:
   - Extract `heading_path` (`Vec<String>`) from `v["heading_path"]` in `best_per_page` instead of hardcoding `heading_path: vec![]`, and select `chunk_text, heading_path` in `first_chunk_text`.
7. **Fix `BUG-3`, `BUG-4`, and `BUG-6`**:
   - **`BUG-3` (`crates/vibeeye-app/src/db/output.rs:269`)**: Replace `println!("Chunks inserted: {}", count);` with `tracing::info!(chunks_inserted = count, "chunks inserted");`.
   - **`BUG-4` (`Cargo.toml:62`, `crates/vibeeye-app/Cargo.toml:49`, `crates/vibeeye-app/src/browser/mod.rs:34, 351-353`)**: Unify `dirs = "7.0"` (`dirs = { workspace = true }`) and remove the dead `TOTAL_RESTARTS` counter.
   - **`BUG-6` (`crates/vibeeye-app/src/crawl/mod.rs:477-480`)**: Query `output.freshness(&meta.final_url).await` (falling back to `output.freshness(url)` if different) so redirected URLs hit their canonical `page:[group, final_url]` freshness record.

### Verification Criteria
- `vibe-eye db hybrid "experimental features" -g book_servo_org` latency drops by ~1,000 ms (confirming `FROM $ids` in `expand_chunks`).
- `cargo test --workspace` passes.

---

## Sprint 2: Markdown Newline Preservation, Micro-Chunk Filtering & Pipeline Version Bump

**Objective**: Fix `remove_nav_and_analytics_noise` so extracted Markdown retains `\n` newlines, headings, code blocks, and tables (`BUG-8`), filter/merge degenerate trailing punctuation micro-chunks (`":"`, `"; "`, `".{ }."`), and bump `pipeline_version` so subsequent crawls replace legacy flattened pages.

**References**:
- [`Dry_Violations.md` §4 BUG-8](./Dry_Violations.md#bug-8-remove_nav_and_analytics_noise-strips-all-newlines-from-extracted-markdown-destroying-formatting-and-breaking-chunkedrs-heading_path-critical--found-via-cli-dogfooding)

### Step-by-Step Instructions

1. **Preserve Line Breaks in `remove_nav_and_analytics_noise` (`crates/vibeeye-app/src/extraction/mod.rs:84-119`) — Fixes `BUG-8`**:
   - Replace line 118 (`cleaned.split_whitespace().collect::<Vec<_>>().join(" ")`) with line-preserving cleanup:
     - Trim trailing horizontal whitespace (`' '`, `'\t'`) per line while preserving `\n`.
     - Collapse runs of 3+ consecutive newlines (`\n{3,}`) to `\n\n`.
   - Keep full whitespace collapsing (`split_whitespace().join(" ")`) exclusively in `strip_html` (`ContentFormat::Text`).
2. **Filter/Merge Punctuation Micro-Chunks in `Chunker::chunk` (`crates/vibeeye-app/src/chunk/mod.rs:48-81`) — Fixes `BUG-8` Collateral**:
   - After `chunkedrs::chunk(content)...markdown().split()`, merge or drop degenerate micro-chunks (e.g. fragments with `content.trim().len() < 20` or zero alphanumeric characters) and re-enumerate `chunk_index` (`0..N`).
3. **Bump `pipeline_version` (`crates/vibeeye-app/src/db/output.rs`)**:
   - Bump the pipeline version prefix (e.g. from `"vibeeye:0.1.0"` to `"vibeeye:0.2.0"`) so that `pipeline_version` changes from `"vibeeye:0.1.0:embeddinggemma-2"` to `"vibeeye:0.2.0:embeddinggemma-2"`.
   - This guarantees that when Layer-2 incremental crawl skipping is enabled in Sprint 3, existing flattened pages in SurrealDB (`0` newlines, `heading_path: []`) will be recognized as stale and re-extracted/re-chunked.

### Verification Criteria
- Running `./target/release/vibe-eye extract https://book.servo.org/design-documentation/experimental-features.html -f markdown` outputs multi-line Markdown with `#` headings at the start of lines and intact Markdown tables.
- Unit test in `chunk/mod.rs` confirms extracted Markdown produces populated `heading_path` vectors and zero punctuation-only micro-chunks.

---

## Sprint 3: Layer-2 Incremental Crawl Redesign, Single HTTP Probe & Group Re-Crawl

**Objective**: Redesign Layer-2 content-hash deduplication so comparable artifacts are hashed (deterministic extracted Markdown for post-extraction DB/embedding skip, and optional raw static HTML hash for pre-Servo skip), eliminate the double HTTP `GET` probe per page (`BUG-2`), wire freshness into `spider_driver` (`BUG-7`), and re-crawl `book_servo_org` and `surrealdb_com`.

**References**:
- [`Dry_Violations.md` §4 BUG-2, BUG-5, BUG-7](./Dry_Violations.md#bug-2-double-http-get-probe-on-every-crawled-page-crawlmodrs477--toolscommonrs144-high)

### Step-by-Step Instructions

1. **Single HTTP Probe & Shared `reqwest::Client` — Fixes `BUG-2`**:
   - Create a process-wide `OnceLock<reqwest::Client>` shared by `resolve_url_metadata` (`tools/common.rs:48`), `robots.rs:24`, and `sitemap.rs:10`.
   - Pass the pre-fetched `Option<UrlMetadata>` from `crawl_one_page` (`crawl/mod.rs:477`) into `capture_page` (`tools/common.rs:135`) so `capture_page` never executes `resolve_url_metadata(url)` a second time.
2. **Deterministic Layer-2 `content_hash` over Extracted Content — Fixes `BUG-5` & `BUG-7`**:
   - **Why**: Currently `tools/common.rs:223` computes `content_hash(&html)` on the Servo-rendered DOM (`outerHTML`), which varies across page loads and never matches the pre-Servo static HTTP body.
   - **Post-Extraction Layer-2 Guard**:
     - Compute `result.content_hash = Some(content_hash(&result.content))` on the extracted Markdown/text (in both `crawl::run` and `spider_driver::run`).
     - Inside `SurrealOutput::emit_pages_batch` (and `emit_results`), compare each page's `(result.content_hash, current_pipeline_version)` against stored `(fresh.content_hash, fresh.pipeline_version)` from `get_page_freshness(&group, &result.url)`.
     - When both match (even on the 66.6% of `surrealdb_com` pages that lack `ETag` and `Last-Modified`), mark the page unchanged: call `touch_page(&group, &result.url)` only, and **skip `insert_pages_batch`, skip `replace_chunks_for_page`, and skip `embed_and_index`**.
   - **Optional Pre-Servo Static HTML Short-Circuit**:
     - If `meta.static_html` is present and `!needs_render(static_html)`, extract Markdown directly from `static_html` (or compare against a dedicated `raw_html_hash` field) to short-circuit before launching Servo when static content is unchanged.
3. **Re-Crawl `book_servo_org` and `surrealdb_com`**:
   - Re-run the crawl on `book_servo_org` and `surrealdb_com` so all pages are re-extracted with multi-line Markdown, populated `heading_path`s, and the bumped `pipeline_version`.
   - Re-run a second immediate crawl on both groups to verify that Layer 1 (`ETag`/`Last-Modified`) + Layer 2 (`content_hash + pipeline_version`) skip 100% of unchanged pages with `0` chunks re-embedded.

### Verification Criteria
- In SurrealDB, `SELECT count(string::contains(content, '\n')) FROM page:[$group]..=[$group, ..] GROUP ALL` equals total pages, and chunks have non-empty `heading_path`s.
- Second consecutive crawl on `surrealdb.com/docs` performs `0` embedding requests on unchanged pages lacking `ETag`/`Last-Modified`.

---

## Sprint 4: Servo 0.8.0 Diagnostics, Opt-in Experimental Prefs, Subresource Filtering & Smart SPA Settle

**Objective**: Modularize `browser/engine.rs` (currently 495 lines) so new Servo hooks fit cleanly under 500 lines, wire `show_console_message` to measure JS hydration errors, add opt-in experimental Web Platform `Preferences` and `load_web_resource` subresource filtering, retain `"devtools"` when slimming Cargo features, and fix `BUG-1` (`settle_and_get_html`) without penalizing static/SSR pages.

**References**:
- [`Servo_Optimizations.md` §§2–4, §6](./Servo_Optimizations.md#2-evaluation-of-experimental-web-platform-features-servopreferences)
- [`Dry_Violations.md` §1 Modularity (`browser/engine.rs`), §2 DRY-1, DRY-7, §4 BUG-1](./Dry_Violations.md#bug-1-spa-settle-loop-is-bypassed-on-almost-all-pages-toolscommonrs185-188-high)

### Step-by-Step Instructions

1. **Split `crates/vibeeye-app/src/browser/engine.rs` (495 lines $\rightarrow$ 3 files, each `< 400` lines)**:
   - `browser/engine.rs`: Core Servo event loop and `EngineCommand` dispatcher.
   - `browser/delegate.rs`: `HeadlessWebViewDelegate` and `EventLoopWakerImpl`.
   - `browser/prefs.rs`: `Preferences` builder (`build_preferences(devtools_enabled, experimental_prefs)`).
2. **Add `WebViewDelegate::show_console_message` Diagnostics First ([`Servo_Optimizations.md` §3.3](./Servo_Optimizations.md#33-page-console--uncaught-error-diagnostics-webviewdelegateshow_console_message))**:
   - Implement `show_console_message` in `HeadlessWebViewDelegate` routing `ConsoleLogLevel::Error` and `Warn` to `tracing::debug!(?level, %message, "webview console")` so hydration exceptions can be observed and measured with `vibe-eye -v extract <url>`.
3. **Opt-In Experimental Web Platform `Preferences` & Headless Tuning (`browser/prefs.rs`)**:
   - Always apply safe headless resource tuning (`dom_webxr_enabled: false`, `dom_gamepad_enabled: false`, `dom_serviceworker_enabled: false`, `session_history_max_length: 1`, `editing_caret_blink_time: 0`, `gfx_text_antialiasing_enabled: false`, `thread_pool_canvas_workers: 0`).
   - Place the experimental SPA DOM/layout flags (`dom_intersection_observer_enabled`, `dom_adoptedstylesheet_enabled`, `dom_fontface_enabled`, `dom_visual_viewport_enabled`, `dom_web_animations_enabled`, `layout_css_container_queries_enabled`, `mathml_core_enabled`) behind a configuration knob (`BrowserConfig::experimental_web_platform_features`, default `true` or CLI/config toggleable) so any site-specific Servo bug can be toggled off without recompiling.
4. **Subresource Filtering (`WebViewDelegate::load_web_resource`) & Periodic Cache Reclamation**:
   - In `HeadlessWebViewDelegate::load_web_resource`, cancel non-content destinations (`Image`, `Font`, `Audio`, `Video`, `Track`) and third-party analytics hosts (`googletagmanager.com`, `google-analytics.com`, `analytics.twitter.com`, `t.co`, `posthog`, `sentry`) ([`Servo_Optimizations.md` §3.1](./Servo_Optimizations.md#31-network-subresource-filtering-webviewdelegateload_web_resource)).
   - Periodically invoke `servo.network_manager().clear_cache()` and `servo.site_data_manager().clear_cookies(None)` every 250 navigations ([`Servo_Optimizations.md` §3.4](./Servo_Optimizations.md#34-long-crawl-memory-reclamation-networkmanager--sitedatamanager)).
   - Slim Servo Cargo features in `Cargo.toml:30` while **keeping `"devtools"`**:
     ```toml
     servo = { version = "0.8.0", default-features = false, features = ["bundled", "js_jit", "devtools", "subtlecrypto", "brotli-compression-stream"] }
     ```
5. **Smart SPA Settle Gating & Engine Dispatch Cleanup — Fixes `BUG-1`, `DRY-1`, `DRY-7`**:
   - Delete `tools::common::settle_and_recapture` (`DRY-1`) and call `session.settle_and_get_html(opts.settle_ms).await`.
   - **Latency-Safe `BUG-1` Fix (`tools/common.rs:171-188`)**: Track `let mut used_stall_fallback = false;` when `session.get_html()` fails. Only call `session.settle_and_get_html(opts.settle_ms)` when `!used_stall_fallback && opts.settle_ms > 0` **AND** the page actually looks like an unhydrated SPA shell (`static_html.as_deref().map_or(true, needs_render)` or `rendered_looks_empty(&html, static_html.as_deref().unwrap_or(""))`). This avoids the 667 ms minimum sleep on static/SSR pages while settling true client-rendered SPAs.
   - Deduplicate the 5 `if let Some(ref engine) = self.engine` dispatch blocks in `browser/mod.rs` (`DRY-7`).

### Verification Criteria
- `wc -l crates/vibeeye-app/src/browser/*.rs` confirms every file is `< 450` lines.
- `--devtools` flag still compiles and starts the DevTools server.
- Static/SSR page crawls incur `0 ms` extra settle delay, while SPA shell pages run `settle_and_get_html`.

---

## Sprint 5: Database Layer CQRS Split (`< 500` Lines), Bulk Binding, Keyset Export & Schema Unification

**Objective**: Split `db/ops.rs` (1,572 lines) and `db/output.rs` (731 lines) into CQRS submodules under 500 lines each, replace multi-hundred-statement SQL string formatting with bulk array binding, switch `db/export.rs` to keyset cursor pagination, and unify `database/schema/*.surql` with `db/migrations/`.

**References**:
- [`Dry_Violations.md` §1 Modularity (`db/ops.rs`, `db/output.rs`)](./Dry_Violations.md#1-modularity--cqrs-violations--500-lines-per-file-rule)
- [`Dry_Violations.md` §2 DRY-2, DRY-8, DRY-9](./Dry_Violations.md#dry-2-duplicated-chunk--page-upsert-builders-in-dbopsrs-and-dboutputrs-critical)
- [`Dry_Violations.md` §3 S-2, S-3, S-4, S-7, S-9](./Dry_Violations.md#s-2-on2-offset-pagination-limit-limit-start-offset-in-dbexportrs-high)

### Step-by-Step Instructions

1. **CQRS Split of `crates/vibeeye-app/src/db/ops.rs` (1,572 lines $\rightarrow$ 4 files, each `< 450` lines)**:
   - `db/commands.rs`: State-mutating writes (`insert_page`, `insert_pages_batch`, `update_page_meta`, `touch_page`, `insert_discovered`, `upsert_crawl_urls`, `begin_crawl_job`, `finish_crawl_job`, `insert_chunks`, `delete_chunks_for_page`, `replace_chunks_for_page`).
   - `db/queries.rs`: Read queries (`get_metadata`, `set_metadata`, `list_groups`, `get_page_freshness`, `group_stats`, `resolve_page_ids`, `resolve_page_urls`, `bm25_search`).
   - `db/search.rs`: Vector & hybrid search (`knn_search`, `hybrid_search`, `rrf_search`, `vector_chunk_query`, `exact_cosine_chunks`, `expand_chunks`, `first_chunk_text`).
   - `db/ops_tests.rs`: Database unit/integration tests.
2. **Bulk Array Parameter Binding & Upsert Deduplication — Fixes `DRY-2`, `S-3`, `S-7`**:
   - Have `insert_page(record)` delegate to `insert_pages_batch(std::slice::from_ref(record))`.
   - Extract `PageRecord::from_crawl_result(group, result, pipeline_version)` for `emit_page` and `emit_pages_batch`.
   - Replace dynamic 500-statement SQL string formatting in `insert_chunk_batch` / `replace_chunks_for_page` with bulk array parameter binding, and only delete tail chunks `DELETE chunk:[$page_id, $new_len]..=[$page_id, $max]` in `replace_chunks_for_page` (`S-7`).
3. **Split `crates/vibeeye-app/src/db/output.rs` (731 lines $\rightarrow$ 2 files, each `< 400` lines)**:
   - Move `EmbedMonitor`, `probe_dimension`, and concurrent batch embedding orchestration into `crates/vibeeye-app/src/db/embed_pipeline.rs`.
4. **Keyset Range Pagination in `crates/vibeeye-app/src/db/export.rs` — Fixes `S-2`**:
   - Replace `WHERE group = $group ORDER BY id LIMIT $limit START $offset` in `export_pages` and `export_chunks` with keyset cursor pagination over `page:[$group]..=[$group, ..]` and `chunk:[page:[$group], 0]..=[page:[$group, ..], ..]`.
5. **Unify Schema Source of Truth & HNSW Rebuild — Fixes `S-4`, `S-9`, `DRY-8`, `DRY-9`**:
   - Synchronize `database/schema/*.surql` with `crates/vibeeye-app/src/db/migrations/`, deduplicate `ensure_hnsw_index` in `db/schema.rs` (`DRY-8`), and clean up `__entity`, `__rollout`, and `__seed` in `DbClient::reset_all` (`S-9`).

### Verification Criteria
- `wc -l crates/vibeeye-app/src/db/*.rs` confirms every file is `< 500` lines.
- All database and export round-trip tests pass.

---

## Sprint 6: Crawl & CLI/MCP Modularity Completion (`< 500` Lines) and DRY Consolidation

**Objective**: Split the remaining three >500-line files (`crawl/mod.rs` at 1,025 lines, `commands.rs` at 800 lines, `help_tree.rs` at 846 lines) under 500 lines and eliminate the remaining CLI/MCP/Core duplications (`DRY-3`, `DRY-4`, `DRY-5`, `DRY-6`).

**References**:
- [`Dry_Violations.md` §1 Modularity (`crawl/mod.rs`, `commands.rs`, `help_tree.rs`)](./Dry_Violations.md#1-modularity--cqrs-violations--500-lines-per-file-rule)
- [`Dry_Violations.md` §2 DRY-3, DRY-4, DRY-5, DRY-6](./Dry_Violations.md#dry-3-duplicated-vector--hybrid-search-orchestration-across-cli-and-mcp-high)

### Step-by-Step Instructions

1. **Centralize `ContentFormat` & `CrawlResult` Helpers — Fixes `DRY-5`**:
   - Add `ContentFormat::as_str`, `ContentFormat::extension`, and `FromStr` in `crates/vibeeye-core/src/domain.rs`.
   - Add `CrawlResult::failed` and `CrawlResult::from_failed_capture` in `crates/vibeeye-app/src/output.rs`.
2. **Consolidate DB Connect & Vector/Hybrid Search Entry Points — Fixes `DRY-3` & `DRY-4`**:
   - Add `DbClient::connect_ready(url, ns, db)` and `DbClient::connect_default()` in `crates/vibeeye-app/src/db/client.rs` (`DRY-4`).
   - Add `HybridMode` (`Cascade`, `Rrf`) and high-level `DbClient::vector_search_text` / `DbClient::hybrid_search_text` methods shared by `vibeeye-cli` and `vibeeye-mcp` (`DRY-3`).
3. **Split `crates/vibeeye-app/src/crawl/mod.rs` (1,025 lines $\rightarrow$ 3 files, each `< 450` lines)**:
   - `crawl/mod.rs`: Main runner loop and `crawl_one_page`.
   - `crawl/frontier.rs`: `build_queue`, `enqueue_discovered_links`, `LinkDiscoveryMetrics`, and domain rate-limiter.
   - `crawl/tests.rs`: Unit tests.
4. **Split `crates/vibeeye-cli/src/commands.rs` (800 lines $\rightarrow$ 3 files, each `< 350` lines) — Fixes `DRY-6`**:
   - `commands/mod.rs`: Browser tool commands (`snapshot`, `extract`).
   - `commands/crawl.rs`: `crawl_command` (calling `build_crawl_options` once before engine dispatch), `batch_command` (reusing `setup_surreal_output` and `build_outputs`), and shared output builders.
   - `commands/db.rs`: `db_command`, `import_command`, and `export_command`.
5. **Split `crates/vibeeye-cli/src/help_tree.rs` (846 lines $\rightarrow$ 3 files, each `< 350` lines)**:
   - `help_tree/mod.rs`: Clap tree introspection and JSON schema builder.
   - `help_tree/parser.rs`: `ParseState` and `FLAG_HANDLERS` argv parser.
   - `help_tree/tests.rs`: Unit tests.

### Verification Criteria
- Workspace-wide modularity check:
  ```bash
  find crates -name '*.rs' -exec wc -l {} + | awk '$1 >= 500 && $2 != "total"'
  ```
  returns **0 files** over 500 lines.
- `cargo test --workspace` and `cargo clippy --workspace --all-targets` pass with zero warnings.
