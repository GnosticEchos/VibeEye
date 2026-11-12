# VibeEye code-quality review

## Executive assessment

VibeEye has a **sensible architectural skeleton**: four focused crates, shared browser tools, typed inputs/outputs, feature gates, versioned database migrations, and generally readable Rust. Formatting, Clippy, and the full-feature test suite all pass.

The main weakness is **not cyclomatic complexity—it is silent data loss and misleading success reporting**.

I would **not currently trust VibeEye for production crawls larger than 50 pages, embedding-model migrations, or backup/restore through export/import** without addressing the critical findings below.

Review covered the current GitNexus index at commit `710c98a`, the principal crawl/batch/browser/database/MCP paths, the supplied CRAP report, tests, CI, and dependencies. No repository files were changed.

---

## Critical findings

### 1. Directory output overwrites results after every 50-page batch

`DirectoryOutput::emit_results` restarts enumeration at zero for every invocation, producing `0001.ext`, `0002.ext`, etc. It also creates a fresh manifest and overwrites `manifest.json`.

Both crawl and batch call it every 50 results. Therefore:

- Earlier page files are overwritten by later batches.
- The final manifest contains only the final batch.
- If the final batch is partial, older files outside that partial range can remain as misleading stale output.
- Concurrent crawler emit tasks can race while writing the same filenames and manifest.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/output.rs" lines="79-97" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="142-165" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/batch.rs" lines="55-60" />

**Required fix:** use a single ordered output writer with a persistent counter, or content-derived/URL-derived unique filenames. Update the manifest incrementally or write it once after all page writes succeed. Add a regression test with at least 101 distinct results, checking every file and manifest entry.

---

### 2. Changing embedding dimensions deletes every chunk in every group

`ensure_hnsw_index` stores one global `hnsw_dimension`. When a new dimension is detected, it removes the index and executes unscoped `DELETE chunk`.

A crawl using another embedding model or dimension can therefore erase **all vector data belonging to unrelated groups**, without confirmation or an explicit migration command.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/schema.rs" lines="29-75" />

This is especially risky because dimensions are automatically probed during normal output processing. Meanwhile, the documented `EmbeddingConfig.dimensions` setting is never read, so users cannot reliably use it to skip probing.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="185-203" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/config/embeddings.rs" lines="19-20" />

**Required fix:** never delete data implicitly during a crawl. Either:

- partition chunks/indexes by model and dimension;
- reject incompatible dimensions and require an explicit migration; or
- provide a separately confirmed destructive reindex operation.

Test two groups with different dimensions and verify that indexing one cannot affect the other.

---

### 3. Chunk export does not preserve the data required for re-import

`export_chunks`:

- selects `page_url`, although chunks are written with a `page` record link;
- does not select the `embedding`;
- does not emit either `page` or `embedding` in the generated `CREATE chunk`;
- consequently produces empty page URLs and chunks that cannot support vector search.

The chunk schema requires a parent `page` record and defines an embedding vector. Page export also drops `meta`, so even the page portion is not full fidelity.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/export.rs" lines="71-95" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/002_add_chunks.surql" lines="10-21" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/export.rs" lines="21-43" />

Additionally, `import_surql` ignores its `group` argument entirely, unlike directory imports, so the meaning of `--group` changes by source type.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/import.rs" lines="19-33" />

**Required fix:** define an explicit versioned export format preserving page IDs/links, vectors, metadata, and group semantics. Add a round-trip test:

1. Export pages, relations, and chunks with non-zero vectors.
2. Import into an empty database.
3. Verify record counts and metadata.
4. Run BM25, KNN, and hybrid queries against the imported data.

---

### 4. Persistence failures are repeatedly converted into success

Several independent paths can report successful completion after incomplete persistence:

- Background crawler output errors are logged but not returned.
- Embedding post-processing prints an error and then returns `Ok(())`.
- Embedding responses are zipped with input chunks, so a short response silently drops chunks.
- `insert_chunks` silently truncates calls to 500 records.
- Its caller counts the original, untruncated record count.
- Chunk-deletion failures are ignored.
- Per-page chunk insertion failures only produce warnings; the function still returns `Ok(count)`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="146-165" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="79-95" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="267-285" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="297-334" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="334-375" />

There is also no transaction around “delete old chunks, then insert replacements,” so insertion failure can destroy the previous valid index data.

**Required fix:** validate embedding count and dimensions before writing, process every chunk rather than truncating, propagate output/task errors, and make replacement transactional or otherwise recoverable. A successful return should mean all requested sinks committed successfully; partial success needs an explicit structured result and nonzero CLI status.

---

## High-priority findings

### 5. The MCP crawl tool returns an invalid and incomplete CLI command

`call_crawl` suggests:

```text
vibe-eye crawl '<url>' --group <group> [--embed]
```

But the CLI’s `crawl` command has **no `--group` option**. The suggestion also:

- omits `--surrealdb`;
- omits `max_depth` and `max_pages`;
- ignores the tool’s `surrealdb` field;
- does not escape single quotes in the URL;
- can suggest `--embed` without the required persistence flag.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-mcp/src/handler.rs" lines="243-267" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/cli.rs" lines="88-162" />

Similar command drift exists in database tool descriptions: they recommend `vibe-eye db export` and `db import`, while the actual CLI exposes top-level `export` and `import`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-mcp/src/tools.rs" lines="81-107" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/cli.rs" lines="164-184" />

**Required fix:** construct suggestions from one shared command specification, and test every generated command using `Cli::try_parse_from`. Avoid shell-command strings where possible; return structured executable arguments instead.

---

### 6. Database and embeddings do not compile independently of Servo

This command fails:

```text
cargo test --package vibeeye-app --package vibeeye-core \
  --features surrealdb,embeddings
```

The errors are `E0432` and `E0433`: `db/output.rs` imports `crate::crawl::CrawlResult` and implements `CrawlOutput`, but the entire crawl module is gated behind `servo`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/lib.rs" lines="6-16" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="1-9" />

This contradicts the intended independent feature architecture and prevents browser-free database/embedding tests.

**Required fix:** move shared crawl result/output types outside the Servo-gated module, or gate only the crawler-specific `SurrealOutput` integration. Add feature-combination checks for:

- no features;
- `surrealdb` without Servo;
- `embeddings` without Servo;
- Servo alone;
- all features.

---

### 7. `concurrency` does not provide concurrent crawling or batching

Both loops acquire a semaphore permit and then immediately await one fetch while holding a single `&mut BrowserSession`. No next page starts until the current page finishes. The semaphore therefore provides no useful concurrency.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="84-121" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/batch.rs" lines="29-47" />

This is constrained by the deliberate process-wide Servo singleton, not merely a missing `tokio::spawn`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/mod.rs" lines="20-27" />

Concurrent MCP requests have a related problem: when one session owns the engine, another session returns “already in use” rather than waiting for it.

**Required fix:** either:

- explicitly make concurrency `1` and remove the misleading option; or
- redesign around supported worker processes/engine instances.

For MCP, serialize access through an asynchronous queue or mutex rather than returning an incidental singleton-contention error.

---

### 8. The browser engine busy-spins and its restart policy is ineffective for long jobs

The engine loop repeatedly calls `spin_event_loop()` and `yield_now()` without blocking or sleeping. The waker sets an atomic flag, but nothing reads that flag. Because the engine lives for the process lifetime, an idle long-lived MCP server can consume CPU continuously.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/engine.rs" lines="239-251" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/engine.rs" lines="425-435" />

The health restart logic runs only when constructing a `BrowserSession`. Crawl and batch construct one session and reuse it for the entire job, so page-count, uptime, memory, and consecutive-failure thresholds do not trigger an in-job restart. The crawler merely logs health every 50 pages.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/mod.rs" lines="63-102" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="91-95" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="137-140" />

**Required fix:** replace the idle spin with blocking/condition-based command waiting and a functioning waker. Evaluate restart conditions after navigation failures and at job checkpoints, with tests that cross each threshold.

---

### 9. Discovered link topology is never persisted by real crawls

`DbClient::insert_discovered` exists, but its only call is a database unit test. Production crawling retains only `links_found: usize`, and `SurrealOutput` persists pages and chunks—not edges.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="50-63" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="49-76" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="148-171" />

As a result, the advertised graph relation and `group_stats.link_count` will remain empty for normal crawls.

**Required fix:** carry actual source/target/anchor data into persistence and insert relations after the relevant page IDs are known. Test a multi-page crawl and assert its relation count and endpoints.

---

## Additional correctness and maintainability findings

| Area | Finding |
|---|---|
| **MCP destructive operations** | `db_reset` and `db_reset_all` execute immediately. Descriptions merely recommend CLI use; they do not enforce confirmation. This contradicts the architecture matrix saying destructive DB operations are unsupported through MCP. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-mcp/src/handler.rs" lines="270-292" /> <ref_snippet file="/home/james/Projects/VibeEye/ARCHITECTURE.md" lines="223-233" /> |
| **MCP startup** | The SurrealDB-backed MCP path connects and selects a namespace/database but does not run `bootstrap()`, unlike CLI setup. Fresh databases therefore skip migrations. `server.start()` errors are printed and then converted into process success. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-mcp/src/main.rs" lines="38-49" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-mcp/src/main.rs" lines="60-68" /> |
| **Unsafe defaults** | Without a config file, crawl depth and page count are unlimited, while the README says defaults are depth 2 and 100 pages. `--max-pages 0` stops immediately rather than meaning unlimited. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/commands.rs" lines="388-405" /> <ref_snippet file="/home/james/Projects/VibeEye/README.md" lines="159-171" /> |
| **Ignored or fail-open configuration** | Unknown content formats silently become Markdown; an explicitly named missing config file silently becomes defaults; `BrowseInput.wait_until` is unused; `--embed` without SurrealDB can silently do nothing. Prefer typed enums and validation errors. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/tools/extract.rs" lines="63-82" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/config/crawl.rs" lines="145-164" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/tools/browse.rs" lines="11-18" /> |
| **Unicode search panic** | Search snippets use byte lengths and lowercase-derived offsets to slice the original UTF-8 string. Non-ASCII content can split a character boundary and panic; lowercasing can also change byte offsets. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="31-49" /> |
| **Cross-group search ambiguity** | Hybrid candidate scores and context expansion are keyed by URL rather than page record ID. Ungrouped searches with the same URL in multiple groups can mix scores and expanded chunks. Expansion also performs one sequential query per result. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="473-505" /> |
| **Incomplete reset** | Chunk deletion during `reset_group`/`reset_all` is compiled only with `embeddings`. A SurrealDB-only build can therefore leave existing chunk data behind. Multi-table reset is also not transactional. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/client.rs" lines="62-93" /> |
| **Origin and robots semantics** | “Same origin” compares only scheme and host, ignoring port. Robots rules are fetched once for the seed origin and reused for other origins when cross-origin crawling is enabled; the constructed origin also drops the seed port. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/links.rs" lines="85-97" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="71-84" /> |
| **Duplicate fetching and timeout drift** | Crawl performs a separate Reqwest GET to discover redirects before Servo fetches the same page. This doubles requests and can produce differing responses. Servo also has a hard-coded 15-second navigation timeout independent of the configured outer timeout, with no engine-command cancellation. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/tools/common.rs" lines="19-35" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/engine.rs" lines="328-339" /> |
| **Output fidelity** | `local_storage` is present in `CrawlResult` but absent from `PageRecord`, directory files, and manifests. Structured metadata is stored by SurrealDB but omitted from export. The output sinks therefore do not represent equivalent crawl data. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="50-63" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/models.rs" lines="5-26" /> |
| **Help-tree schema** | `takes_value` is set to `!arg.is_positional()`, which is true for every option, including boolean flags. This weakens the machine-readable interface intended for agents. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/help_tree.rs" lines="440-458" /> |
| **Error taxonomy** | Despite a unified error type, many I/O, output, semaphore, and timeout failures are converted into `InvalidInput(String)` or `anyhow` strings, losing sources and making programmatic handling difficult. <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-core/src/error.rs" lines="3-38" /> <ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/output.rs" lines="24-44" /> |
| **Documentation drift** | Servo is identified as 0.8.0 in Cargo, 0.7.0 in the README badge, and 0.1.0 in other docs/user-agent strings. The “single code path/parity” claim also covers only browser tools; DB tools remain separately defined and dispatched. <ref_snippet file="/home/james/Projects/VibeEye/Cargo.toml" lines="29-33" /> <ref_snippet file="/home/james/Projects/VibeEye/README.md" lines="7-12" /> <ref_snippet file="/home/james/Projects/VibeEye/ARCHITECTURE.md" lines="148-184" /> |

---

## Dependency quality

`cargo audit` scanned 1,163 locked dependencies and reported:

- **16 vulnerability advisories**
- **24 allowed warnings**, including unmaintained, unsound, and yanked crates

Examples include `h2 0.4.14`, `quinn-proto 0.11.14`, `libsqlite3-sys 0.36.0`, `libz-sys 1.1.28`, `webpki-roots 1.0.7`, and multiple `zstd-*` advisories.

<ref_snippet file="/home/james/Projects/VibeEye/Cargo.lock" lines="3275-3279" />
<ref_snippet file="/home/james/Projects/VibeEye/Cargo.lock" lines="6698-6702" />
<ref_snippet file="/home/james/Projects/VibeEye/Cargo.lock" lines="13477-13481" />

These are mostly transitive dependencies and are **not automatically proof of exploitability in VibeEye**. They still need feature-specific reachability triage and an upgrade plan. CI currently has no audit step.

---

## Interpreting the CRAP report correctly

The supplied report has **23 of 355 functions above threshold 60**, but its coverage information is incomplete. With `missing = "pessimistic"`, uncovered functions receive essentially the `CC² + CC` penalty. That explains scores such as 420 for CC 20 and 272 for CC 16.

<ref_snippet file="/home/james/Projects/VibeEye/.cargo-crap.toml" lines="14-22" />

It is therefore wrong to conclude that every listed function has no tests anywhere. For example, `EmbeddingProvider::embed_batch` has meaningful local HTTP tests, but they are feature-gated and absent from the supplied coverage run.

### Recommended treatment of the worst functions

| Function | Assessment |
|---|---|
| `batch_command` — CRAP 420 | Mostly argument adaptation, format selection, and output setup. Introduce a command-options struct and share output construction with crawl, but fix runtime correctness first. |
| `crawl::run` — CRAP 272 | A real orchestration hotspot. The output supervision and error semantics need redesign before cosmetic decomposition. |
| `style_text` — CRAP 156 | Small, pure presentation logic. It needs table-driven emphasis/color tests more than an aggressive refactor. |
| `EmbeddingProvider::embed_batch` — CRAP 132 | Important protocol boundary. Add response count/dimension validation, distinguish permanent from transient failures, cap error bodies, and test retry behavior. |
| `dispatch_db` / `db_command` | Straightforward dispatch matches. Splitting them solely to reduce CRAP would likely hurt clarity. |
| `insert_pages_batch` | Repetitive placeholder/binding construction is worth simplifying, but it is lower risk than the persistence and export defects. |

Generate fresh coverage per supported feature matrix before using CRAP as a quality gate. The current `.cargo-crap.toml` comments are also stale relative to the listed hotspots.

---

## Verification results

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | **Passed** |
| `cargo clippy --workspace --all-targets --all-features -- -D warnings` | **Passed** |
| `cargo check -p vibeeye-app --no-default-features` | **Passed** |
| Default `vibeeye-app` + `vibeeye-core` tests | **12 passed** |
| `cargo test --workspace --all-features` with enlarged test stack | **167 passed across 11 suites** |
| App/core tests with `surrealdb,embeddings` but without Servo | **Failed to compile** due Servo-gated crawl imports |
| `cargo audit` | **Failed: 16 vulnerabilities**, plus 24 allowed warnings |

CI only runs the default app/core test suite. It does not run CLI/MCP tests or feature-specific database/embedding tests.

<ref_snippet file="/home/james/Projects/VibeEye/.github/workflows/ci.yml" lines="33-64" />

More importantly, the “end-to-end” crawl and navigation tests explicitly enable `VIBEYE_TEST_STUB`, so even the full-feature suite does not exercise real Servo navigation or lifecycle behavior.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/tests/crawl_e2e.rs" lines="1-16" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/tests/e2e_nav_test.rs" lines="1-14" />

The green suite is useful, but it lacks the scenarios most likely to catch the findings: multi-batch output, sink failures, cross-group interactions, malformed embedding responses, >500 chunks, export/re-import, concurrent MCP calls, and actual Servo execution.

---

## What is already good

- The crate boundaries are understandable and mostly aligned with responsibility.
- `TypedTool`/`ToolAdapter` is a good approach for shared typed browser tools.
- Database values generally use bound parameters rather than direct query interpolation.
- Pure helpers for URL handling, robots parsing, metrics, config merging, and rendering are testable and often tested.
- Embedding tests use local TCP servers and injected retry delays rather than external services.
- Versioned embedded migrations and unique indexes show good persistence intent.
- Formatting and strict Clippy are clean, and the complete existing test suite passes.

These strengths are worth preserving while fixing the reliability problems.

---

## Recommended remediation order

1. **Add regression tests for the critical failures first**
   - 101-result directory output
   - failing output sink
   - short/inconsistent embedding responses
   - more than 500 chunks per page
   - two groups with different dimensions
   - full export/re-import/query round trip

2. **Make persistence truthful and non-destructive**
   - unique cumulative output naming
   - ordered single-writer output
   - propagated task and sink errors
   - transactional chunk replacement
   - no implicit global deletion
   - full-fidelity export format

3. **Correct public contracts**
   - generated MCP commands
   - destructive-operation confirmation
   - format/default validation
   - reset semantics
   - Unicode-safe snippets and page-ID-based hybrid expansion

4. **Repair the feature matrix and CI**
   - compile supported combinations independently
   - run all existing test suites in CI
   - add real-Servo smoke tests in a controlled job
   - add coverage and `cargo audit`

5. **Redesign browser concurrency and lifecycle**
   - remove fake semaphore concurrency
   - eliminate idle busy-spinning
   - implement functioning cancellation/wakeups
   - enforce restart checks during long jobs

6. **Only then reduce CRAP/complexity and reconcile documentation**

The key principle is: **do not refactor around the current behavior until tests define which behavior is actually intended.**
