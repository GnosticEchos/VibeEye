# Codebase Audit: DRY Violations, Modularity, Best Practices & SurrealDB Optimizations

> **Audit Date**: 2026-11-18  
> **Scope**: Workspace-wide review (`vibeeye-core`, `vibeeye-app`, `vibeeye-cli`, `vibeeye-mcp`, and `database/schema/`) following Phase 6 & Phase 7 changes, evaluated against RIPER-5 engineering principles (DRY, CQRS, `<500` lines/file modularity) and SurrealDB skills (`surrealql`, `surrealql-performance`, `surrealdb-vector`, `surrealkit`).

---

## 1. Modularity & CQRS Violations (`< 500` Lines per File Rule)

Five files currently exceed the 500-line ceiling (and one sits at 495 lines):

| File | Total Lines | Non-Test Lines | Issue & Recommended Split |
| :--- | :---: | :---: | :--- |
| `crates/vibeeye-app/src/db/ops.rs` | **1,572** | **1,160** | **Critical Modularity + CQRS violation.** Mixes write commands (`insert_page`, `insert_pages_batch`, `insert_discovered`, `upsert_crawl_urls`, `begin_crawl_job`, `finish_crawl_job`, `insert_chunks`, `replace_chunks_for_page`) with read queries (`bm25_search`, `list_groups`, `get_page_freshness`, `group_stats`, `knn_search`, `hybrid_search`, `rrf_search`, `expand_chunks`, `exact_cosine_chunks`).<br>**Split into**:<br>- `db/commands.rs` (state-mutating writes)<br>- `db/queries.rs` (BM25, freshness, group listing, stats)<br>- `db/search.rs` (KNN, cascade hybrid, RRF fusion, chunk expansion) |
| `crates/vibeeye-app/src/crawl/mod.rs` | **1,025** | **680** | Mixes BFS frontier/queue management, per-page fetch & freshness checks, DOM metadata JS evaluation, and 345 lines of tests.<br>**Split into**: `crawl/mod.rs` (runner), `crawl/frontier.rs` (`build_queue`, `enqueue_discovered_links`, `LinkDiscoveryMetrics`, rate-limiting), and `crawl/tests.rs`. |
| `crates/vibeeye-cli/src/help_tree.rs` | **846** | **560** | Mixes clap tree introspection/JSON builder, custom argv flag parser (`ParseState`, `FLAG_HANDLERS`), and 286 lines of tests.<br>**Split into**: `help_tree/mod.rs`, `help_tree/parser.rs`, and `help_tree/tests.rs`. |
| `crates/vibeeye-cli/src/commands.rs` | **800** | **694** | Mixes browser tool commands (`snapshot`, `extract`), crawl/batch option & sink builders, `import`/`export`, and `db` subcommands.<br>**Split into**: `commands/mod.rs`, `commands/crawl.rs` (`crawl` + `batch` + sink setup), and `commands/db.rs` (`db`, `import`, `export`). |
| `crates/vibeeye-app/src/db/output.rs` | **731** | **637** | Mixes `SurrealOutput` (`CrawlOutput` implementation) with `EmbedMonitor` and the concurrent embedding batch orchestrator (`embed_batches`, `probe_dimension`).<br>**Split into**: `db/output.rs` (DB persistence) and `embed/pipeline.rs` or `db/embed_index.rs` (`EmbedMonitor` + batch embedding). |
| `crates/vibeeye-app/src/browser/engine.rs` | **495** | **495** | At the 500-line ceiling. Move `HeadlessWebViewDelegate` and `EventLoopWakerImpl` to `browser/navigation.rs` or `browser/delegate.rs`. |

---

## 2. Confirmed DRY Violations

### DRY-1: Identical SPA Scroll-Settle Loop in Two Modules (High)
* **Locations**:
  * `crates/vibeeye-app/src/browser/mod.rs:308-337` (`BrowserSession::settle_and_get_html`)
  * `crates/vibeeye-app/src/tools/common.rs:265-293` (`settle_and_recapture`)
* **Problem**: Both functions implement the exact same 3-iteration `document.body.scrollHeight` $\rightarrow$ `window.scrollTo(0, document.body.scrollHeight)` $\rightarrow$ `tokio::time::sleep` $\rightarrow$ `session.get_html()` loop.
* **Fix**: Delete `tools::common::settle_and_recapture` and call `session.settle_and_get_html(opts.settle_ms).await` directly in `capture_page`.

### DRY-2: Duplicated Chunk & Page Upsert Builders in `db/ops.rs` and `db/output.rs` (Critical)
* **Locations**:
  * `crates/vibeeye-app/src/db/ops.rs:515-554` (`insert_chunk_batch`) vs. `ops.rs:573-624` (`replace_chunks_for_page`)
  * `crates/vibeeye-app/src/db/ops.rs:66-100` (`insert_page`) vs. `ops.rs:106-151` (`insert_pages_batch`)
  * `crates/vibeeye-app/src/db/output.rs:37-54` (`emit_page`) vs. `output.rs:79-93` (`emit_pages_batch`)
* **Problem**:
  * `insert_chunk_batch` and `replace_chunks_for_page` duplicate the 25-line `UPSERT $id{i} SET ...` SQL generator, 10-field `.bind(...)` loop, and 120s timeout wrapper.
  * `insert_page` duplicates the 13-field `UPSERT` and bindings of `insert_pages_batch`.
  * `emit_page` duplicates `PageRecord` struct mapping from `emit_pages_batch`.
* **Fix**:
  * Extract a shared `PageRecord::from_crawl_result(group, result, pipeline_version)` constructor.
  * Have `insert_page(record)` delegate to `insert_pages_batch(std::slice::from_ref(record))`.
  * Use SurrealDB bulk record-array binding (see **SurrealDB Issue S-3** below) or a single shared chunk-upsert helper for both `insert_chunk_batch` and `replace_chunks_for_page`.

### DRY-3: Duplicated Vector & Hybrid Search Orchestration Across CLI and MCP (High)
* **Locations**:
  * `crates/vibeeye-cli/src/commands.rs:623-638` (`db_vector`) vs. `crates/vibeeye-mcp/src/server.rs:217-232` (`VibeEyeMcp::db_vector`)
  * `crates/vibeeye-cli/src/commands.rs:641-679` (`db_hybrid`) vs. `crates/vibeeye-mcp/src/server.rs:238-280` (`VibeEyeMcp::db_hybrid`)
* **Problem**: Both CLI and MCP independently load `EmbeddingConfig`, construct `EmbeddingProvider`, embed the query string, and match `"cascade"` vs. `"rrf"`.
* **Fix**: Add `HybridMode` (`Cascade`, `Rrf` implementing `FromStr`) and high-level `DbClient::vector_search_text(group, query, limit)` / `DbClient::hybrid_search_text(group, query, limit, bm25_limit, mode)` methods in `vibeeye-app` so CLI and MCP are thin wrappers.

### DRY-4: Duplicated Database Connect + Namespace + Bootstrap Sequence in 6 Places (High)
* **Locations**:
  * `crates/vibeeye-cli/src/commands.rs:294-296` (`batch_command`)
  * `crates/vibeeye-cli/src/commands.rs:491-498` (`setup_surreal_output`)
  * `crates/vibeeye-cli/src/commands.rs:510-512` (`import_command`)
  * `crates/vibeeye-cli/src/commands.rs:531-533` (`export_command`)
  * `crates/vibeeye-cli/src/commands.rs:553-557` (`db_command`)
  * `crates/vibeeye-mcp/src/server.rs:349-353` (`serve`)
* **Problem**: Every entry point repeats `DbClient::connect(&db_url).await?` $\rightarrow$ `client.use_ns_db("vibeeye", "crawl").await?` $\rightarrow$ `client.bootstrap().await?`.
* **Fix**: Add `DbClient::connect_ready(url, ns, db)` and `DbClient::connect_default()` in `crates/vibeeye-app/src/db/client.rs`.

### DRY-5: Duplicated `ContentFormat` Conversions & `CrawlResult` Failure Constructors (6 Places Each) (Medium)
* **Locations**:
  * `ContentFormat` string/extension mapping: `crawl/mod.rs:624-639`, `batch.rs:125-129`, `tools/extract.rs:77-82`, `commands.rs:316-320`, `commands.rs:380-387`, `commands.rs:467-471`.
  * `CrawlResult` failure literals: `crawl/mod.rs:352-370`, `crawl/mod.rs:525-541`, `crawl/mod.rs:604-620`, `crawl/spider_driver.rs:161-177`, `batch.rs:124-147`.
* **Fix**:
  * Add `ContentFormat::as_str(&self) -> &'static str`, `ContentFormat::extension(&self) -> &'static str`, and `impl FromStr for ContentFormat` in `crates/vibeeye-core/src/domain.rs`.
  * Add `CrawlResult::failed(url, depth, format, error)` and `CrawlResult::from_failed_capture(capture, depth, format, error)` in `crates/vibeeye-app/src/output.rs`.

### DRY-6: Duplicated Crawl Options & Output Sink Construction in `commands.rs` and `spider_driver.rs` (Medium)
* **Locations**:
  * `crates/vibeeye-cli/src/commands.rs:204-223` and `240-259`: `build_crawl_options(...)` is called twice with identical 16 arguments in the `Some("spider")` arm and the default `servo` arm.
  * `crates/vibeeye-cli/src/commands.rs:291-328`: `batch_command` manually reconstructs `SurrealOutput`, `DirectoryOutput`, and `StdoutOutput` instead of reusing `setup_surreal_output` and `build_outputs`.
  * `crates/vibeeye-app/src/crawl/spider_driver.rs:39-41, 143-157, 182-211`: duplicates `begin_job` / batch emit / `finish_job` and post-validation link extraction/normalization from `crawl/mod.rs`.

### DRY-7: Duplicated `BrowserSession` Engine Dispatch Boilerplate (Medium)
* **Location**: `crates/vibeeye-app/src/browser/mod.rs:186-303` (`navigate_with_timeout`, `get_html`, `get_text`, `eval_js`, `get_dom_links`).
* **Problem**: 5 methods repeat `if let Some(ref engine) = self.engine { ... } else if is_test_mode() { ... } else { Err(crate::Error::Browser("Browser engine unavailable".to_string())) }`.
* **Fix**: Add a private helper on `BrowserSession` to centralize engine extraction vs. test-stub fallback.

### DRY-8: Duplicated HNSW Rebuild Blocks in `db/schema.rs` (Medium)
* **Location**: `crates/vibeeye-app/src/db/schema.rs:43-59` vs. `68-85` (`ensure_hnsw_index`).
* **Problem**: The `current.is_none()` branch and the dimension-changed branch duplicate `REMOVE INDEX IF EXISTS hnsw_chunk_embedding ON chunk`, `DEFINE INDEX hnsw_chunk_embedding ...`, `set_metadata`, and `wait_for_index_ready`. The only difference is `if current.is_some() { db.query("DELETE chunk").await?.check()?; }` before recreating the index.

### DRY-9: Duplicated Schema Definitions Between Embedded `MIGRATIONS` and SurrealKit `database/schema/` (High)
* **Locations**: `crates/vibeeye-app/src/db/migrations/*.surql` vs. `database/schema/*.surql`.
* **Problem**: Schema definitions are maintained in two places and have already drifted (see **SurrealDB Issue S-4** below).

---

## 3. SurrealDB & SurrealQL Optimization Opportunities (From SurrealDB Skills)

### S-1: Missing Primary-Key Lookups & Prefix Range Scans After Removing Secondary Indexes in `009_compound_ids.surql` (CRITICAL)
* **Skill Reference**: `surrealql-performance` (`SKILL.md` Top Rules #1 & #2; `references/keys.md`: *"Prefer record ranges over `WHERE` on the ID. `SELECT * FROM person:1..1000` uses key ordering directly; filtering with `WHERE` after a full scan does not."*).
* **Context**: Migration `009_compound_ids.surql` removed `idx_url_group`, `idx_page_group`, `idx_crawl_url_unique`, and `idx_crawl_url_group` because `page:[group, url]` and `crawl_url:[group, url]` encode `(group, url)` in the primary key.
* **Bug**: Several hot-path queries still filter with `WHERE group = $group AND url = $url` or `WHERE group = $group` on `page` and `crawl_url` instead of using the compound `RecordId` or an ID prefix range. Because those secondary indexes were removed in `009`, SurrealDB now performs **full table scans** on:
  1. **`DbClient::get_page_freshness` (`db/ops.rs:275-298`)** — called on **every page** during incremental crawls:
     * *Current (Full Table Scan)*:
       ```surql
       SELECT etag, last_modified, content_hash, pipeline_version FROM page
       WHERE `group` = $group AND url = $url
       ```
     * *Fix ($O(1)$ Direct Primary-Key Read)*:
       ```surql
       SELECT etag, last_modified, content_hash, pipeline_version FROM ONLY $id
       ```
       binding `("id", super::ids::page_id(group, url))`.
  2. **`DbClient::touch_page` (`db/ops.rs:301-312`)** — called on **every unchanged page**:
     * *Current (Full Table Scan)*: `UPDATE page SET crawled_at = time::now() WHERE group = $group AND url = $url`
     * *Fix ($O(1)$ Direct Primary-Key Update)*: `UPDATE $id SET crawled_at = time::now()` with `page_id(group, url)`.
  3. **`DbClient::update_page_meta` (`db/ops.rs:245-259`)**:
     * *Current (Full Table Scan)*: `UPDATE page SET meta = $meta WHERE url = $url AND group = $group`
     * *Fix ($O(1)$ Direct Primary-Key Update)*: `UPDATE $id SET meta = $meta` with `page_id(group, url)`.
  4. **Group-scoped scans on `page` and `crawl_url` (`ops.rs:453`, `client.rs:70-94`, `export.rs:23,53`)**:
     * Without `idx_page_group` and `idx_crawl_url_group`, queries like `SELECT count() FROM page WHERE group = $group GROUP ALL` and `DELETE (SELECT id FROM page WHERE group = $group LIMIT 5000)` full-scan `page` and `crawl_url`.
     * *Fix*: Use compound ID prefix ranges:
       * `page:[$group]..=[$group, ..]`
       * `crawl_url:[$group]..=[$group, ..]`
       * `chunk:[page:[$group], 0]..=[page:[$group, ..], ..]`
     * *Important Note on `reset_group` (`client.rs:70-94`)*: Keep the 5,000-row batched deletion loop introduced in commit `2f49e8b` to avoid RocksDB/SurrealKV large-transaction memory failures, while replacing `WHERE group = $group LIMIT 5000` with the compound key range selector `DELETE (SELECT VALUE id FROM page:[$group]..=[$group, ..] LIMIT 5000)`.
  5. **`WHERE id IN $ids` Table Scans Instead of Direct `FROM $ids` Key Fetches (`expand_chunks` at `ops.rs:965` & `resolve_page_urls` at `ops.rs:343`) (CRITICAL — 1,058 ms vs 40 ms on Every Hybrid Search)**:
     * In SurrealDB 3.0.4 (verified via live `EXPLAIN`), `SELECT ... FROM chunk WHERE id IN $ids` executes a full **`TableScan` across all 697,506 chunks** (`~1,058 ms`) followed by `Filter(id INSIDE $ids)`, whereas `SELECT ... FROM $ids` executes the `Values` direct key lookup operator in **`~40 ms`**!
     * Similarly, `resolve_page_urls` (`ops.rs:331-356`) runs `SELECT group, url FROM page WHERE id IN $ids` (full `TableScan` on `page`), when the URL can either be fetched via `FROM $ids` or extracted directly in Rust from the second element of the compound `RecordId` `page:[group, url]` without any database query at all.
     * *Note on SurrealQL LSP (`surreal-language-server`)*: Static buffers opening `SELECT ... FROM $ids` or `SELECT ... FROM ONLY $id` without an inline `LET $ids: array<record<chunk>>` declaration will show an informational LSP diagnostic (`SELECT target could not be resolved statically`), which is expected for runtime record-ID parameter targets.
  6. **Why Full-Text BM25 Search (`bm25_search` at `ops.rs:208` & `run_bm25_query` at `ops.rs:901`) Must Keep `FROM page WHERE group = $group AND content @@ $query` (and Does NOT Need `idx_page_group`)**:
     * Live `EXPLAIN` confirms two behaviors of SurrealDB's planner:
       1. Putting a compound `RecordId` range in the `FROM` clause (`FROM page:[$group]..=[$group, ..] WHERE content @@ $query`) forces a `RecordIdScan`, which bypasses `FullTextScan(idx_content)` and causes `search::score(0)` to return `null`.
       2. With `FROM page WHERE group = $group AND content @@ $query`, the planner always drives execution from `FullTextScan(idx_content)` followed by a stream `Filter(group = $group)` and top-K `Sort`—it never intersects `FullTextScan` with a secondary index on `group`. Therefore, `idx_page_group` should **not** be re-added.

### S-2: $O(N^2)$ Offset Pagination (`LIMIT $limit START $offset`) in `db/export.rs` (High)
* **Skill Reference**: `surrealql-performance` (`references/keys.md` — Record ranges vs. table scans).
* **Locations**: `crates/vibeeye-app/src/db/export.rs:49-59` (`export_pages`), `105-115` (`export_links`), and `152-162` (`export_chunks`).
* **Problem**: Looping with `WHERE group = $group ORDER BY id LIMIT 1000 START $offset` re-scans and sorts the group on every 1,000-row page. On a 112,000-chunk group (112 pages), this scans ~6.3 million rows.
* **Fix**: Because `page:[group, url]` and `chunk:[page:[group, url], chunk_index]` are physically stored in sorted `id` order, use **keyset (cursor) pagination** over the ID prefix range (e.g. advancing the lower bound to the last seen `id` with `LIMIT 1000`), which runs in linear $O(N)$ time with no sort and no offset scan.

### S-3: Replace Multi-Hundred-Statement Dynamic SQL Strings with Bulk Array Parameter Binding (High)
* **Skill Reference**: `surrealql` (`INSERT` / `UPSERT` statements) & `surrealql-performance` (Top Rule #6: *"Use bound parameters. Parameterized queries are safer and let the engine reuse query plans."*).
* **Locations**: `insert_pages_batch` (`ops.rs:114-148`), `insert_discovered` (`ops.rs:160-175`), `upsert_crawl_urls` (`ops.rs:370-398`), `insert_chunk_batch` (`ops.rs:520-547`), and `replace_chunks_for_page` (`ops.rs:581-617`).
* **Problem**: For a 500-chunk batch, `ops.rs` formats a 500-statement SQL string (`UPSERT $id0 ...; UPSERT $id1 ...;`) and binds 5,000 separate variables (`$id0`..`$created_at499`). This bloats request payloads, forces SurrealDB to parse 500 AST nodes per batch, and causes the #1 DRY violation in `ops.rs`.
* **Fix**: Bind a single `Vec<Record>` parameter (`$records`) to a constant SurrealQL statement (e.g. `FOR $r IN $records { UPSERT $r.id CONTENT $r; };` or `INSERT INTO chunk $records ON DUPLICATE KEY UPDATE ...`).

### S-4: Schema Drift Between `database/schema/*.surql` (SurrealKit) and `db/migrations/*.surql` (High)
* **Skill Reference**: `surrealkit` (`SKILL.md`: *"Schema files are the source of truth."*).
* **Locations**: `database/schema/01_pages.surql`..`05_metadata.surql` vs. `crates/vibeeye-app/src/db/migrations/001..010.surql`.
* **Drifted Definitions**:
  1. `database/schema/03_chunks.surql:4-5` defines `page ON chunk TYPE record<page> ASSERT $value != NONE REFERENCE ON DELETE CASCADE` and element types `heading_path.* TYPE string` / `embedding.* TYPE float`. None of these exist in `002_add_chunks.surql`..`010_chunk_page_index.surql`.
  2. `database/schema/04_observability.surql:26-27` defines `page ON crawl_url TYPE none | record<page> REFERENCE ON DELETE UNSET`, which is missing from `007_crawl_observability.surql`.
  3. `database/schema/01_pages.surql:2` uses `DEFINE ANALYZER IF NOT EXISTS doc_analyzer`, while `004_analyzer_overwrite.surql` uses `DEFINE ANALYZER OVERWRITE doc_analyzer`.
* **Fix**: Unify the schema source of truth so `bootstrap` / migrations and SurrealKit apply identical definitions (and add a migration synchronizing `REFERENCE ON DELETE CASCADE` / `UNSET` and array element types).

### S-5: Both Single-Group and Cross-Group `expand_chunks` & `first_chunk_text` Perform Full Table Scans (`FROM chunk WHERE id IN $ids` and `WHERE page.url IN $urls`) (CRITICAL — 1,058 ms vs 40 ms on Every Hybrid Search)
* **Skill Reference**: `surrealql-performance` (`references/keys.md`).
* **Locations**: `crates/vibeeye-app/src/db/ops.rs:803-831` (`first_chunk_text`) and `ops.rs:943-986` (`expand_chunks`).
* **Problem**:
  1. **Single-group branch (`group = Some(g)` at `ops.rs:963-966`)**: Runs `SELECT page.url AS page_url, chunk_index, chunk_text FROM chunk WHERE id IN $ids`. Even though the code comment claims *"direct primary-key fetches — no table scan"*, live `EXPLAIN` proves that `FROM chunk WHERE id IN $ids` executes a full **`TableScan` across all 697,506 chunks** (`~1,058 ms` on every hybrid search!).
  2. **Cross-group branch (`group = None` at `ops.rs:978-981`)**: Runs `SELECT page.url AS page_url, chunk_index, chunk_text FROM chunk WHERE page.url IN $urls ORDER BY chunk_index`. Because `page.url` traverses a record link, SurrealDB cannot use `idx_chunk_page` (`FIELDS page`) and scans **all chunks across all groups**, dereferencing `page` on every row.
* **Fix**:
  1. Change `FROM chunk WHERE id IN $ids` to **`FROM $ids`** (which uses SurrealDB's `Values` direct-key lookup operator and runs in **`~40 ms`** instead of `1,058 ms`).
  2. Both `bm25_candidates` (`PageHit.id`) and `vector_chunk_query` / `exact_cosine_chunks` (`page AS page_id`) **already have the exact `page_id: RecordId` (`page:[group, url]`)** for every hit, even when `group` is `None`! Keying `first_chunk_text(&page_id)` and `expand_chunks(&[(page_id, chunk_index)])` by `RecordId` instead of `(Option<&str>, url)` makes `chunk_id(&page_id, idx)` an $O(1)$ primary-key lookup (`SELECT page.url AS page_url, chunk_index, chunk_text FROM $ids`) in **both** single-group and cross-group searches, while deleting ~35 lines of duplicate `if let Some(g) = group` branching.

### S-6: `rrf_search` Drops `heading_path` From All Results (Medium)
* **Location**: `crates/vibeeye-app/src/db/ops.rs:767-796`.
* **Problem**: `vector_chunk_query` already selects `heading_path` (`ops.rs:1034`), but `rrf_search` discards it and hardcodes `heading_path: vec![]` at line 791 (and `first_chunk_text` at line 809 only selects `chunk_text`, not `heading_path`). Because `rrf` is now the default hybrid search mode, every `db hybrid` call returns `heading_path: []`.
* **Fix**: Deserialize `heading_path` from `best_per_page` (`v["heading_path"]`) and select `chunk_text, heading_path` in `first_chunk_text`.

### S-7: Unnecessary Full-Page Chunk Deletion on Re-Index in `replace_chunks_for_page` (Low)
* **Location**: `crates/vibeeye-app/src/db/ops.rs:591-597`.
* **Problem**: `replace_chunks_for_page` deletes `chunk:[$page_id, 0]..=[$page_id, $max]` and then `UPSERT`s `chunk:[$page_id, 0]..[$page_id, N-1]`. Because `UPSERT` overwrites indices `0..N-1` in place, only stale tail chunks from a previously longer version of the page (`DELETE chunk:[$page_id, $new_len]..=[$page_id, $max]`) need to be deleted.

### S-8: Redundant `` `group` = $group `` Filter Alongside `page IN $page_ids` Forces 112k-Row `BitmapIndexScan` on `idx_chunk_group` (High — Verified via Live `EXPLAIN`)
* **Skill Reference**: `surrealql-performance` (`SKILL.md` Top Rule #4: *"Verify, don't assume. Run `EXPLAIN` to confirm a query uses the index you expect."*).
* **Locations**: `crates/vibeeye-app/src/db/ops.rs:1054-1060` (`vector_chunk_query`) and `ops.rs:1090-1096` (`exact_cosine_chunks`).
* **Live `EXPLAIN` Proof**:
  * Current query (`WHERE group = $group AND page IN $page_ids`):
    `BitmapIndexScan(idx_chunk_group = 'test')` + `BitmapIndexScan(idx_chunk_page)` $\rightarrow$ `BitmapAnd` $\rightarrow$ `Filter`.
    When a group has 112,000 chunks, SurrealDB builds a **112,000-entry bitmap over `idx_chunk_group`** just to `BitmapAnd` it with the small `idx_chunk_page` bitmap—even though every `RecordId` in `$page_ids` (`page:[group, url]`) is *already* scoped to `group`!
  * Fixed query (`WHERE page IN $page_ids` when `page_ids.is_some()`):
    Direct `IndexScan` on `idx_chunk_page` with zero `idx_chunk_group` scan, zero `BitmapAnd`, and zero post-`Filter`.
  * Similarly, on `page`:
    * `SELECT count() FROM page WHERE group = $group GROUP ALL EXPLAIN` $\rightarrow$ **`TableScan` + `Aggregate`** (because `page` only has `idx_content` in `INFO FOR TABLE page`).
    * `SELECT count() FROM page:[$group]..=[$group, ..] GROUP ALL EXPLAIN` $\rightarrow$ **`CountScan`** (counts keys directly without decoding rows).

### S-9: `DbClient::reset_all` Leaves SurrealKit Catalog Tables (`__entity`, `__rollout`, `__seed`) Out of Sync (Medium)
* **Skill Reference**: `surrealkit` (`SKILL.md` — SurrealKit state tables `__entity`, `__rollout`, `__seed`).
* **Location**: `crates/vibeeye-app/src/db/client.rs:99-118`.
* **Live `INFO FOR TABLE` Observation**: The live `vibeeye/crawl` database contains SurrealKit's `__entity`, `__rollout`, and `__seed` tables alongside `db_metadata`. When `vibe-eye db reset-all` drops `page`, `discovered`, `chunk`, `crawl_url`, `crawl_job`, and `db_metadata`, it leaves `__entity` and `__rollout` intact—so a subsequent `surrealkit status` or `surrealkit rollout` believes all tables/fields/indexes are still present when they have been removed.
* **Fix**: Either drop/truncate `__entity`, `__rollout`, and `__seed` in `reset_all` or truncate data tables (`DELETE page; DELETE discovered; DELETE chunk; DELETE crawl_url; DELETE crawl_job;`) instead of dropping SurrealKit-managed DDL definitions.

### S-10: `vibe-eye db list` and `vibe-eye db status` Scan All 83k Pages Instead of Using 41ms `CountScan` (Low)
* **Skill Reference**: `surrealql-performance` (`SKILL.md` Top Rules #2 & #5: Record ranges & precomputed/indexed aggregates).
* **Locations**: `crates/vibeeye-app/src/db/ops.rs:262-272` (`list_groups`) and `ops.rs:451-490` (`group_stats`).
* **Live CLI Dogfooding Benchmark**:
  * On the 83k-page / 697k-chunk database, `vibe-eye db list` takes `~1,597 ms` cold (`~186 ms` warm) and `vibe-eye db status` takes `~196 ms` warm because `SELECT count() FROM page WHERE group = $group GROUP ALL` does a `TableScan` over all 83,269 pages.
  * Switching `group_stats` to `SELECT count() FROM page:[$group]..=[$group, ..] GROUP ALL` and `SELECT count() FROM chunk:[page:[$group], 0]..=[page:[$group, ..], ..] GROUP ALL` uses SurrealDB's `CountScan` operator over the primary key prefix and completes in **`41 ms` (`0.041s`)** with $O(\text{group size})$ scaling instead of $O(\text{total DB size})$.
  * For `list_groups`, querying distinct groups from `crawl_job` (which has `idx_crawl_job_group` and one row per crawl job) or walking prefix keys avoids scanning all 83,269 full Markdown pages in `page`.

---

## 4. Logic, Correctness & Performance Bugs

### BUG-1: SPA Settle Loop Is Bypassed on Almost All Pages (`tools/common.rs:185-188`) (High)
* **Location**: `crates/vibeeye-app/src/tools/common.rs:169-188`:
  ```rust
  let has_static = static_html.is_some();
  if !has_static && html.to_lowercase().contains("<script") {
      html = settle_and_recapture(session, opts.settle_ms).await?;
  }
  ```
* **Problem**: `resolve_url_metadata` populates `static_html = Some(...)` for every normal HTTP page under 64 MB. Consequently, `has_static` is `true` and `!has_static` is `false`, so **`settle_and_recapture` is skipped on 99.9% of pages** (a regression from commit `fc4f1ac`)!
* **Fix & Latency Safeguard**:
  * Blindly running `settle_and_get_html` on every page with `<script>` would add at least `settle_ms / 3` (`667 ms` at the default 2,000 ms settle) per page (~15 hours across an 81k-page crawl).
  * Instead, track `let mut used_stall_fallback = false;` inside the `Err(e)` branch of `session.get_html().await` (lines 171–182), and only run `session.settle_and_get_html(opts.settle_ms)` when `!used_stall_fallback && opts.settle_ms > 0` **AND** the page actually looks like an unhydrated SPA shell (e.g. `static_html.as_deref().map_or(true, needs_render)` or `rendered_looks_empty`). That way static/SSR docs pages pay 0 ms settle overhead while true client-rendered SPAs execute the scroll-settle loop.

### BUG-2: Double HTTP `GET` Probe on Every Crawled Page (`crawl/mod.rs:477` + `tools/common.rs:144`) (High)
* **Locations**: `crates/vibeeye-app/src/crawl/mod.rs:477-520` and `crates/vibeeye-app/src/tools/common.rs:48-86, 144`.
* **Problem**:
  1. `crawl_one_page` calls `resolve_url_metadata(url).await` (performing a full HTTP `GET` and downloading the body) to check ETag/Last-Modified.
  2. When the page is new or modified, `crawl_one_page` discards `meta` and calls `fetch_with_session` $\rightarrow$ `capture_page`, which calls `resolve_url_metadata(url).await` **a second time** before Servo fetches the page **a third time**.
  3. `resolve_url_metadata`, `robots.rs:24`, and `sitemap.rs:10` each construct a brand-new `reqwest::Client::builder().build()` on every request instead of sharing a process-wide `OnceLock<reqwest::Client>` connection pool.
* **Fix**: Pass pre-fetched `Option<UrlMetadata>` into `CaptureOptions` (or `capture_page_with_meta`) and use a shared static `reqwest::Client`.

### BUG-3: Unstructured `println!` in Library Output Sink (`db/output.rs:269`) (Medium)
* **Location**: `crates/vibeeye-app/src/db/output.rs:269` (`println!("Chunks inserted: {}", count);`).
* **Problem**: Library code writes plain text to `stdout`, which corrupts JSONL output when `StdoutOutput` is active and violates MCP stdio constraints.
* **Fix**: Replace with `tracing::info!(chunks_inserted = count, "chunks inserted");`.

### BUG-4: Workspace Dependency Drift & Dead Restart Counter (Low)
* **Locations**:
  * `Cargo.toml:62` has `dirs = "6.0"` while `crates/vibeeye-app/Cargo.toml:49` has `dirs = "7"`, compiling two major versions of `dirs`. Use `dirs = { workspace = true }` with `"7.0"` in root `Cargo.toml`.
  * `crates/vibeeye-app/src/browser/mod.rs:34, 351-353`: `TOTAL_RESTARTS` and `BrowserSession::total_restarts()` are never incremented anywhere after commit `64cb2a1` removed in-process Servo restarts.

### BUG-5: Incremental Crawl Layer 2 (`content_hash + pipeline_version`) Is Never Compared (CRITICAL)
* **Locations**:
  * `crates/vibeeye-app/src/crawl/mod.rs:477-573` (`crawl_one_page`)
  * `crates/vibeeye-app/src/db/output.rs:58-139` (`SurrealOutput::emit_pages_batch` & `emit_results`)
* **Live DB Evidence (`surrealdb_com` vs `book_servo_org`)**:
  * On `book_servo_org` (65 pages), 100% of pages return `Last-Modified`, so Layer 1 (`etag_hit || lm_hit` at `crawl/mod.rs:483`) marks all 65 pages `unchanged = true`.
  * On `surrealdb_com` (2,122 pages, 38,532 chunks), **1,414 pages (66.6%) return neither `ETag` nor `Last-Modified` (`etag: NONE, last_modified: NONE`)**, while 100% of pages (`2,122 / 2,122`) have `content_hash` and `pipeline_version = "vibeeye:0.1.0:embeddinggemma-2"` stored.
* **Problem**: Even though `content_hash` and `pipeline_version` are stored on every page and read back by `get_page_freshness`, **nowhere in `crawl_one_page`, `spider_driver::run`, or `SurrealOutput::emit_pages_batch` is `content_hash + pipeline_version` ever compared!** `result.unchanged` is only ever set to `true` by the Layer 1 `etag_hit || lm_hit` check (`crawl/mod.rs:510`). As a result, re-running a crawl on `surrealdb.com/docs` re-renders, re-upserts, re-chunks, and re-embeds all 1,414 pages (~25,000+ chunks) whose HTML did not change.
* **Fix**:
  1. **Hash Extracted Markdown (`result.content`) for Layer-2 Skip**: Currently `tools/common.rs:223` hashes the Servo-serialized DOM (`content_hash(&html)`), which can vary across loads and never matches the pre-Servo static body. Instead, compute `content_hash(&result.content)` over the deterministic extracted Markdown/text. In `SurrealOutput::emit_pages_batch` (or `emit_results`), compare each page's `(result.content_hash, current_pipeline_version)` against the stored `(fresh.content_hash, fresh.pipeline_version)` in SurrealDB; when both match, treat the page as unchanged (`touch_page` only, skip `insert_pages_batch`, skip chunk replacement, and skip `embed_and_index`).
  2. **Separate Static Body Hash for Pre-Servo Short-Circuit (Optional)**: If pre-Servo short-circuiting on static pages without `ETag`/`Last-Modified` is desired, store a separate `raw_html_hash` (SHA-256 of `meta.static_html`) so static HTML is compared against static HTML rather than against post-Servo DOM or extracted Markdown.

### BUG-6: Redirected URLs Miss Freshness Lookup (`crawl/mod.rs:479`) (Medium)
* **Location**: `crates/vibeeye-app/src/crawl/mod.rs:477-480`.
* **Live DB Evidence**: `surrealdb_com` had `2,346` successful fetches in `crawl_job` but `2,122` unique rows in `page` (`224` redirected/trailing-slash URLs resolved to an existing canonical `capture.url`).
* **Problem**: `crawl_one_page` calls `resolve_url_metadata(url)` (which follows redirects and populates `meta.final_url`), but line 479 calls `output.freshness(url)` with the **pre-redirect `url`** instead of `&meta.final_url` (where `page:[group, final_url]` is actually stored).
* **Fix**: Check `output.freshness(&meta.final_url).await` (falling back to `output.freshness(url)` if different).

### BUG-7: `--engine spider` (`spider_driver.rs`) Never Checks `freshness()` or Sets `unchanged` (High)
* **Location**: `crates/vibeeye-app/src/crawl/spider_driver.rs:57-186`.
* **Problem**: `spider_driver::run` never queries `output.freshness(&url)` and hardcodes `unchanged: false`. Combined with **BUG-5**, running a crawl with `--engine spider` re-rewrites, re-chunks, and re-embeds 100% of pages on every run.
* **Fix**: Share the freshness check (Layer 1 ETag/Last-Modified + Layer 2 `content_hash + pipeline_version`) across both `crawl::run` and `spider_driver::run` (and enforce Layer 2 inside `SurrealOutput` so any driver/batch benefits automatically).

### BUG-8: `remove_nav_and_analytics_noise` Strips All Newlines From Extracted Markdown, Destroying Formatting and Breaking `chunkedrs` `heading_path` (CRITICAL — Found via CLI Dogfooding)
* **Locations**:
  * `crates/vibeeye-app/src/extraction/mod.rs:65-67` (`extract`) and `extraction/mod.rs:118` (`remove_nav_and_analytics_noise`)
  * `crates/vibeeye-app/src/chunk/mod.rs:68-78` (`Chunker::chunk`)
* **Dogfooding Evidence**: Every single result returned by `vibe-eye db hybrid` and `vibe-eye db vector` on `book_servo_org` and `surrealdb_com` has `"heading_path": []` and single-line flattened Markdown (`--- meta-description: ... --- ## Keyboard shortcuts ... # The Servo Book ... | Feature | ...`).
* **Root Cause**:
  1. `extraction::extract` calls `remove_nav_and_analytics_noise(&markdown::html_to_markdown(&cleaned)?)`.
  2. The final line of `remove_nav_and_analytics_noise` (`extraction/mod.rs:118`) executes:
     ```rust
     cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
     ```
  3. Because `split_whitespace()` splits on `\n` as well as spaces, **every newline in every extracted Markdown document is destroyed**, collapsing YAML frontmatter, `#` headings, Markdown tables, lists, and fenced code blocks onto a single line!
  4. Because ATX Markdown headings (`# Heading`, `## Section`) are no longer at the start of a line, `chunkedrs::chunk(content).markdown().split()` (`chunk/mod.rs:68-78`) detects **zero headings** in any page, resulting in `section_path = []` (`heading_path: []`) for 100% of chunks in the database!
* **Fix**:
  1. Only collapse all whitespace (including newlines) inside `strip_html` (`ContentFormat::Text`). In `remove_nav_and_analytics_noise` (used by `ContentFormat::Markdown`), preserve line breaks (e.g. trim trailing horizontal spaces per line and collapse runs of >2 blank lines to `\n\n`).
  2. **Bump `pipeline_version` & Re-Crawl**: Because 100% of existing pages in SurrealDB were persisted with flattened single-line Markdown under `pipeline_version = "vibeeye:0.1.0:embeddinggemma-2"` (and raw HTML is not stored in `page`), **bump `pipeline_version`** (e.g. to `"vibeeye:0.2.0:embeddinggemma-2"`) when deploying `BUG-8` so Layer-2 freshness checks do not preserve the legacy flattened content, and re-crawl affected groups.
* **Collateral Effect on Vector Search (`chunk/mod.rs:73-80`)**: Because `remove_nav_and_analytics_noise` collapses the entire page into a single giant paragraph without newline boundaries, `chunkedrs` is forced to fall back to sentence/punctuation splitting (`:`, `;`, `.{ }.`), producing 393 degenerate micro-chunks under 50 chars in `surrealdb_com` (133 under 20 chars, such as `"chunk_text": ":"`, `"; "`, and `".{ }."`) that pollute HNSW vector similarity results. In addition to preserving newlines in `remove_nav_and_analytics_noise`, `Chunker::chunk` (`chunk/mod.rs:73-80`) should merge or filter out trailing punctuation-only fragments (`c.content.trim().len() < MIN_CHUNK_CHARS`).

---

## 5. Sequenced Refactoring Roadmap

1. **Phase A — Correctness, Incremental Crawl Layer 2 & SurrealDB Hot-Path Fixes (Bugs 1–7 + S-1, S-5, S-6, S-8)**:
   - Wire up Layer-2 incremental crawl skip (`content_hash + pipeline_version` match in `SurrealOutput` and `crawl_one_page`), query freshness using `meta.final_url`, and enable freshness skipping in `spider_driver` (**BUG-5**, **BUG-6**, **BUG-7**).
   - Fix `tools/common.rs` SPA settle condition (**BUG-1**), deduplicate `settle_and_recapture` (**DRY-1**), reuse `UrlMetadata` + static `reqwest::Client` (**BUG-2**), and replace `println!` with `tracing::info!` (**BUG-3**).
   - Switch `get_page_freshness`, `touch_page`, and `update_page_meta` to direct `page_id(group, url)` primary-key lookups (`ONLY $id`), use ID prefix ranges for group counts/resets (**S-1**), and omit redundant `group = $group` when `page IN $page_ids` is present (**S-8**).
   - Key `expand_chunks` and `first_chunk_text` by `page_id: RecordId` (**S-5**) and preserve `heading_path` in `rrf_search` (**S-6**).
2. **Phase B — Database Modularity, CQRS Split & Bulk Binding (Modularity + DRY-2, DRY-8, S-2, S-3, S-4)**:
   - Split `crates/vibeeye-app/src/db/ops.rs` (1,572 lines) into `db/commands.rs`, `db/queries.rs`, and `db/search.rs` (each `< 450` lines).
   - Replace dynamic multi-statement SQL string formatting with bulk array parameter binding (**DRY-2**, **S-3**).
   - Switch `db/export.rs` from `START $offset` to keyset range pagination (**S-2**) and unify `database/schema/*.surql` with `db/migrations/` (**DRY-9**, **S-4**).
   - Move `EmbedMonitor` and embedding batch execution out of `db/output.rs` into `embed/` so `db/output.rs` is `< 300` lines.
3. **Phase C — Core Types, Crawl & CLI/MCP Consolidation (Modularity + DRY-3..DRY-7)**:
   - Move `ContentFormat` string/extension conversions to `vibeeye-core` and add `CrawlResult` failure constructors (**DRY-5**).
   - Add `DbClient::connect_ready` / `connect_default` (**DRY-4**) and shared `vector_search_text` / `hybrid_search_text` helpers (**DRY-3**).
   - Split `crawl/mod.rs`, `commands.rs`, and `help_tree.rs` so every `.rs` file in the workspace is strictly `< 500` lines.
