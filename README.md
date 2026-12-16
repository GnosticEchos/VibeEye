<div align="center">

# VibeEye

**Headless browser for agentic content extraction — built on Servo**

Give your AI agents clean, current information from any public web page.

[![Rust](https://img.shields.io/badge/rust-1.88+-dea584.svg)](https://www.rust-lang.org)
[![Servo](https://img.shields.io/badge/servo-0.9.0-orange)](https://servo.org)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](https://github.com/GnosticEchos/VibeEye)
[![Built with](https://img.shields.io/badge/built%20with-SurrealDB-ff00a0)](https://surrealdb.com)

</div>

---

## Why VibeEye?

LLM agents are only as good as the information they can access. VibeEye bridges the gap between the live web and your AI agents:

- **Feed agents timely documentation** — `vibe-eye extract https://docs.example.com/api -f text` pipes clean, stripped content straight into an agent's context window
- **Build searchable knowledge bases** — crawl documentation sites, chunk pages semantically, embed them, and query with BM25 + vector hybrid search
- **No Chromium tax** — built on [Servo](https://servo.org/), the Rust-native browser engine. No Playwright, no Puppeteer, no Chrome dependency
- **Agent-native** — ships with an [MCP server](#mcp-server) that exposes every capability as tools any MCP-compatible agent host (Claude Desktop, Cursor, etc.) can call directly

### Use cases

| Scenario | Command | Why VibeEye? |
|----------|---------|-------------|
| Agent needs up-to-date docs | `extract https://docs.rs/serde/latest/serde/ -f text` | Clean text — no nav bars, no ads, no scripts |
| Build a searchable knowledge base | `crawl https://doc.rust-lang.org/book --surrealdb --embed` | Full BFS crawl → chunk → embed → hybrid search pipeline |
| Feed agent a spec from a live URL | `extract https://example.com/rfc -f markdown` | Strips noise, returns clean Markdown for context |
| Batch process many URLs | `batch urls.txt --surrealdb --group docs` | Concurrent fetch with shared DB output |
| Agent queries your knowledge base | MCP `db_hybrid` tool | BM25 pre-filter + vector rerank — best of both worlds |

---

## Features

- **Real browser engine** — Servo renders JavaScript, handles SPAs (crates.io, docs.rs), and settles dynamic content. No headless Chrome required.
- **Structured extraction** — Markdown, HTML, or plain text with automatic JSON-LD / Open Graph metadata capture.
- **BFS web crawling** — Configurable depth, page limits, rate limiting, same-origin restrictions, sitemap pre-seeding, and robots.txt compliance.
- **SPA auto-detection** — Compares raw HTML link count vs live DOM link count; if DOM has significantly more, uses rendered links for BFS discovery.
- **Semantic chunking** — Heading-aware text splitting that preserves document hierarchy (e.g., `["Title", "Section A", "Subsection"]`).
- **SurrealDB persistence** — Store pages, links, and chunks with BM25 full-text + HNSW vector indexes.
- **Hybrid search** — BM25 keyword search, k-NN vector similarity, or two-phase hybrid (BM25 pre-filter → vector rerank with context expansion).
- **Embedding-optional** — All extraction and crawling works without SurrealDB or an embedding server. Just `cargo build --release` and go.
- **Multi-endpoint embedding** — Round-robin load balancing across multiple embedding servers (Ollama, llama.cpp, FLM NPU).
- **MCP server** — Expose 12 tools to MCP-compatible agents via stdio transport (10 without embeddings).
- **Batch processing** — Fetch a list of URLs in parallel without BFS link discovery.
- **Configurable output** — Stdout (JSON Lines), directory (files + manifest), or SurrealDB — or all three simultaneously.
- **Help-tree introspection** — `--help-tree` generates a machine-readable JSON capability map for autonomous agents.
- **Language-aware crawling** — `allowed_languages` drops localized duplicates (`/ja/`, `/es/`, `/zh-cn/`) before the HTTP probe when a known locale path is present, and still verifies header/body signals after the probe. Base-language matching (`en-US` → `en`) with country-code aliases (`cn`→`zh`, `dk`→`da`).
- **Document & archive extraction** — PDF, Office, spreadsheets, and zip/tar/7z text via the [xberg](https://crates.io/crates/xberg) Rust core (`xberg-extract` feature). No OCR/ONNX/LLM runtime; text-based documents only.
- **MIME-aware capture** — text-family bodies (Markdown, JSON, XML, plain text) bypass the browser entirely; CSS/JS/media/fonts are never persisted; ambiguous headers are sniffed with [Magika](https://github.com/google/magika).
- **In-process embeddings** — optional fastembed CPU backend (`fastembed-embed`) alongside OpenAI-compatible endpoints — no embedding server required.
- **Anti-bot interstitial rejection** — Netlify/Cloudflare challenge pages (served with HTTP 200) are detected by content signature and dropped instead of polluting the corpus.
- **Provenance & context expansion** — every search hit carries `crawled_at`; hybrid results expand to the complete heading section (not just adjacent chunks).

---

## Quick Start

### Prerequisites

- **Rust 1.88+** (`rustup upgrade` if needed) — the `xberg-extract` feature needs a newer toolchain (1.99+)
- **SurrealDB** (optional) — standalone server, or use embedded SurrealKV (`surrealkv://`)
- **Embedding server** (optional) — Ollama, llama.cpp, or FLM for semantic search. Or skip it entirely with the in-process `fastembed-embed` backend.
- **Magika CLI** (optional) — `magika` on `PATH` enables content sniffing for responses with missing/generic `Content-Type`. Without it those bodies fall back to browser rendering; set `VIBEYE_MAGIKA=off` to disable explicitly.

> **No built-in authentication.** Only publicly accessible content is supported. Pages behind logins cannot be crawled.

### Install

> **Setting up a native Linux desktop/workstation?** See [**INSTALL.md**](INSTALL.md) for a complete non-container guide covering `~/.local/bin` installation, `systemd --user` services for SurrealDB and Ollama (`qwen3-embedding:0.6b`), and end-to-end verification.

```bash
git clone https://github.com/GnosticEchos/VibeEye.git
cd VibeEye

# Minimal build — no database, no embeddings
cargo build --release

# With SurrealDB support
cargo build --release --features surrealdb

# Full — SurrealDB + embeddings
cargo build --release --features "surrealdb embeddings"

# The binary is `vibe-eye`
./target/release/vibe-eye --help
```

### Build features

| Feature | Adds | Notes |
|---------|------|-------|
| `servo` | Browser engine (default) | Required for JS rendering |
| `surrealdb` | Persistence + `db query` | Also `db list/status/audit/retry-urls/reset/import/export` |
| `embeddings` | Embedding pipeline, `db vector` / `db hybrid` | Needs a provider (endpoint or fastembed) |
| `fastembed-embed` | In-process CPU embeddings | Implies `embeddings`; downloads weights on first use |
| `xberg-extract` | PDF/Office/spreadsheet/archive text extraction | Toolchain 1.99+; no OCR |
| `spider-crawl` | `--engine spider` (HTTP-first prototype) | No JS rendering |

Typical "everything" build:

```bash
cargo build --release --features "surrealdb embeddings fastembed-embed xberg-extract spider-crawl"
```

### Try it in 30 seconds

No database, no config file — just clean content:

```bash
# Extract a documentation page as clean Markdown
./target/release/vibe-eye extract https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html

# Extract as plain text (best for feeding into LLM context)
./target/release/vibe-eye extract https://surrealdb.com/docs/learn/querying/concepts-and-guides/bulk-operations-and-data-import -f text

# Snapshot (URL, title, body text, raw HTML)
./target/release/vibe-eye snapshot https://example.com

# Navigate and settle a JS-heavy SPA
./target/release/vibe-eye navigate https://crates.io/crates/serde
```

---

## CLI Reference

### Top-level commands

| Command | Description |
|---------|-------------|
| `navigate <url>` | Browse to a URL and return JSON metadata (title, etc.). Good for quick JS rendering checks. |
| `snapshot <url>` | Full page capture: URL, title, body text, raw HTML. |
| `extract <url>` | Extract clean content in your choice of format. **The workhorse for feeding agents.** |
| `batch <file>` | Fetch a list of URLs (one per line) in parallel. No BFS, no link discovery. |
| `crawl <url>` | Full BFS crawl from a seed URL. Discovers and processes linked pages. |
| `import <source>` | Import crawl data (`.surql` file, output directory, or flat text) into SurrealDB. |
| `export <target>` | Export SurrealDB group data as SurQL statements. |
| `db <subcommand>` | Database management and search. |

### Global flags

| Flag | Description |
|------|-------------|
| `-v, --verbose` | Enable DEBUG-level tracing output |
| `--help-tree` | Print a recursive, machine-readable command map (supports JSON output, depth limiting, theme configuration) |
| `-L, --tree-depth <N>` | Limit help-tree recursion depth |
| `-I, --tree-ignore <LABEL>` | Exclude subtrees from help-tree output |
| `-a, --tree-all` | Include hidden subcommands |
| `--tree-output <text|json>` | Help-tree output format |
| `--tree-style <rich>` | Tree styling mode (uses ANSI bold/italic + colour) |
| `--tree-color <auto>` | Colour mode (auto = ANSI colours only on TTY) |

### `extract` — the daily driver

```bash
vibe-eye extract <URL> [options]

Options:
  -f, --format <FORMAT>  Output format: markdown (default), html, or text
```

Extracts and cleans page content. Automatically:
- Strips navigation, ads, scripts, styles, SVGs, headers, footers
- Extracts JSON-LD + Open Graph metadata (included as YAML frontmatter)
- Converts HTML to clean Markdown (markdown format)
- Returns plain text for LLM context windows (text format)
- Preserves raw HTML structure (html format)

**Best practice for LLM agents:** use `-f text` — it produces the cleanest output with the smallest token count.

### `crawl` — full site ingestion

```bash
vibe-eye crawl <URL> [options]

Options:
  --config <FILE>             Custom TOML config path
  --max-depth <N>             Maximum BFS depth (omit for unlimited)
  --max-pages <N>             Max pages (omit for unlimited)
  --max-discovered-urls <N>   Cap on discovered URLs (omit for unlimited)
  -f, --format <FORMAT>       Output format
  -o, --output <DIR>          Directory output (files + manifest.json)
  --urls-file <FILE>          Additional seed URLs (one per line; `-` for stdin)
  --output-urls <FILE>        Append discovered URLs to a text file
  --respect-robots <bool>     Respect robots.txt (default: true)
  --requests-per-second <N>   Rate limit per host (default: 2.0)
  --same-origin <bool>        Stay on same origin (default: true)
  --timeout <SECONDS>         Per-page timeout (default: 15)
  --sitemap <bool>            Pre-seed queue from sitemap.xml (default: false)
  --engine <servo|spider>     Crawl engine (default: servo; spider needs spider-crawl)
  --exclude <PATTERN>         Exclude URLs (repeatable). Bare = substring on
                              path+query; prefixes: `glob:`, `re:`, `host:`
  --surrealdb                 Persist to SurrealDB
  --embed                     Generate embeddings (requires --surrealdb)
  --devtools                  Enable DevTools server (random port, set VIBEYE_DEVTOOLS=1)
```

> **There is no default page/depth limit.** Omit `--max-pages`/`--max-depth` (or the config keys) and the crawl runs until the queue is exhausted — which on a large site can mean tens of thousands of pages. Set a limit for exploratory crawls.

The crawl engine:
1. **Resolves** the seed URL and builds the initial queue — optionally pre-seeded from `sitemap.xml`. Sitemap entries may live on subdomains of the seed host (a sitemap is the site's own declaration of where its content lives); unrelated hosts are still rejected under `same_origin`.
2. **Loads** robots.txt if `--respect-robots`
3. **BFS loop**: pops URLs, checks depth/robots/max_pages, rate-limits per host
4. **Per page**: locale-path policy gate (before the probe) → HTTP probe → **language policy gate** (rejects non-allowed header/body languages before any render) → content-type routing (verbatim text bypasses the browser; documents go to xberg; CSS/JS/media/fonts are skipped) → navigates → checks HTTP status → settles if `<script>` detected → captures HTML + localStorage → validates (rejects 4xx/5xx, soft-404s, `noindex`, bot-challenge interstitials) → auto-detects SPA → extracts structured metadata (JSON-LD, Open Graph) → distills content
5. **Emits** results to all configured output sinks in batches of 50

### `batch` — targeted URL fetching

```bash
vibe-eye batch <FILE> [options]

Options:
  -f, --format <FORMAT>       Output format
  -o, --output <DIR>          Directory output
  --timeout <SECONDS>         Per-page timeout (default: 15)
  --settle-ms <MS>            SPA settle time in ms (default: 2000)
  --surrealdb                 Persist to SurrealDB
  --group <GROUP>             Crawl group name (required with --surrealdb)
  --embed                     Generate embeddings (requires --surrealdb)
```

Like `crawl` but no link discovery — processes exactly the URLs you provide. Use `-` for stdin to pipe URLs.

### `db` — search and manage

```bash
vibe-eye db list                                          # List all crawl groups
vibe-eye db status <group>                                # Page/chunk counts for a group
vibe-eye db audit <group>                                  # Compact Markdown corpus audit
vibe-eye db audit <group> -l 200 -f json                  # Detailed audit report
vibe-eye db audit <group> --emit-config --domain example.com
vibe-eye db audit <group> --failure-category bot-challenge --failure-urls
vibe-eye db retry-urls <group> --category bot-challenge -l 50
vibe-eye db prune-attempts <group> --older-than-days 30 --yes
vibe-eye db reindex <group> --url <url>                 # Force one page to be re-chunked
vibe-eye db query "<query>" -g <group> -l 10 -f json     # BM25 full-text search
vibe-eye db vector "<query>" -g <group> -l 10 -f json    # Vector similarity search
vibe-eye db hybrid "<query>" -g <group> -l 10 -f json    # Hybrid search (BM25 + vector)
vibe-eye db reset <group>                                 # Delete all data for a group
vibe-eye db reset-all --yes                              # Delete everything
```

**Output formats** (for audit/query/vector/hybrid): `json`, `table`, `markdown`. Audit defaults to `markdown`; search commands default to `json`.

**Search types:**

| Type | Description | Requires |
|------|-------------|----------|
| `query` | BM25 full-text with snippet highlighting | `surrealdb` |
| `vector` | Cosine similarity k-NN search | `surrealdb` + `embeddings` |
| `hybrid` | BM25 pre-filter → vector rerank → adjacent-chunk context expansion | `surrealdb` + `embeddings` |

Hybrid search is the most powerful: it first finds candidate pages via BM25 keyword search, then reranks their chunks by vector similarity, and finally expands results with adjacent chunks for richer context.

---

## MCP Server

VibeEye includes a standards-compliant MCP server (`vibeeye-mcp`) that exposes all capabilities as tools any MCP-compatible agent host can call.

### Running the MCP server

```json
{
  "mcpServers": {
    "vibeeye": {
      "command": "/path/to/vibe-eye-mcp",
      "args": []
    }
  }
}
```

Or with SurrealDB and embeddings:

```json
{
  "mcpServers": {
    "vibeeye": {
      "command": "/path/to/vibe-eye-mcp",
      "env": {
        "VIBEYE_DB_URL": "ws://user:pass@127.0.0.1:8099"
      }
    }
  }
}
```

### Available tools (13 total)

**Always available:**

| Tool | Input | Returns |
|------|-------|---------|
| `browser_navigate` | `url`, `wait_until?` | `success`, `current_url`, `title` |
| `browser_snapshot` | `url` | `url`, `title`, `body_text`, `html` |
| `browser_extract` | `url`, `format?` (default: markdown) | `url`, `content`, `format`, `title` |

**With `surrealdb` feature:**

| Tool | Input | Returns |
|------|-------|---------|
| `db_query` | `query`, `group?`, `limit?` (10) | BM25 search results |
| `db_list` | (none) | All crawl group names |
| `db_status` | `group` | Page/chunk/link counts |
| `crawl` | `url`, `max_depth?` (3), `max_pages?` (100), `group?`, `surrealdb?` (true), `embed?` (false) | Crawl summary + group name |
| `db_export` | `group`, `target_path` | Confirmation |
| `db_import` | `group`, `source_path` | Confirmation |
| `db_reset` | `group` | Confirmation |
| `db_reset_all` | (none) | Confirmation |

**With `embeddings` feature:**

| Tool | Input | Returns |
|------|-------|---------|
| `db_vector` | `query`, `group?`, `limit?` (10) | Vector similarity results |
| `db_hybrid` | `query`, `group?`, `limit?` (10), `bm25_limit?` (50) | Hybrid search results |

> **Safety:** Destructive operations (`db_reset`, `db_reset_all`) include warnings in their tool descriptions recommending CLI use instead to prevent accidental data loss during agent sessions.

---

## Configuration

### Config file location

`~/.config/vibe-eye/crawl.toml` (or custom path via `--config`)

### Merge order

```
[global] → [domain."example.com"] → [subdomain."docs.example.com"]
```

More-specific sections override less-specific ones. Every field is optional.

### Example

```toml
[global]
max_depth = 2
max_pages = 100
format = "markdown"
timeout = 15
same_origin = true
respect_robots = true
requests_per_second = 2.0
sitemap = true

# Language policy (omit allowed_languages for no filtering)
default_language = "en"
allowed_languages = "en, es, dk, cn, fr"

# SurrealDB (optional)
db_url = "surrealkv://~/.local/share/vibe-eye/db"
surrealdb_ns = "vibeeye"
surrealdb_db = "crawl"

[global.embeddings]
provider = "openai-compatible"
endpoint = "http://localhost:11434/v1/embeddings"
model = "nomic-embed-text"
chunk_size = 512
chunk_overlap = 50
embed_concurrency = 4

# CLI help-tree theming
[cli.help_tree.command]
style = "bold"
color = "#7ee7e6"

[cli.help_tree.description]
style = "italic"
color = "#90a2af"

# Per-domain overrides
[domain."surrealdb.com"]
max_depth = 3
respect_robots = true

[subdomain."docs.surrealdb.com"]
max_depth = 5
sitemap = true
```

> Full annotated reference: [`crawl.example.toml`](crawl.example.toml).

### Language policy

Localized sites publish every page under N locale prefixes, so an unfiltered crawl grows the corpus ~N× and ranking competes with near-duplicate translations. Known locale path segments are rejected before the HTTP probe; pages without a recognized locale segment still use the response header, `<html lang>`, and `default_language` signals.

```toml
default_language  = "en"                  # assumed when a page declares none
allowed_languages = "en, es, dk, cn, fr"  # or "all" (default) for no filtering
```

| Aspect | Behaviour |
|--------|-----------|
| Signals | `Content-Language` header → `<html lang>` (first 8 KiB) → `default_language` |
| Matching | Base language only: `en-US`→`en`, `zh-CN`→`zh`. Regions are **not** distinguished (`zh-cn` also allows `zh-tw`) |
| Aliases | `cn`→`zh`, `dk`→`da`, `jp`→`ja`, `kr`→`ko`, `tw`/`hk`→`zh`, `br`→`pt`, `gr`→`el`, `il`→`he`, `us`/`gb`→`en`. `uk` stays **Ukrainian** (real ISO 639-1) |
| Cost | Rejected pages cost **one HTTP probe** — no render, chunk, embed, or write. Runs before the freshness check |
| Undeclared pages | Judged as `default_language`. If that default is outside the allowlist, every undeclared page is skipped — a warning is logged at startup |
| Invalid tags | Warned about and ignored; a list with no valid tags disables filtering (never over-filters) |
| Reporting | Skips are emitted as `filtered` results with a `filter_reason`; they are not counted as errors. Use `RUST_LOG=vibeeye_app=debug` to see reasons live |

Applies to both crawl engines. The `batch` command (explicit URL list) does not apply the policy.

### URL exclusions

Noisy URL classes (per-version changelogs, locale mirrors, pagination traps) are cheapest to drop **before** the fetch:

```bash
vibe-eye crawl https://tauri.app/ --exclude '/release/' --exclude 're:^/v[0-9]+\.'
```

```toml
[global]
exclude = ["glob:**/changelog/**"]   # everywhere

[domain."tauri.app"]
exclude = ["/release/"]               # repeat site: remembered
```

| Form | Matched against | Semantics |
|------|-----------------|-----------|
| `foo` | path + query | literal substring |
| `glob:foo` | path + query | globset full match (`*` stops at `/`, `**` crosses) |
| `re:foo` | path + query | regex search (anchor with `^`/`$` yourself) |
| `host:foo` | host | exact host **or any subdomain** (dot-boundary, so `host:tauri.app` never matches `eviltauri.app`) |

- **Queue-time, pre-fetch** — an excluded URL costs no request, render, chunk, embed, or write. On `tauri.app`, `--exclude '/release/'` dropped 3,076 sitemap entries before a single fetch.
- **Union merge** across `global` → `domain` → `subdomain`, plus any `--exclude` flags. A domain adds to what it inherits; it cannot drop inherited rules.
- **Non-host rules never see the scheme or host**, so a full-URL pattern like `https://cdn.example.com/` can never match — use `host:`.
- **Seeds are exempt** — a seed you pass explicitly is crawled even if it matches (a warning is logged), so an over-broad rule can't silently produce an empty crawl.
- **Invalid patterns fail fast** — a bad glob/regex aborts before the crawl starts rather than silently over- or under-filtering.
- The `--engine spider` driver applies rules after its fetch (spider exposes only an exact-URL blacklist), so excluded pages still cost one request there.

### Corpus audit

`db audit` is a read-only Phase 2 report for finding noisy URL families before changing crawl rules. Markdown is the default so the report stays compact; JSON retains the full findings and signals:

```bash
vibe-eye db audit tauri_app
vibe-eye db audit tauri_app -l 200 -f json
vibe-eye db audit tauri_app --failure-category bot-challenge --failure-urls
```

The report separates:

- **Actionable** findings: stored pages or chunks that may need a policy change or exclusion rule.
- **Filtered**: intentional policy skips such as language, robots, URL-rule, and non-content filtering. These do not receive redundant rules.
- **Diagnostics**: crawler/validator failures such as bot challenges and 404s. These do not become exclusion candidates.

Actionable findings include stored-page, stored-chunk, and rejected-URL counts, a recommended action, and optional fallback rules in the same `exclude` syntax documented above. Failure URL lists are opt-in with `--failure-urls`; `--failure-category` limits the diagnostic output to one category.

The command only reads `page`, `chunk`, `crawl_url`, and `discovered`; it does not delete rows, apply rules, or change crawler configuration. Suggested rules are validated but remain advisory.

### Audit config snippets

`--emit-config` prints a TOML snippet grouped by scope. Without `--domain`, rules are emitted under exact `[subdomain."host"]` tables. With `--domain`, rules shared by that domain and its subdomains are emitted under `[domain."domain"]`:

```bash
vibe-eye db audit tauri_app --emit-config --domain tauri.app
vibe-eye db audit tauri_app --emit-config --domain tauri.app --include-review-rules
```

Only fallback rules are emitted by default. Broad segment, template, and asset suggestions require `--include-review-rules`. The output is a snippet to merge into existing `exclude` arrays; it never edits the config file.

### Retry URLs

`db retry-urls` is a read-only selector for failed `crawl_url` rows:

```bash
vibe-eye db retry-urls tauri_app --category bot-challenge -l 50
vibe-eye db retry-urls tauri_app --category bot-challenge -l 50 -o retry.txt
```

The integrated retry crawl uses the selected URLs as explicit seeds, disables sitemap/link expansion, and records a new attempt:

```bash
vibe-eye crawl --config ~/.config/vibe-eye/crawl.toml \
  --retry-group tauri_app --retry-category bot-challenge --retry-limit 50 \
  --surrealdb --embed https://tauri.app/
```

Language-policy failures cannot be retried. Every crawl attempt is retained in `crawl_url_attempt`, including requested and final URLs, so a successful retry does not erase the original failure diagnostics. Redirect ghosts are removed from current `crawl_url` state while remaining in attempt history.

If embedding fails after a page was persisted, mark it for a forced re-chunk and re-crawl it:

```bash
vibe-eye db reindex surrealdb_com --url https://surrealdb.com/docs/llms-full.txt
```

### Environment variables

| Variable | Purpose | Default |
|----------|---------|---------|
| `VIBEYE_DB_URL` | Overrides `db_url` | config value |
| `VIBEYE_SERVO_DATA_DIR` | Servo profile / IndexedDB / CacheStorage location | `~/.local/share/vibe-eye/servo` (disposable) |
| `FASTEMBED_CACHE_DIR` | fastembed model-weight cache | `./.fastembed_cache` (CWD-relative) |
| `VIBEYE_MAGIKA` | `off` disables content sniffing | enabled if `magika` is on `PATH` |
| `VIBEYE_DEVTOOLS` | `1` enables the Servo DevTools server | off |
| `VIBEYE_TEST_STUB` | Stub browser backend for tests | off |
| `VIBEYE_EXPERIMENTAL_PREFS` | Opt into experimental Servo preferences | off |
| `RUST_LOG` | Tracing filter, overrides the CLI's per-crate default | `off,…=info` (`-v` → debug) |

### Database URL formats

| Scheme | Description |
|--------|-------------|
| `ws://user:pass@host:port` | Remote SurrealDB (WebSocket) |
| `surrealkv:///path/to/db` | Embedded SurrealKV (file-based, no server needed) |
| `mem://` | In-memory (ephemeral, for testing) |

Default: `surrealkv://~/.local/share/vibe-eye/db`

The `VIBEYE_DB_URL` environment variable overrides the config file value.

### Embedding endpoints

Supports any OpenAI-compatible `/v1/embeddings` API:

```toml
# Single endpoint
endpoint = "http://localhost:11434/v1/embeddings"

# Multi-endpoint round-robin (load balancing)
endpoints = [
    "http://localhost:7680/v1/embeddings",
    "http://localhost:7681/v1/embeddings",
]
```

Tested with: Ollama, llama.cpp, FLM (AMD NPU), OpenAI API.

### In-process embeddings (fastembed)

No embedding server needed — build with `fastembed-embed` and point the provider at fastembed:

```toml
[global.embeddings]
provider = "fastembed"              # aliases: "local", "candle"
model = "BAAI/bge-base-en-v1.5"     # 768-d, absolute position embeddings
dimensions = 768
context_window = 512
```

- **CPU-only** (Candle backend). Weights download on first use into `FASTEMBED_CACHE_DIR`.
- The backend is `bert-text`, which requires **absolute** position embeddings. ALiBi models (jina-v2/v3) and NomicBert models (nomic-v1.5, arctic-embed-m-long) fail with an actionable error message rather than a cryptic tensor error.
- bge retrieval models get the query instruction prefix applied automatically.
- Long-context 768-d alternatives are limited — serve those over an OpenAI-compatible endpoint instead.

### Subprocess embeddings (osmos-embed)

No embedding server and no in-process ML runtime: VibeEye can supervise a local
`embed-osmos` / `embed-vulkan` child over stdin/stdout. Build with the
`embeddings` feature (no extra feature needed):

```toml
[global.embeddings]
provider = "subprocess"            # aliases: "osmos", "embed"
binary = "embed-osmos"             # PATH name or absolute path
model = "decision"                 # alias sent in each request
args = [                           # opaque to VibeEye; framing flags are refused
  "--tokenizer", "/opt/osmos/models/qwen3-embedding-0.6b/tokenizer.json",
  "--model", "decision=/opt/osmos/models/qwen3-embedding-0.6b/Qwen3-Embedding-0.6B-Q8_0.gguf",
]
context_window = 32768
dimensions = 1024                 # must match the model (decision 1024, research 2560)
query_instruction = "Instruct: Given a web search query, retrieve relevant passages that answer the query\nQuery: "
chunk_size = 512
embed_concurrency = 4
# startup_timeout_ms = 10000
# request_timeout_ms = 60000
# max_restarts = 3
```

Optional role routing:

```toml
[global.embeddings.roles]
document = "research"
query = "research"   # must match document
route = "decision"   # classification/routing only
```

- The child is spawned lazily, kept resident, restarted with backoff on failure,
  and killed on shutdown. One request is written, one response read.
- `query_instruction` is model-specific and applied to queries only, never to
  documents (Qwen3-Embedding shown; bge uses
  "Represent this sentence for searching relevant passages: "). Leave it unset
  for models that need no instruction.
- `binary` must be on `PATH` or absolute; models and `tokenizer.json` are not
  managed by VibeEye.
- Deployment: install the binary system-wide (e.g. `/usr/local/bin/embed-osmos`),
  keep GGUFs under a stable directory (e.g. `/opt/osmos/models/`), and make sure
  the user running VibeEye can read them. No service unit is needed: VibeEye owns
  the child process.
- Full contract: [`docs/SUBPROCESS_EMBEDDINGS.md`](docs/SUBPROCESS_EMBEDDINGS.md).

### Embedding dimension handling

VibeEye auto-detects the embedding vector dimension from the first API response
and stores it alongside every chunk. If you switch embedding models (e.g., from
768-dim `nomic-embed-text` to 3584-dim `nomic-embed-code`), the dimension filter
ensures vector queries only compare against chunks with matching dimensions:

- **Auto-detection** — The first embedding batch probes the endpoint and logs the
  dimension. Set `dimensions` in config to skip the probe.
- **Dimension-scoped queries** — All `db vector` and `db hybrid` queries include a
  `dimensions = $dimension` filter, preventing `vector::similarity::cosine()` from
  crashing on mismatched vectors.
- **Coexistence** — Same-dimension chunks can coexist, but vectors from incompatible
  models are not semantically interchangeable. A dimension change is rejected because
  the HNSW index is global; explicitly reset/reindex the affected data first.

---

## Architecture

```
┌─────────────────────────────────────────────────────────┐
│                        CLI (vibe-eye)                    │
│  navigate │ snapshot │ extract │ batch │ crawl │ db     │
└──────────────────────┬──────────────────────────────────┘
                       │
┌──────────────────────▼──────────────────────────────────┐
│               MCP Server (vibeeye-mcp)                   │
│   12 tools exposed to AI agents via stdio transport     │
└──────────────────────┬──────────────────────────────────┘
                       │
┌──────────────────────▼──────────────────────────────────┐
│               vibeeye-app (shared library)               │
│                                                          │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌─────────┐ │
│  │ Browser  │  │  Crawl   │  │Extraction│  │    DB   │ │
│  │ Session  │  │  Engine  │  │ Pipeline │  │  Client │ │
│  └────┬─────┘  └────┬─────┘  └────┬─────┘  └────┬────┘ │
│       │             │             │             │      │
│  ┌────▼─────┐  ┌────▼─────┐  ┌────▼─────┐  ┌────▼────┐│
│  │  Chunk   │  │  Embed   │  │  Config  │  │  Output ││
│  │          │  │ Provider  │  │  Loader  │  │  Sinks  ││
│  └──────────┘  └──────────┘  └──────────┘  └─────────┘│
└──────────────────────┬──────────────────────────────────┘
                       │
┌──────────────────────▼──────────────────────────────────┐
│              Servo Engine (dedicated thread)             │
│  ┌──────────────┐  ┌──────────────┐  ┌───────────────┐ │
│  │   Navigate   │  │    Eval JS   │  │   DevTools    │ │
│  │   + Settle   │  │  + DOM Query │  │   Server      │ │
│  └──────────────┘  └──────────────┘  └───────────────┘ │
│  Comm: mpsc + oneshot channels                           │
└──────────────────────┬──────────────────────────────────┘
                       │
┌──────────────────────▼──────────────────────────────────┐
│                   SurrealDB                              │
│  ┌──────────┐  ┌──────────┐  ┌──────────┐  ┌─────────┐│
│  │   page   │  │discovered│  │  chunk   │  │db_meta  ││
│  │  SCHEMA  │  │ RELATION │  │ vector + │  │ key-val ││
│  │  FULL    │  │          │  │ BM25 idx │  │         ││
│  └──────────┘  └──────────┘  └──────────┘  └─────────┘│
└─────────────────────────────────────────────────────────┘
```

### Crawl pipeline

```
URL ──► Navigate ──► Load? ──► Script? ──► Settle ──► Extract ──► Persist
                │         │          │             │           │
            Timeout    Partial   No (static)   Scroll-      Stdout /
            fallback   content                 settle loop  Dir / DB
```

### SPA auto-detection

```
Raw HTML <a> count vs Live DOM <a> count

DOM > 2x raw AND DOM > 5  ──► Use rendered DOM links (SPA detected)
Otherwise                  ──► Use raw HTML links (static site)
```

### Workspace crates

| Crate | Purpose | Dependencies |
|-------|---------|-------------|
| **vibeeye-core** | Domain types (`ContentFormat`, `Viewport`, `RenderedBuffer`, `VibeError`) | serde, thiserror, chrono |
| **vibeeye-app** | Browser session, crawl engine, extraction, chunking, embeddings, SurrealDB client | Servo, surrealdb, scraper, tokio |
| **vibeeye-cli** | `vibe-eye` binary with clap CLI + help-tree introspection | clap, comfy-table, indicatif |
| **vibeeye-mcp** | MCP server exposing 12 tools via stdio transport (10 without embeddings) | rmcp, schemars |

### Thin UI design pattern

CLI and MCP are both thin wrappers around the same shared library (`vibeeye-app`).
Browser tools use the shared `ToolRegistry`; database and embedding operations call
the shared `DbClient` and embedding APIs directly.

```
┌─────────────────────────────────────────────────────────────┐
│                     vibeeye-app (shared lib)                │
│  BrowseTool │ SnapshotTool │ ExtractTool │ crawl::run      │
│  db::DbClient │ chunk::Chunker │ embed::EmbeddingProvider  │
└────────────────────────┬────────────────────────────────────┘
                         │ imports                         
              ┌──────────┴──────────┐
              ▼                     ▼
┌──────────────────┐   ┌────────────────────────┐
│   vibeeye-cli    │   │    vibeeye-mcp          │
│  (vibe-eye bin)  │   │  (MCP stdio server)    │
│                  │   │                         │
│  clap dispatch   │   │  rmcp dispatch          │
│  → commands.rs   │   │  → server.rs            │
└──────────────────┘   └────────────────────────┘
```

**Browser-tool parity is enforced by a test.** The [`parity_test`](crates/vibeeye-cli/tests/parity_test.rs)
verifies that `vibe-eye --help-tree -f json` maps the browser commands to the shared
`ToolRegistry`. MCP's `tools/list` is generated by rmcp from its annotated methods;
database and embedding tools call the shared app APIs directly.

This means:
- **Shared implementation** — browser behavior and database/embedding operations live in
  `vibeeye-app`, while each UI owns its transport and tool registration.
- **One code path to maintain** — bug fixes and improvements land in `vibeeye-app` and
  are available to both interfaces.
- **Feature gates stay consistent** — the `surrealdb` and `embeddings` features gate
  the same code in CLI, MCP, and library builds.
---

## How It Works

### Browser engine

VibeEye runs a single Servo browser engine on a dedicated OS thread (`"servo-engine"`). All interactions happen via a command channel pattern:

```rust
enum EngineCommand {
    Navigate { url, respond: oneshot::Sender<Result<…>> },
    GetHtml { respond },
    EvalJs { script, respond },
    GetDomLinks { respond },
    Shutdown,
}
```

The engine thread loops: `servo.spin_event_loop()` → `try_recv(command)` → handle. Sessions are acquired from a process-wide singleton pool (`OnceLock<Mutex<Option<ServoEngine>>>`) and returned on drop.

### Content extraction

1. Noise elements removed via `scraper` CSS selectors (`script`, `style`, `nav`, `header`, `footer`, `svg`, `nav`, `.sidebar`, `#toc`, etc.)
2. HTML parsed and cleaned
3. Output format applied: Markdown (via `html-to-markdown-rs`), plain text (tag-stripped), or raw HTML
4. Structured metadata extracted: JSON-LD (`<script type="application/ld+json">`) + Open Graph meta tags

### Capture routing

Every response is classified before anything expensive happens:

| Body kind | Examples | Handling |
|-----------|----------|----------|
| **Render** | HTML, unknown types | Full Servo navigation + settle |
| **Verbatim** | Markdown, JSON, XML, plain text, CSV | Body used as-is — browser bypassed entirely |
| **Extract** | PDF, DOCX/XLSX/PPTX, ODT, EPUB, RTF, zip/tar/7z/gzip | xberg extracts text from the probe bytes; result flows through the normal Markdown → chunk → embed pipeline. Archive members are emitted under their path as `##` headings |
| **Skip** | CSS, JS, images, fonts, audio/video, wasm | Never rendered or persisted |

Ambiguous responses (no `Content-Type`, or `application/octet-stream`) are sniffed with Magika and routed by detected group and confidence. Without the `xberg-extract` feature, document bodies are skipped.

### Semantic chunking

For embedding, pages are split into chunks using heading-aware segmentation:

1. Split Markdown by `#`, `##`, `###` heading boundaries, tracking the heading path (e.g., `["Installation", "Linux", "Docker"]`)
2. Chunks exceeding the target token count are recursively split at paragraph → sentence → word → character boundaries
3. Overlap tokens preserved between adjacent chunks for context continuity

### Hybrid search

Two-phase retrieval:
1. **BM25 pre-filter** — full-text search across all chunks to find candidate pages (fast, keyword-relevant)
2. **KNN rerank** — vector similarity search only on chunks from candidate pages (precision, semantically relevant)
3. **Section-complete expansion** — each top result is expanded to its **complete heading section** (not merely adjacent chunks), with ±1/±2-chunk fallbacks and a 24,000-character cap. Overlapping chunk text is de-duplicated.

Every result carries provenance: `page_url`, `heading_path`, `crawled_at` (when the source was last verified), plus `bm25_score` and `vector_distance`.

---

## Comparison to alternatives

| | VibeEye | Playwright | Headless Chrome | curl + htmlq |
|---|---|---|---|---|
| **Language** | Rust | Node.js/Python | — | Shell |
| **Browser engine** | Servo (Rust) | Chromium (Blink) | Blink | None |
| **JS rendering** | ✅ Servo + SpiderMonkey | ✅ Full Chromium | ✅ Full Chromium | ❌ |
| **SPA auto-detection** | ✅ Built-in | ❌ Manual | ❌ Manual | ❌ |
| **Crawl + extract** | ✅ Built-in | ❌ Manual setup | ❌ Manual setup | ❌ |
| **Vector storage** | ✅ SurrealDB | ❌ | ❌ | ❌ |
| **Hybrid search** | ✅ BM25 + vector | ❌ | ❌ | ❌ |
| **MCP server** | ✅ Built-in | ❌ | ❌ | ❌ |
| **No Chrome dep** | ✅ | ❌ | ❌ | ✅ |
| **No DB mode** | ✅ Standalone | ✅ Standalone | ✅ Standalone | ✅ |
| **Agent-ready** | ✅ extract + MCP | ⚠️ Requires wrapper | ⚠️ Requires wrapper | ⚠️ Requires wrapper |

---

## Known limitations

- **Authentication:** No built-in support for login forms, cookies, or session-based auth. Only public pages.
- **Servo alpha quality:** Servo 0.9.0 is pre-1.0. Some sites may render differently than Chromium. The engine decouples WebGL from default features, eliminating headless WebGL panics. SpiderMonkey has a global mutex destructor that can segfault on normal process exit — VibeEye mitigates this with `libc::_exit(0)`.
- **SPA edge cases:** Some client-side routing patterns (Astro partial hydration, heavy WASM) may not settle properly.
- **Anti-bot protection:** Challenge interstitials (Netlify "verifying your connection", Cloudflare "checking your browser") are detected and dropped, but **not solved** — Servo 0.9.0 renders the Cloudflare challenge widget, but verification still does not pass. There is no interactive browser, and the probe and Servo have separate cookie jars. Challenge pages that pass as normal content still slip through; sites that hard-block (GitHub) yield 0 chunks, which is expected.
- **Memory:** A single Servo instance grows over long crawls (5–7 GB observed on 2,300+ pages). In-process restart is unsupported; under memory pressure VibeEye performs a bounded soft reset (drops the active WebView, clears HTTP cache and cookies) and continues. That is a mitigation, not a restart, so the box still needs headroom for big crawls.
- **Document extraction:** Text-based PDFs/Office files only — no OCR, so scanned/image-only documents yield no text and are skipped.
- **Embedding concurrency:** FLM on AMD NPU is single-threaded — set `embed_concurrency = 1` to avoid lockups.
- **CPU embeddings:** The fastembed backend is CPU-only; large crawls are embedding-bound (a 77k-chunk crawl took ~1h54m on 32 cores).

### Known issues

Bugs and planned work are tracked in [GitHub Issues](https://github.com/GnosticEchos/VibeEye/issues).
[`known_issues.md`](known_issues.md) summarizes the notable limitations above.

---

## Development

### Building

```bash
# Minimal build
cargo build

# DB + embeddings
cargo build --features "surrealdb embeddings"

# Everything (in-process embeddings, document extraction, spider engine)
cargo build --release --features "surrealdb embeddings fastembed-embed xberg-extract spider-crawl"
```

### Testing

Tests use a stub backend (no real Servo engine) activated by the `VIBEYE_TEST_STUB` environment variable:

```bash
# Whole workspace, every feature (the canonical command)
cargo test --workspace --all-features

# Specific test suite
cargo test -p vibeeye-app --test crawl_e2e --features surrealdb
```

Network-dependent tests are opt-in:

| Variable | Test |
|----------|------|
| `VIBEYE_XBERG_TEST=1` | Live PDF/archive extraction through xberg |
| `VIBEYE_FASTEMBED_TEST=1` | Live fastembed inference (downloads weights) |

### Code quality gates

```bash
cargo fmt --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features
```

### Project principles

- **No Chromium** — Servo only. No Playwright, Puppeteer, or WebKit dependencies.
- **Unified Tool pattern** — Every CLI command implements the `TypedTool` trait for capability reflection and execution.
- **Headless first** — Zero X11/Wayland dependencies.
- **Thin interface** — Browser logic and interface handlers are strictly separated.

---

## License

Licensed under either of:

- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)
- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)

at your option.

---

## Project layout

```
vibeeye/
├── Cargo.toml                    # Workspace root
├── README.md                     # This file
├── INSTALL.md                    # Native Linux (non-container) installation & systemd guide
├── ARCHITECTURE.md               # System architecture, pipeline flows, contracts
├── crawl.example.toml            # Example config with all options documented
├── known_issues.md               # Known bugs and investigation notes
├── rules.md                      # Development guidelines and principles
│
├── crates/
│   ├── vibeeye-core/             # Domain types (Viewport, ContentFormat, VibeError)
│   ├── vibeeye-app/              # Core library: browser, crawl, extraction, DB, embeddings
│   │   └── src/
│   │       ├── browser/          # Servo engine wrapper + BrowserSession
│   │       ├── crawl/            # BFS engine, links, language policy, output sinks, validation
│   │       ├── config/           # Hierarchical TOML config loader
│   │       ├── db/               # SurrealDB client, migrations, CRUD, import/export, search
│   │       ├── extraction/       # Content cleaning and format conversion
│   │       ├── chunk/            # Heading-aware semantic chunking
│   │       ├── embed/            # Embedding providers (OpenAI-compatible HTTP + fastembed)
│   │       └── tools/            # Browse/Snapshot/Extract, MIME routing, Magika sniff, xberg assets
│   ├── vibeeye-cli/              # CLI binary with clap + help-tree introspection
│   └── vibeeye-mcp/              # MCP server (12 tools over stdio)
│
├── tests/                        # Integration tests
├── output_testing/               # Crawl output test data
└── surreal_server/               # SurrealDB server config
```
