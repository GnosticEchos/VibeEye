## Crawl pipeline: actual implementation

At a high level, the implemented pipeline is:

```text
CLI/configuration
  → seed queue construction
  → sequential BFS loop
  → browser capture
  → validation
  → link discovery/enqueue
  → content extraction
  → batched output fan-out
  → optional SurrealDB persistence
  → optional chunking/embedding
```

The Mermaid diagrams below represent **current code behavior**, including places where that differs from the CLI documentation.

### 1. Setup, output selection, and queue construction

```mermaid
flowchart TD
    A["vibe-eye crawl START_URL"] --> B["Load TOML<br/>--config FILE or default crawl.toml"]
    B --> C["Resolve profile for START_URL<br/>global → domain → subdomain"]
    C --> D{"--devtools?"}

    D -->|Yes| E["Set VIBEYE_DEVTOOLS=1"]
    D -->|No| F["Continue"]
    E --> F

    F --> G["Read --urls-file if supplied<br/>ignore empty lines and comments"]
    G --> H["Build independent output sink list"]

    H --> I["--surrealdb<br/>Connect + select namespace/database + bootstrap<br/>Group from profile or derived from START_URL"]
    H --> J["--output-urls FILE<br/>Add URL-list sink"]
    H --> K["-o DIR or profile.output<br/>Add directory sink"]
    H --> L{"No sinks selected?"}

    L -->|Yes| M["Add stdout JSON Lines sink"]
    L -->|No| N["Use selected sinks only<br/>Do not add stdout"]

    I --> O["Enter crawl::run"]
    J --> O
    K --> O
    M --> O
    N --> O

    O --> P{"--sitemap true?"}
    P -->|Yes| Q["Fetch START_URL/sitemap.xml<br/>Normalize and deduplicate URLs<br/>Queue them at depth 0"]
    P -->|No| R{"URLs supplied by --urls-file?"}
    Q --> R

    R -->|Yes| S["Queue file URLs only<br/>START_URL is not automatically included"]
    R -->|No| T["Queue START_URL at depth 0"]

    S --> U{"--respect-robots true?"}
    T --> U

    U -->|Yes| V["Fetch robots.txt<br/>from START_URL origin"]
    U -->|No| W["Use allow-all robots policy"]

    V --> X["Create one BrowserSession"]
    W --> X

    X --> Y{"Another queued URL?"}
    Y -->|No| Z["Emit final buffered results<br/>Await background emitters<br/>Close session"]
    Y -->|Yes| AA{"max-pages reached?"}

    AA -->|Yes| Z
    AA -->|No| AB{"Depth exceeds max-depth<br/>or robots blocks path?"}

    AB -->|Yes| Y
    AB -->|No| AC["Apply per-host delay<br/>--requests-per-second"]
    AC --> AD["Acquire semaphore permit<br/>--concurrency"]
    AD --> AE["Process one page<br/>See per-page diagram"]
    AE --> AF["Record success or error<br/>Both count toward max-pages"]
    AF --> AG{"50 results buffered?"}

    AG -->|Yes| AH["Spawn background output task<br/>Maximum two concurrent emit tasks"]
    AG -->|No| Y
    AH --> Y

    Z --> AI["Return from crawl<br/>CLI calls clean_exit"]
```

### Built-in defaults represented in this flow

| Option | Current default/behavior |
|---|---|
| `--max-depth` | Unlimited |
| `--max-pages` | Unlimited; counts successful and failed page attempts |
| `--max-discovered-urls` | Unlimited |
| `-f, --format` | Markdown; unknown strings also fall back to Markdown |
| `--respect-robots` | `false` |
| `--requests-per-second` | `2.0` per hostname |
| `--concurrency` | `4`, but page fetching remains sequential |
| `--same-origin` | `true`; compares scheme and hostname, not port |
| `--timeout` | 15 seconds around the crawl capture operation |
| `--sitemap` | `false` |
| SPA settle time | Hard-coded to 2000 ms for crawl |
| Output | Stdout only if no other sink is selected |

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/commands.rs" lines="348-405" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="70-177" />

---

### 2. Per-page processing and persistence

```mermaid
flowchart TD
    A["crawl_one_page URL + depth"] --> B["Apply outer timeout<br/>--timeout"]
    B --> C["Reqwest GET to resolve redirects"]
    C --> D["BrowserSession::navigate"]
    D --> E["Read HTTP status through JavaScript<br/>Missing or invalid status becomes 200"]
    E --> F{"Fetch error<br/>or status >= 400?"}

    F -->|Yes| Z["Build error CrawlResult"]
    F -->|No| G["Capture HTML"]

    G --> H{"HTML contains &lt;script?"}
    H -->|Yes| I["Settle SPA<br/>Up to 3 iterations<br/>Scroll and compare document height<br/>Total budget 2000 ms"]
    H -->|No| J["Continue"]
    I --> J

    J --> K["Capture localStorage<br/>Extract title<br/>Read final browser URL"]
    K --> L{"PageValidator accepts page?"}

    L -->|No| Z
    L -->|Yes| M["Extract raw HTML links<br/>and live DOM links"]

    M --> N{"DOM links > 2 × raw links<br/>AND DOM links > 5?"}
    N -->|Yes| O["Use rendered DOM links"]
    N -->|No| P["Use raw HTML links"]

    O --> Q{"max-depth set<br/>and current depth >= limit?"}
    P --> Q

    Q -->|Yes| R["Do not enqueue discovered links"]
    Q -->|No| S["For each discovered link"]

    S --> T{"same-origin enabled<br/>and different scheme/host?"}
    T -->|Yes| U["Discard link"]
    T -->|No| V["Normalize URL"]

    U --> V
    V --> W{"Already visited<br/>or max-discovered-urls reached?"}
    W -->|Yes| X["Do not enqueue"]
    W -->|No| Y["Mark visited<br/>Enqueue at depth + 1"]

    R --> AA["Extract JSON-LD and Open Graph metadata"]
    X --> AA
    Y --> AA

    AA --> AB{"--format"}
    AB -->|html| AC["Return original HTML"]
    AB -->|text| AD["Clean noise elements<br/>Strip tags and collapse whitespace"]
    AB -->|markdown| AE["Clean noise elements<br/>Convert to Markdown<br/>Remove navigation/analytics remnants"]

    AC --> AF["Build successful CrawlResult"]
    AD --> AF
    AE --> AF
    Z --> AF

    AF --> AG["Fan out results to selected sinks"]

    AG --> AH["Stdout<br/>All results, including errors"]
    AG --> AI["Directory<br/>Page content + manifest"]
    AG --> AJ["URL list<br/>Successful crawled page URLs only"]
    AG --> AK["SurrealDB<br/>Successful results only"]

    AK --> AL["Upsert page records"]
    AL --> AM{"--embed enabled<br/>and embedding config present?"}

    AM -->|No| AN["Finish without embeddings"]
    AM -->|Yes| AO["Chunk eligible non-empty content<br/>Respect chunk size and overlap<br/>Cap at 1000 chunks per page"]

    AO --> AP["Probe up to 50 embeddings<br/>Detect dimension and ensure HNSW index"]
    AP --> AQ["Embed batches of 100<br/>Concurrent according to embed_concurrency"]
    AQ --> AR["Group chunks by page<br/>Delete previous page chunks<br/>Insert new chunk records"]
    AR --> AN
```

The link-selection and extraction logic lives here:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="470-559" />

The sink and embedding fan-out lives here:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/output.rs" lines="24-98" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/output.rs" lines="79-132" />

---

## Important current-behavior callouts

### 1. `--urls-file` replaces the positional seed; it does not append to it

The queue chooses either the supplied file URLs or `opts.url`:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="180-215" />

However, the positional `START_URL` still controls:

- configuration-profile resolution;
- the base URL for same-origin filtering;
- robots.txt origin;
- sitemap location;
- derived SurrealDB group.

So this command:

```bash
vibe-eye crawl https://example.com --urls-file other-urls.txt
```

does **not** necessarily crawl `https://example.com`, but `example.com` still influences several policies for the URLs in the file.

### 2. TOML `max_depth` and `max_pages` are currently ignored

`CrawlProfile` defines `max_depth` and `max_pages`, but `build_crawl_options` assigns these fields directly from the CLI arguments without falling back to the profile:

```rust
CrawlOptions {
    max_depth,
    max_pages,
    max_discovered_urls,
    // Other fields do use profile fallbacks...
}
```

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/commands.rs" lines="358-405" />

Therefore, a config containing:

```toml
[global]
max_depth = 2
max_pages = 100
```

does not enforce those limits unless corresponding CLI flags are also supplied.

### 3. `--output-urls` means “successfully crawled URLs,” not all discovered URLs

`UrlListOutput` iterates over emitted `CrawlResult`s and skips errors. Links that were discovered but remained queued, exceeded a limit, or were rejected by robots are never written.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/output.rs" lines="24-45" />

### 4. Page concurrency and embedding concurrency are different

- Page fetching in crawl and batch is currently sequential despite `--concurrency`.
- Embedding uses spawned tasks and a semaphore, so `embed_concurrency` does provide concurrent HTTP embedding requests.

### 5. SurrealDB persistence is not a complete copy of `CrawlResult`

SurrealDB stores successful pages and optional chunks, but currently does not persist:

- failed crawl results;
- `local_storage`;
- discovered-link edges.

Stdout retains the most complete `CrawlResult` representation.

### 6. Existing review findings sit directly on this path

The diagram also contains the previously identified risk points:

- every 50 results, directory filenames and the manifest restart;
- background crawl output failures are only logged;
- embedding failures can still produce overall success;
- dimension changes can clear chunks globally;
- discovered pages are counted, but graph relations are not stored.

Those should be fixed before treating this pipeline as a reliable ingestion workflow.

---

# Crawl versus batch: reuse and duplication

## Short answer

**There is substantial reuse at the extraction, output, browser-primitive, and embedding layers, but page capture and CLI setup are significantly duplicated.**

Batch is not simply:

```text
crawl with link discovery disabled
```

It is a separate fetch loop with overlapping code and several behavior differences.

## Shared code already used well

| Shared component | Used by crawl | Used by batch |
|---|---:|---:|
| `read_seed_urls` in CLI | Yes | Yes |
| `BrowserSession` navigation/JS/HTML primitives | Yes | Yes |
| `PageCapture` | Yes | Yes |
| `extraction::extract` | Yes, through `extract_and_build` | Yes, through `extract_and_build` |
| `CrawlResult` | Yes | Yes |
| `CrawlOutput` trait | Yes | Yes |
| `StdoutOutput`, `DirectoryOutput`, `SurrealOutput` | Yes | Yes |
| SurrealDB page insertion and complete embedding pipeline | Yes | Yes |

The strongest reuse point is `extract_and_build`: both pipelines convert a `PageCapture` into a `CrawlResult` through the same extraction path.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="522-559" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/batch.rs" lines="84-105" />

## Duplicated or divergent code

| Concern | Crawl | Batch |
|---|---|---|
| Main page capture | Private `crawl::do_fetch` | Separate `batch::do_fetch` |
| HTTP-status JavaScript | Duplicated | Nearly identical copy |
| localStorage JavaScript | Duplicated | Nearly identical copy |
| Redirect resolution | Reqwest preflight GET | Not performed |
| SPA settling | Calls `BrowserSession::settle_and_get_html` | Duplicates it as `settle_and_recapture` |
| Page validation | Status, soft-404, minimum length, noindex | Not performed |
| Structured metadata | JSON-LD + Open Graph | Always `None` |
| Link discovery | Raw/DOM comparison + BFS enqueue | None, intentionally |
| Rate limiting | Per hostname | None |
| Robots handling | Optional | None |
| Error-result construction | Private crawl helper | Separate batch helper |
| Output iteration | Private crawl `emit_results` | Nearly identical batch `emit_results` |
| Output scheduling | Background tasks every 50 | Synchronous emission every 50 |
| Format parsing | Shared crawl resolver with profile fallback | Separate inline match |
| SurrealDB namespace/database | Configurable through profile | Hard-coded `vibeeye` / `crawl` |
| Group | Profile override or derived | `--group` required with `--surrealdb` |
| Embedding configuration | Resolved profile, possibly domain-specific | Loads global embedding config directly |
| `--settle-ms` | Not exposed; fixed at 2000 | Exposed, default 2000 |

Crawl’s duplicated capture path:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/mod.rs" lines="278-360" />

Batch’s parallel implementation:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/batch.rs" lines="84-197" />

Batch’s settle helper duplicates the existing browser method:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/mod.rs" lines="258-290" />

The CLI also duplicates format, output, and database setup:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/commands.rs" lines="237-312" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-cli/src/commands.rs" lines="408-473" />

## There is also a third capture implementation

`navigate`, `snapshot`, and `extract` use `tools::common::navigate_and_capture`, which repeats another subset of navigation, redirect resolution, settling, and title extraction.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/tools/common.rs" lines="38-77" />

So the current structure is effectively:

```text
crawl ───────────────→ crawl::do_fetch ─────────┐
batch ───────────────→ batch::do_fetch ─────────┤
navigate/snapshot/ ──→ navigate_and_capture ────┤
extract                                         │
                                                ▼
                                        BrowserSession
```

This means fixes to status handling, timeout behavior, redirect handling, settling, or localStorage currently need to be made in multiple places.

---

## Recommended reuse boundary

I would **not** combine crawl and batch into one larger function with more boolean flags. Their policies are legitimately different.

Instead, extract the common **page-capture mechanism**:

```rust
pub struct CaptureOptions {
    pub timeout: Duration,
    pub settle_time: Duration,
    pub resolve_redirects: bool,
    pub capture_local_storage: bool,
}

pub async fn capture_page(
    session: &mut BrowserSession,
    url: &str,
    options: &CaptureOptions,
) -> Result<PageCapture>;
```

That one function should own:

- redirect resolution;
- navigation;
- HTTP-status capture;
- HTML capture;
- SPA settling through `BrowserSession`;
- title and final-URL capture;
- optional localStorage capture;
- timeout/error conversion.

Then keep policy in the callers:

```text
crawl
  → capture_page
  → validate
  → discover/enqueue links
  → extract metadata
  → extract_and_build
  → BFS/output scheduling

batch
  → capture_page
  → extract_and_build
  → simple iteration/output scheduling

navigate/snapshot/extract
  → capture_page
  → tool-specific response construction
```

Also consolidate:

- `error_result`;
- `emit_results`;
- content-format parsing and extension selection;
- output-list construction;
- SurrealDB connection/bootstrap setup.

Finally, write down which behavior differences are **intentional policy**—for example, whether batch should skip validation and rate limiting—and which are merely drift caused by duplication. That gives you a clean shared mechanism without forcing crawl and batch to have identical semantics.
