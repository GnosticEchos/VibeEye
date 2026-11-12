# Hybrid search findings from the real corpus

The searches support adopting **page-level RRF**, but only after fixing crawl coverage and persistence correctness. They also confirm that the existing hybrid is useful—it is just not true independent hybrid retrieval.

## Query comparison

| Query | BM25-only | Current hybrid | Native `search::rrf()` | Interpretation |
|---|---|---|---|---|
| `WITH NOINDEX` | No results | No results | Not useful | Relevant pages were rejected during crawling. Retrieval fusion cannot recover missing source data. |
| `hybrid search reciprocal rank fusion` | Correct general area, but different ordering | Follows vector ranking | Better blended ranking | RRF combines lexical and semantic evidence instead of restricting vector results to BM25 pages. |
| `why are my filtered vector searches returning no results` | Ranks unrelated product/RAG pages first | Finds the correct filter article | Correct article first, followed by related vector-only and BM25-only pages | Strong evidence for independent retrieval followed by fusion. |
| `SELECT` | Mostly SDK-specific `select` methods | PHP/Mojo/Rust `select` methods | Not necessary to run | Shows why source coverage matters: the main SurrealQL SELECT page is absent because of the validator bug. |
| `vector::similarity::cosine` | First result is less direct; vector documentation follows | Sensible vector-function/index results | Not necessary to run | Current cascade already works reasonably for this query. |

## Most useful RRF result

For `hybrid search reciprocal rank fusion`, the current hybrid returned approximately:

1. `Hybrid search | Vector search | Database`
2. `Terminal hybrid vector + text search ... Ratatui`
3. `Hybrid search | Retrieve | Agent Memory`

Native page-level RRF returned:

1. **Hybrid search inside SurrealDB**
2. **Hybrid search | Retrieve | Agent Memory**
3. **Hybrid search | Vector search | Database**
4. `Terminal hybrid vector + text search ... Ratatui`
5. `New SurrealDB docs search with hybrid search and reranking`

That is a materially better blended result:

- BM25 had `Hybrid search inside SurrealDB` second.
- RRF promoted it to first because it had independent support from both retrieval paths.
- The RRF-specific and fusion-specific articles became visible instead of merely following the vector ordering.

For the filter query, RRF placed the correct article first with a much stronger fused score because it appeared in both lists. It then included related vector-only and BM25-only candidates—results the current cascade cannot produce together.

## What this changes—and does not change

### RRF is worth prototyping

Use page-level RRF as the first implementation:

```text
BM25 page IDs
  → ranked page list

Vector chunk results
  → aggregate best chunk per parent page
  → ranked page list

search::rrf()
  → best chunks and adjacent context for fused pages
```

Both lists must be sorted most-relevant-first:

- BM25 score descending;
- vector distance ascending.

After fusion, hydrate the selected page/chunk records and perform adjacent-chunk expansion. Avoid relying on merged branch fields for presentation without that hydration step.

### Current hybrid is not a failure

For the filter and cosine queries, the current BM25-gated vector rerank produced useful results. It can remain as a separate **cascade mode** if benchmarks show it is faster or more precise for some query classes.

The important distinction is:

```text
Current cascade:
  BM25 candidates → vector rerank only within those pages

RRF hybrid:
  independent BM25 + vector candidates → rank fusion
```

### RRF cannot fix ingestion

`WITH NOINDEX` returning no BM25 or current-hybrid results is an ingestion problem. The relevant pages were rejected by the false-positive robots validator.

Similarly, the primary SurrealQL `SELECT` reference page cannot rank because it is absent. RRF will not repair that.

### Vector `score` is distance

The observed values—roughly `0.12–0.21` in these searches—are cosine distances. Keep `vector_distance` for diagnostics. Use `rrf_score` only for fused ranking; do not normalize BM25 and vector scores manually.

---

# URL and crawl-job metadata

Your proposed metadata table is a strong fit, especially because `discovered_COUNT` is currently zero. I recommend separating **jobs, URL observations, and relations** instead of adding one table with every possible field.

## 1. `crawl_job`

One record per crawl invocation:

| Field | Purpose |
|---|---|
| `id` | Job identity |
| `group` | Logical crawl group |
| `seed_urls` | Original seed set |
| `backend` | Spider, Servo, or mixed |
| `config` | Effective crawl configuration snapshot |
| `started_at`, `finished_at` | Job timing |
| `status` | Running, completed, partial, failed |
| `pages_attempted`, `pages_succeeded`, `pages_failed` | Summary counts |
| `sitemaps_found`, `urls_discovered` | Discovery metrics |
| `error` | Job-level failure, if any |

This gives you a `job_id` to attach to every URL observation.

## 2. `crawl_url`

Current state of each URL within a job:

| Field | Purpose |
|---|---|
| `id` | Deterministic URL-observation identity |
| `job` | `record<crawl_job>` |
| `requested_url` | URL exactly as supplied/discovered |
| `normalized_url` | Deduplication key |
| `final_url` | Final URL after redirects |
| `page` | Optional link to accepted `page` record |
| `referer` | First or primary source page |
| `depth` | Discovery depth |
| `http_status` | Fetch result |
| `redirected` | Whether a redirect occurred |
| `redirect_chain` | Optional redirect history |
| `content_type` | HTML, XML, PDF, text, etc. |
| `content_hash` | Observed response/content fingerprint |
| `etag`, `last_modified` | Conditional-request support |
| `byte_length` | Response size |
| `fetch_backend` | Spider HTTP, Servo, fallback |
| `attempt_count` | Number of attempts |
| `first_seen_at`, `last_seen_at` | Discovery lifecycle |
| `fetched_at` | Last successful fetch |
| `error` | Fetch failure |
| `validation_error` | Validation rejection such as true `noindex` |
| `index_status` | Pending, skipped-unchanged, processed, embedded, failed |

The optional `page` link is important: rejected URLs can have full diagnostics without forcing them into the searchable `page` table.

## 3. `fetch_attempt` — optional but valuable

For the transient failures we observed, latest-state metadata alone is insufficient. An optional attempt table can preserve:

- job and URL;
- attempt number;
- timestamp and duration;
- HTTP status;
- backend;
- redirect destination;
- error;
- response hash.

This would have answered questions that the current crawl artifacts leave unresolved.

## 4. Keep `discovered` for many-to-many provenance

A URL can have multiple referers, so do not rely only on `crawl_url.referer`.

Use `crawl_url.referer` for the first/primary source and `discovered` for complete link topology:

```text
source page/URL → discovered → target page/URL
```

Add job/discovery metadata and anchor text as needed. This preserves both convenient lookup and complete graph provenance.

---

# Hashing unchanged pages

Yes—hashing is worthwhile for incremental crawling, but use it in layers.

## Recommended strategy

### 1. Conditional HTTP first

When available, use:

- `ETag` with `If-None-Match`;
- `Last-Modified` with `If-Modified-Since`.

This avoids downloading unchanged content at all and fits naturally with Spider’s HTTP backend.

### 2. Exact raw-response hash

Store a SHA-256 hash of the final raw response body:

```text
raw_hash = SHA256(raw response bytes)
```

If the hash is identical:

- update `last_seen_at`, `http_status`, and job metadata;
- do not re-extract, re-chunk, re-embed, or rewrite page chunks.

### 3. Optional normalized-content hash

Raw HTML can change because of timestamps, CSRF tokens, analytics, advertisements, or script ordering while the useful content remains unchanged.

A second hash over a documented canonical representation can help:

```text
normalized_hash = SHA256(canonical extracted content)
```

Define that representation carefully. Do not casually hash whichever Markdown the current extractor happens to emit without versioning it.

### 4. Include pipeline version in invalidation

An unchanged page may still need reprocessing if any of these change:

- extraction implementation/version;
- normalization rules;
- chunker settings;
- tokenizer;
- embedding model or dimensions;
- output schema.

A practical identity is therefore:

```text
content_hash + extractor_version + chunker_version + embedding_space
```

Do not use the content hash as the sole reason to skip processing when the processing pipeline itself changed.

## Where to store hashes

- `crawl_url.content_hash`: observed hash for a specific job/fetch.
- `page.content_hash`: current accepted content identity.
- Optional `page.normalized_hash`: semantic-content identity used by incremental processing.

Hashing should avoid redundant work, not suppress fresh metadata such as referer, job ID, redirect history, or last-seen timestamps.

---

# Future dimension-specific chunk tables

Your future idea is reasonable, but I would explicitly defer it for now.

For now:

- `embeddinggemma-2` at 768 dimensions is consistent across the corpus.
- The HNSW index reports ready with zero pending work.
- There is no immediate need for multiple chunk tables.

When multi-model support becomes a requirement, use an **`embedding_space` concept**, not dimensions alone:

```text
embedding_space
  ├── model
  ├── dimensions
  ├── distance metric
  ├── tokenizer/chunker version
  └── assigned crawl group(s)
```

A base domain/group could then be locked to one embedding space, with ingestion and queries routed accordingly.

Tables such as `chunk_768` and `chunk_1024` are possible, but dimensions alone are insufficient: two models with 768 dimensions still produce incompatible vector spaces.

Also define cross-group behavior then. Ungrouped KNN across multiple spaces should either be prohibited or explicitly fused after searching each space independently.

---

# Other metadata observations

- `discovered_COUNT = 0`: graph provenance is absent, strengthening the case for the new URL/job metadata model.
- `db_metadata_COUNT = 0`: the HNSW index is ready, but metadata used by `ensure_hnsw_index` is missing. A future index check could interpret this as first-time initialization and unnecessarily rebuild it. This belongs in the correctness plan.
- Current corpus is one consistent model/dimension, so it is a good baseline for the RRF and query-performance work.

# Bottom line for the upcoming comprehensive plan

The evidence now supports these priorities:

1. **Spider for traversal/link discovery**, with Servo as a selective rendering backend.
2. **Correctness first:** robots-meta parsing, output errors, statement checks, uniqueness, and reliable per-URL error records.
3. **Job/URL/attempt metadata** alongside the existing page/chunk model.
4. **Conditional requests and content hashes** for incremental recrawls.
5. **Page IDs and adaptive exact/HNSW reranking**, followed by **page-level RRF** as a measured hybrid-search improvement.
6. **Defer dimension-specific chunk tables** until multi-model support is actually needed, then design around `embedding_space`, not dimensions alone.

The real searches make RRF a justified prototype—not merely an interesting idea from the blog—but they also reinforce that retrieval quality starts with correct crawling and complete source data.
