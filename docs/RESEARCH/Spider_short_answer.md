## Short answer

**For bulk `crawl` and `batch` navigation, yes—Spider is a strong candidate. For VibeEye as a whole, no.**

The best architecture is likely:

```text
Spider
  sitemap recursion + BFS + HTTP fetching + retries + bounded concurrency
       ↓
VibeEye
  validation → extraction → output → chunking → embeddings → SurrealDB/search
       ↓
Servo fallback
  only for pages that genuinely need browser rendering
```

Replacing only `BrowserSession::navigate` would not be enough. Spider’s greatest value is as the **traversal and fetch engine**, not just a different `get_html()` implementation.

---

## Why Spider fits the problems we just proved

| Observed VibeEye problem | What Spider provides |
|---|---|
| Root sitemap index is not recursively expanded | Distinguishes URL entries from nested sitemap entries and queues nested sitemaps |
| Servo returns an empty root while static HTML has full content | HTTP-first crawling does not require browser rendering |
| `--concurrency` currently executes serially | Real task spawning and configurable concurrency limits |
| Crawl behavior depends on Servo lifecycle/health | No browser engine needed for static pages |
| Extensive BFS/rate-limit/retry work remains | Existing crawling infrastructure rather than maintaining it internally |
| Large sitemap crawls need streaming | Page subscriptions rather than requiring every page in memory |

Spider’s sitemap handling is the relevant model: `SiteMapEntity::Url` becomes a page fetch, while `SiteMapEntity::SiteMap` is pushed back onto the sitemap queue.

<ref_snippet file="/home/james/clones/spider/spider/src/website.rs" lines="13115-13260" />

It also has public controls for page limits, concurrency limits, depth, robots support, delay, and request timeout.

<ref_snippet file="/home/james/clones/spider/spider/src/website.rs" lines="13374-13401" />
<ref_snippet file="/home/james/clones/spider/spider/src/configuration.rs" lines="1718-1729" />

The local crate is **MIT-licensed**, version `2.54.0`.

<ref_snippet file="/home/james/clones/spider/spider/Cargo.toml" lines="1-16" />
<ref_snippet file="/home/james/clones/spider/LICENSE" lines="1-21" />

---

## What Spider will not fix

Adopting it would not address the most dangerous parts of VibeEye:

- the false-positive `noindex` validator;
- directory output overwriting;
- swallowed output and SurrealDB statement errors;
- chunk uniqueness and transactional replacement;
- global embedding-dimension deletion;
- broken export/re-import;
- reset semantics;
- MCP command generation;
- CLI configuration fallbacks and error reporting.

Those belong to VibeEye policy and persistence, not Spider.

In particular, **do not replace VibeEye validation with Spider output and assume the crawl is correct**. Continue validating `PageCapture` locally, beginning with the fixed robots-meta parser.

---

## The main product decision: HTTP-first versus browser-first

VibeEye currently advertises:

> “No Chromium tax — built on Servo”

<ref_snippet file="/home/james/Projects/VibeEye/README.md" lines="18-25" />

Spider supports an HTTP-first smart mode, but its `smart` feature enables `chrome` and `chrome_intercept`.

<ref_snippet file="/home/james/clones/spider/spider/Cargo.toml" lines="297-313" />

Therefore:

### Option A: Spider HTTP + existing Servo fallback

**Recommended.**

- Use Spider’s static engine for most documents.
- Keep Servo for actual JS-dependent pages and single-page tools.
- No Chrome dependency.
- Preserves VibeEye’s browser identity while avoiding Servo for pages where it is worse than static HTTP.

This fits SurrealDB perfectly: static HTML already contains the full content and links, so Servo adds cost and loses data.

### Option B: Spider with `smart`/Chrome

- Potentially better browser compatibility than Servo.
- Real concurrency and established browser fallback behavior.
- Introduces a Chrome/headless-browser dependency and contradicts “No Chromium tax.”

Only choose this if retrieval reliability is more important than that product constraint.

### Option C: Stay with the current engine and patch it

Implement:

- recursive sitemap handling;
- static HTTP-first/fallback capture;
- proper robots parsing;
- real concurrency or remove the concurrency claim;
- better errors and logging.

That is a reasonable choice if VibeEye’s scope will remain narrow. But as more crawler requirements accumulate—retries, caching, adaptive concurrency, robots, sitemap indexes, browser fallback—you are effectively rebuilding Spider.

---

## Integration caveats

### 1. Spider’s sitemap crawl is not identical to VibeEye’s combined sitemap+BFS behavior

Spider documents its sitemap crawl as fetching the sitemap list, not continuing to recrawl every link found on those pages.

<ref_snippet file="/home/james/clones/spider/spider/src/website.rs" lines="12090-12108" />

Your second VibeEye run did both:

- 997 successful depth-0 pages;
- 713 additional pages discovered through BFS.

An integration must explicitly preserve that combined behavior rather than assuming `crawl_sitemap()` covers it.

### 2. Use streaming, not bulk page collection

Feed Spider’s page stream into VibeEye’s validation/extraction/output pipeline. Avoid collecting an entire domain into `Vec<Page>` before processing, especially with large HTML documents and embeddings.

Conceptually:

```text
Spider page stream
  → VibeEye PageCapture conversion
  → PageValidator
  → extract_and_build
  → ordered CrawlOutput batching
  → optional embedding
```

### 3. Spider’s default feature set is not trivial

Its default features include `basic`, platform optimizations, caching/disk/native-TLS-related functionality, and other infrastructure.

<ref_snippet file="/home/james/clones/spider/spider/Cargo.toml" lines="215-263" />

Evaluate:

```toml
spider = {
    version = "<pinned-release>",
    default-features = false,
    features = ["sync", "sitemap"]
}
```

The exact minimal set should be established by compiling and testing, not assumed. Compare dependency count, build time, binary size, and memory against the current Servo build.

Also pin a published release rather than the local repository’s HEAD, and review its changelog/API compatibility first.

### 4. Preserve VibeEye-specific capture behavior

Static Spider pages will not provide Servo-only data such as:

- `localStorage`;
- live DOM links;
- browser-specific final-page state;
- JavaScript-derived metadata.

Those should be optional capture capabilities, with the selected backend recorded for observability.

---

# Recommended evaluation path

## Phase 1: fix independent correctness bugs first

Do this before judging Spider:

- parse robots meta correctly;
- preserve per-URL fetch/validation errors;
- check SurrealDB statement responses;
- prevent duplicate/overwritten output.

Otherwise the A/B comparison will conflate engine differences with existing VibeEye bugs.

## Phase 2: prototype Spider behind a crawl-engine boundary

Use an interface conceptually like:

```rust
trait CrawlDriver {
    async fn stream_pages(
        &mut self,
        options: &CrawlOptions,
    ) -> Result<PageStream>;
}
```

Implement:

- existing VibeEye/Servo driver;
- Spider HTTP driver.

Keep `PageCapture`, validation, extraction, `CrawlResult`, and output sinks shared.

Do not expose Spider types outside the navigation adapter.

## Phase 3: run an A/B benchmark on the same fresh data

Use both:

- `https://surrealdb.com`
- `https://surrealdb.com/docs` plus the current seed file

Measure:

- canonical URL coverage;
- error count and error classifications;
- sitemap URLs discovered recursively;
- depth-1+ discovery;
- elapsed time and actual requests per second;
- peak RSS and CPU;
- static-versus-rendered fallback counts;
- extraction length/quality;
- output and embedding correctness.

Acceptance criteria should include:

- both root sitemap children expanded;
- no sitemap XML persisted as content;
- no empty-root discovery losses;
- better coverage than the current 1,692 shared URLs;
- genuine bounded concurrency;
- no new output or database failures.

## Phase 4: choose the default from evidence

A sensible final division would be:

| Command/path | Preferred engine |
|---|---|
| `crawl` | Spider HTTP-first, Servo fallback |
| `batch` | Spider HTTP-first, Servo fallback |
| `navigate`, `snapshot`, interactive browser tasks | Servo initially |
| JS-heavy pages | Servo, or Chrome only if explicitly enabled later |
| Extraction/chunking/embeddings/search | Existing VibeEye code |

---

## Bottom line

**Using Spider is justified if VibeEye is intended to become a reliable general-purpose domain crawler.** It would address several proven problems at once and reduce the amount of crawler infrastructure you maintain.

But the best move is **not “replace VibeEye with Spider.”** It is:

> **Use Spider for domain traversal and HTTP-first fetching, keep VibeEye’s extraction/retrieval pipeline, and retain Servo as a selective rendering backend.**

If you only want to fix SurrealDB crawling, a recursive sitemap parser plus static fallback is smaller. If you want robust crawling across many domains, Spider is the more sustainable path.
