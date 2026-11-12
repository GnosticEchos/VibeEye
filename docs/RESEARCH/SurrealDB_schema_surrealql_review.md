# SurrealDB schema and SurrealQL review

## Executive assessment

The database layer has a **reasonable foundation**:

- The five migrations validate and apply successfully under SurrealDB `4.0.0`.
- Page uniqueness and BM25 indexing are sensibly designed.
- Group counts for pages/chunks use index-optimized paths.
- SurrealDB 4.0 pushes group and page filters into KNN execution.
- The existing 11 database-focused tests pass.

The largest problems are **correctness and operational safety**, not the reserved-looking field names:

1. Many write paths do not inspect statement-level errors.
2. Retry behavior is inconsistent: relation retries error while chunk retries can duplicate.
3. Embedding model/dimension isolation is underspecified and unsafe.
4. Hybrid search uses URLs where page record IDs would be faster and more correct.
5. Export and reset operations are not reliable round-trip/deletion boundaries.

Performance improvements are available with relatively small changes, especially for discovered-group queries and hybrid expansion.

---

## 1. Current schema inventory

| Table | Purpose | Current indexes |
|---|---|---|
| `page` | Crawled documents and extracted content | Unique `(url, group)`, `group`, BM25 full-text on `content` |
| `discovered` | Directed `page → page` relations | Unique `(in, out)` |
| `chunk` | Text chunks, vectors, model metadata | `group`, `(page, chunk_index)`, dynamically created HNSW on `embedding` |
| `db_metadata` | Schema version and global HNSW dimension | Unique `key` |

Definitions:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/001_initial.surql" lines="1-33" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/002_add_chunks.surql" lines="1-27" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/005_idempotent_relations.surql" lines="1-3" />

### Notable schema characteristics

- `page.meta` is optional and flexible, which is appropriate for variable JSON-LD/Open Graph structures.
- `discovered` is a real SurrealDB relation table, not merely a foreign-key table.
- `chunk.page` is a typed record link.
- HNSW dimension is managed dynamically rather than hard-coded in migration `002`.
- `group` is denormalized onto pages, chunks, and relations, which is useful for filtering but requires application-level consistency.

---

## 2. What is being done correctly

### Schema and migrations

- All five `.surql` files pass `surreal validate`.
- All five apply successfully to an isolated SurrealDB `4.0.0` database.
- Embedded migration files and zero-padded version names provide a simple, deterministic baseline.
- `DEFINE ANALYZER OVERWRITE` makes the analyzer repair migration repeatable.

### Page identity and search

The unique `(url, group)` index allows the same URL in different groups while supporting idempotent page upserts. The separate `group` index is important because `(url, group)` is not ordered for group-only lookups.

The BM25 parameters `1.2, 0.75` are conventional starting values, and the analyzer’s `BLANK`, `CLASS`, and `CAMEL` tokenizers are reasonable for documentation containing prose and identifiers.

The query plan for grouped BM25 search uses `FullTextScan`, followed by group filtering and score ordering—an appropriate overall structure.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/001_initial.surql" lines="12-26" />

### Parameterization

Most application values—URLs, content, groups, queries, vectors, limits, timestamps—are passed with bound parameters rather than interpolated into SurrealQL strings. Dynamic placeholder counts and KNN limits are generated from internal numeric values, not raw query text.

### Chunk and vector foundations

- `Cosine` distance and `F32` are appropriate defaults for text embeddings.
- `EFC 150`, `M 12`, and the default `M0` are reasonable initial HNSW settings.
- The `(page, chunk_index)` composite index is a good match for adjacent-chunk expansion **when queried by page record ID**.
- Group filtering is pushed into the KNN plan as an exact prefilter.

### Error handling precedent

`import_surql` already demonstrates the correct response-handling rule: inspect the response for statement-level errors rather than relying only on `.await?`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/import.rs" lines="27-33" />

That pattern needs to be applied consistently elsewhere.

---

## 3. Correctness problems

### A. Statement-level errors are omitted from many write paths

SurrealDB’s Rust SDK distinguishes:

- **request-level failure**: `.query(...).await` returns `Err`;
- **statement-level failure**: the request returns `Ok(Response)`, but one or more response entries contain errors.

The second category requires `.check()` or `.take_errors()`.

Affected paths include:

- migration setup and migration scripts;
- migration version updates;
- metadata writes;
- `insert_discovered`;
- `insert_chunks`;
- chunk deletion;
- page-metadata updates;
- group and global resets;
- HNSW index creation/deletion and global chunk deletion.

Examples:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/mod.rs" lines="21-46" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="148-171" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="297-334" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/client.rs" lines="62-93" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/schema.rs" lines="33-75" />

#### Consequences

- A migration can partially fail and still advance `schema_version`.
- A duplicate relation can fail while `insert_discovered` returns `Ok(())`.
- An invalid chunk insert can fail while the caller counts it as successful.
- Reset operations can report completion after partial deletion.
- HNSW metadata can claim an index/dimension state that was not actually achieved.

**Immediate correction:** use a shared write helper that executes the request and then calls `response.check()?`. Use explicit transactions for multi-step writes such as migrations, resets, and chunk replacement.

Read paths using `take(0)?` already inspect the selected result entry, but multi-statement requests should check **all** response entries.

---

### B. Relation and chunk retry semantics are inconsistent

#### Discovered relations

The `(in, out)` unique index prevents duplicate edges, but repeating the same `RELATE` produces a duplicate-index statement error. It does **not** make the retry return success.

The probe produced:

```text
Database index `idx_discovered_unique` already contains [page:a, page:b]
```

The current code then ignores that statement error.

The migration comment “allows RELATE to be safely retried” is therefore only true in the narrow sense that a second edge is not created; it is not true as a successful idempotent API operation.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/005_idempotent_relations.surql" lines="1-3" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="148-171" />

#### Chunks

There is no uniqueness constraint on `(page, chunk_index)` or `(page, chunk_index, model)`. A probe inserting the same page/chunk index twice succeeded and returned:

```text
chunk_index 0 → count 2
```

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/002_add_chunks.surql" lines="23-27" />

Concurrent output tasks or a failed delete-then-reinsert sequence can therefore produce duplicate or mixed-generation chunks.

**Correction:**

- If one embedding space is supported per database, make `(page, chunk_index)` unique.
- If multiple models are supported, make `(page, chunk_index, model)` unique.
- Use deterministic IDs and explicit upsert/update semantics for pages, chunks, and relations.
- Decide whether duplicate relation attempts should update metadata, return the existing edge, or be ignored—then test that exact behavior.

---

### C. The embedding-space model is unsafe

The schema stores `model` and `dimensions`, but vector queries do not filter by either. The HNSW dimension is global metadata.

This creates three separate problems:

1. **Different dimensions:** automatic dimension changes can delete every chunk.
2. **Same dimension, different models:** vectors from incompatible embedding spaces can be compared as though they were meaningful in one space.
3. **Dimension integrity:** `array<float>` does not enforce the expected vector length, and `dimensions` can disagree with `embedding.len()`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/migrations/002_add_chunks.surql" lines="13-21" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/schema.rs" lines="29-75" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="550-610" />

**Recommended near-term policy:** declare one active embedding model and dimension per database or namespace, reject incompatible writes, and require an explicit migration to change it.

If multi-model retrieval is a real requirement, introduce an explicit `embedding_space` concept and partition vector storage/indexes accordingly. Do not merely add a model filter while retaining automatic global deletion.

When the active dimension is fixed, prefer a fixed-length field type such as `array<float, N>` so SurrealDB itself rejects malformed vectors.

---

### D. Hybrid search discards the best available key

The BM25 candidate query already selects `id`, but `parse_bm25_rows` ignores it and returns URLs. Subsequent steps then:

- filter KNN with `page.url IN $urls`;
- key BM25 scores by URL;
- expand adjacent chunks using `page.url`;
- run one expansion query per result.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="446-535" />

This is both a correctness and performance issue:

- The same URL in two groups can mix scores and expanded text in ungrouped searches.
- URL-based expansion uses the group index plus filtering instead of the purpose-built `(page, chunk_index)` index.
- Top results incur N+1 sequential database round trips.

**Correction:** carry `RecordId` through the complete hybrid pipeline:

```text
BM25 page IDs
  → KNN WHERE page IN $page_ids
  → results keyed by page ID + chunk index
  → expansion WHERE page = $page_id
```

Batch expansion by unique page ID rather than issuing one query per result.

---

### E. Vector “score” is actually distance

`vector::distance::knn()` returns distance. The probe returned `0.0` for an exact match and a small positive value for a nearby vector.

That is currently exposed as `score` or `vector_score`, next to BM25 scores where higher means more relevant.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="550-568" />

Either:

- expose it honestly as `vector_distance`; or
- derive a documented similarity value, such as `1 - cosine_distance`, while retaining the raw distance for diagnostics.

Do not silently combine BM25 and vector values without a documented normalization/ranking strategy.

---

### F. Relation export loses endpoints

`export_links` uses `SELECT * FROM discovered` and then expects JSON like:

```rust
link["in"]["url"]
link["out"]["url"]
```

But `SELECT *` returns `in` and `out` as record IDs. The export therefore falls back to empty strings.

The isolated probe confirmed:

```json
{
  "in": "page:a",
  "out": "page:b"
}
```

while an explicit projection such as `in.url AS from_url` returns the expected URL.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/export.rs" lines="47-68" />

This joins the previously identified chunk-export problems: missing `page` links, missing vectors, and nonexistent `page_url` fields. Export remains unsafe as a backup mechanism until there is a full round-trip test.

---

### G. Reset and migration boundaries are not consistent

- Reset operations are not transactional.
- Pages are deleted before chunks/relations, creating temporary or permanent orphans after failure.
- Building without `embeddings` skips chunk deletion even if the database already contains chunks.
- `reset_all` removes table definitions, not just data.
- It clears `schema_version` but leaves other metadata such as `hnsw_dimension`.
- Migration execution has no visible transaction or concurrency guard.

The `DELETE (SELECT id ...)` pattern is also a legacy workaround. SurrealDB 4.0 supports indexed `DELETE ... WHERE`, so this can be simplified after verifying plans.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/client.rs" lines="62-93" />

A data reset should normally delete records while preserving schema. Removing schema should be a separate, explicitly named operation.

---

## 4. Reserved and restricted-looking identifiers

This is **not an urgent problem**.

The current schema and queries validate under SurrealDB 4.0, including unescaped `group`. Still, identifier handling should be consistent.

| Identifier | Recommendation |
|---|---|
| `group` | Valid in current positions, but quote it consistently as `` `group` `` in schema and queries to avoid `GROUP BY` ambiguity. |
| `key`, `value` | Quote consistently in metadata queries. `value` is especially easy to confuse with `SELECT VALUE`. |
| `in`, `out` | Keep. These are standard relation endpoint fields required by SurrealDB’s graph model. |
| `id` | Keep. Engine-managed record identity. |
| `page`, `chunk`, `format`, `content`, `depth`, `model`, `dimensions` | No immediate reason to rename. |

If a future migration already requires broad changes, `crawl_group` or `group_key` would communicate more domain meaning than `group`. But a rename solely for aesthetics would add migration risk without improving correctness or performance.

---

## 5. Measured query-plan findings

These were structural `EXPLAIN FULL` checks on representative data, **not timing benchmarks at scale**.

| Query path | Observed plan | Assessment |
|---|---|---|
| Page count by group | `IndexCountScan` | Good |
| Chunk count by group | `IndexCountScan` | Good |
| Discovered count by group | `TableScan` | Missing group index |
| List distinct groups | `TableScan` + aggregation | Cost grows with total pages |
| BM25 with group and score limit | `FullTextScan` + filter + sort + limit | Appropriate |
| Expansion by `page.url` and group | `idx_chunk_group` + filter + sort | Workable, but wastes the composite page index |
| Expansion by `page = page:a` | `idx_chunk_page_index` direct range | Preferred |
| KNN with group | `KnnScan` + exact group prefilter | Good |
| KNN with group and page URL | Group bitmap prefilter | Correct, but less selective |
| KNN with group and page ID | Group + page bitmap intersection | Preferred |

### Immediate performance improvements

#### 1. Index `discovered.group`

This improves both `group_stats` and group reset behavior:

```surql
DEFINE INDEX idx_discovered_group ON discovered FIELDS group;
```

That is a low-risk, high-confidence addition.

#### 2. Convert hybrid lookup and expansion to page IDs

This improves correctness, selectivity, and expansion plans at once. It also eliminates the current URL-collision problem.

#### 3. Batch adjacent-chunk expansion

The current implementation performs one query per top result. Group requests by unique page ID, use the `(page, chunk_index)` index, and assemble context in Rust.

#### 4. Make exports ordered and incremental

Export currently loads each entire table subset into a `Vec` and emits without a defined order.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/export.rs" lines="21-26" />
<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/export.rs" lines="71-76" />

Use deterministic ordering and keyset pagination. This reduces memory spikes and produces stable, reviewable backup diffs.

#### 5. Stream chunk writes instead of accumulating everything

Embedding currently builds all chunk records, groups them later, and only then inserts. Process bounded batches per page, preserve every record rather than truncating at 500, and avoid holding large volumes of text and vectors simultaneously.

Honor configured dimensions to skip the probe request, or reuse the probe embeddings in the first real batch.

#### 6. Treat group listing and stats as read models if they become hot

`list_groups` scans all pages. A small `crawl_group` registry table can provide:

- constant-time group enumeration;
- deterministic ordering;
- embedding model/dimension settings;
- created/updated timestamps;
- optionally cached counts and latest crawl status.

`group_stats` also makes three sequential requests. These can be combined or parallelized after correctness work.

#### 7. Tune HNSW with realistic data

- Cap user-controlled `limit` and `bm25_limit`.
- Review fixed `EF = 40` when `K > 40`; make search effort configurable and benchmark recall/latency.
- HNSW keeps a hot graph in memory. For large corpora, evaluate SurrealDB’s DISKANN support rather than assuming HNSW remains appropriate.
- Keep BM25/HNSW parameters stable until there is a representative recall and latency benchmark.

#### 8. Defer full-text highlight/index changes until needed

BM25 search currently transfers full `content` for each result to compute a short snippet in Rust. This can be optimized later with a database-side excerpt/projection strategy.

SurrealDB’s `HIGHLIGHTS` option can improve matched-term display, but it adds write and storage overhead and does not by itself solve snippet truncation. Enable it based on measured need, not automatically.

---

## 6. Recommended path forward

### Phase 1: correctness without a schema redesign

1. Add response `.check()` handling to every write path.
2. Add transactions to migrations, resets, and chunk replacement.
3. Define chunk identity and explicit relation retry behavior.
4. Fix export projections and add full export/re-import tests.
5. Add `idx_discovered_group`.
6. Carry page IDs through hybrid search.
7. Rename vector score fields to distance or define similarity explicitly.
8. Make reset behavior consistent across feature combinations and metadata.

These changes preserve the current broad schema and address the highest-risk defects.

### Phase 2: query and write-path optimization

1. Batch expansion by page ID.
2. Add ordered, paginated export.
3. Stream embedding/chunk writes.
4. Combine or cache group stats.
5. Add `EXPLAIN FULL` assertions for hot paths and realistic benchmarks.

### Phase 3: deliberate schema vNext

Only after the current behavior is protected by tests, evaluate:

- `crawl_group` as a registry and configuration owner;
- `embedding_space` for model/dimension policy;
- deterministic page/chunk/relation IDs;
- fixed-length vector fields;
- optional `crawl_run` for job status, errors, resume, and observability;
- optional additional crawl fields such as requested/canonical URL, HTTP status, fetch error, and local storage.

### Phase 4: migration tooling

SurrealKit is a reasonable future option for static checks, declarative schema tests, baselines, and controlled rollouts. It is not necessary for the immediate fixes and should not become an excuse to postpone them.

---

## Most important connection to the earlier reviews

The crawl/output fixes and database fixes must work together:

- A single ordered output pipeline reduces concurrent write races.
- SurrealDB constraints provide defense in depth when races or retries still occur.
- Response checking and transactions ensure those failures become visible instead of being logged as success.
- Page-ID-based hybrid queries then provide both better isolation and better index usage.

**Do not begin with a field-renaming or wholesale schema rewrite.** Begin with response errors, identity/uniqueness, export correctness, and page-ID query paths. Those changes provide the safety foundation needed for any later schema migration.

---

## 7. Refinement after SurrealDB filter and RRF research

This section incorporates the SurrealDB articles [Why does my vector search return nothing when I add a filter?](https://surrealdb.com/blog/why-does-my-vector-search-return-nothing-when-i-add-a-filter-2) and [Hybrid search inside SurrealDB](https://surrealdb.com/blog/hybrid-search-inside-surrealdb), together with additional validation against SurrealDB `4.0.0`.

The articles refine the performance and retrieval recommendations; they do **not** change the priority of response-error handling, transactional writes, uniqueness, export correctness, or reset safety.

| Earlier recommendation | Refined conclusion |
|---|---|
| Carry page IDs through hybrid search | **Strongly reinforced.** They improve isolation, index usage, exact reranking, and RRF identity alignment. |
| Use planner-visible group/page filters | Correct, but selective filters can make an HNSW walk expensive. Correctness does not imply optimal performance. |
| Use filtered KNN for hybrid reranking | Benchmark against exact cosine reranking over the bounded BM25 candidate set. Use an adaptive strategy when appropriate. |
| Keep the current BM25 → vector cascade as the hybrid design | Reevaluate against independent BM25 and vector lists fused with `search::rrf()`. The current design is a cascade, not full rank fusion. |
| Expose vector `score` as distance | Still recommended for API clarity. RRF additionally avoids the need to normalize BM25 and vector scores. |
| Use group/tenant-specific databases or namespaces | Not justified for ordinary crawl groups. Consider this only for genuine tenant isolation or independently sized indexes. |
| Tune K and EF | Do not use oversampling to compensate for poor selectivity or post-filtering. Benchmark correctness and latency instead. |
| Check `EXPLAIN` and index usage | Also check `INFO FOR INDEX` so benchmarking and ingestion do not mistake a building index for a ready one. |

### 7.1 The current KNN does not have the silent post-filter bug

The filter article’s primary failure occurs when a global HNSW top-K is filtered afterward through permissions, a subquery, another statement, or application code.

VibeEye places `group` and page conditions in the same `WHERE` clause as the KNN operator:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="573-608" />

The `4.0.0` `EXPLAIN FULL` probes confirmed that:

- `group = $group` is an exact prefilter inside `KnnScan`;
- `page.url IN $urls` is visible to the planner;
- page IDs add a bitmap intersection with `idx_chunk_page_index`.

Therefore, the current query does **not** need the article’s `array::len($fast) < K` fallback merely to restore correctness. A planner-filtered KNN can legitimately return fewer than K rows when fewer eligible rows exist; a short result is not automatically evidence of post-filter truncation.

If a future implementation deliberately uses global KNN followed by application-side filtering, the article’s short-result fallback becomes relevant again.

### 7.2 Selectivity changes the performance recommendation

A planner-visible filter is correct, but the graph walk may continue until it finds K matching neighbours. That can be expensive for a small crawl group or a small BM25 candidate set.

Raising K and EF is not a general solution: it can increase graph traversal without fixing selectivity and can approach the cost of scanning the table.

For plain `knn_search`, planner-filtered HNSW remains a reasonable default. For small, indexable slices, exact group-scoped cosine search should be benchmarked as an alternative.

For `hybrid_search`, the bounded BM25 candidate set creates a useful exact-reranking opportunity:

```surql
LET $embedding = $query_embedding;

SELECT
    id,
    page,
    chunk_index,
    1 - vector::similarity::cosine(embedding, $embedding) AS distance
FROM chunk
WHERE group = $group
  AND page IN $page_ids
ORDER BY distance ASC
LIMIT $limit;
```

This query shape was validated successfully against SurrealDB `4.0.0`.

Exact candidate reranking would:

- avoid a highly selective HNSW walk;
- produce exact vector rankings within the candidate set;
- use page IDs to preserve isolation and index locality;
- avoid approximate-index recall loss inside the reranking stage.

The candidate set is bounded but not necessarily small: 50 pages at up to 1,000 chunks each could still produce 50,000 candidates. Use a benchmark-derived threshold rather than assuming exact search is always faster:

```text
BM25 candidate pages
  → estimate/count candidate chunks
  → small slice: exact cosine rerank
  → large slice: planner-filtered HNSW
```

### 7.3 Do not partition every crawl group into its own database

VibeEye’s `group` is a logical crawl partition, not currently a security tenant:

- cross-group search is an advertised feature;
- the application uses root credentials;
- current tables do not implement per-group record-user permissions.

Separate databases or namespaces are appropriate only if strict tenant isolation or independently sized indexes become real requirements. They are not necessary for the present performance work.

If record-level access is added later, test with non-root record users. Root-based tests cannot validate permission filtering.

### 7.4 Add HNSW readiness checks

The filter article’s `INFO FOR INDEX` guidance applies to ingestion and benchmarking. `ensure_hnsw_index` currently defines or updates the index and records metadata without waiting for readiness:

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/schema.rs" lines="33-52" />

SurrealDB `4.0.0` was verified to return index information containing:

```json
{
  "building": {
    "status": "ready",
    "pending": 0
  }
}
```

Use:

```surql
INFO FOR INDEX hnsw_chunk_embedding ON chunk;
```

to:

- wait for a ready index before benchmark timings;
- expose indexing status after large ingestion batches;
- avoid reporting embedding completion while the graph is still being built;
- distinguish an incomplete index from poor recall.

This should be a bounded, observable operation with timeout/error handling, not an unbounded wait.

### 7.5 The current hybrid is a cascade, not independent hybrid retrieval

Current behavior is:

```text
BM25 pages
  → if no BM25 matches, return []
  → KNN only within those pages
  → attach BM25 scores
  → expand adjacent chunks
```

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/db/ops.rs" lines="364-384" />

Consequences:

- a semantically relevant page with no BM25 match can never appear;
- vector search cannot contribute independent candidates;
- BM25 and vector evidence are not independently fused into the final ranking.

The RRF article instead supports independent retrieval followed by rank fusion:

```text
BM25-ranked candidates ───────┐
                              ├─→ RRF by common record ID → context expansion
Vector-ranked candidates ─────┘
```

This should be evaluated for exact identifiers, conceptual questions, and mixed queries where lexical and semantic evidence complement each other. The existing cascade can remain as an optional **BM25-gated vector rerank** mode if benchmarks justify it.

### 7.6 RRF works on 4.0, but VibeEye needs a common identity

A direct `search::rrf([$vs, $ft], $limit, 60)` probe succeeded on SurrealDB `4.0.0`. Results contained `rrf_score`, and candidates appearing in both lists received contributions from both.

The official contract requires each input list to be sorted most-relevant-first:

- BM25: descending score;
- vector: ascending distance.

Use distinct branch aliases such as `bm25_score` and `vector_distance`, and use `rrf_score` for fused ranking. Do not rely on a generic branch field named `score`.

RRF fuses by record ID. Current BM25 results identify **pages**, while vector results identify **chunks**. Directly combining those lists would treat a page and its chunks as unrelated candidates.

Two viable designs exist.

#### Option A: page-level RRF — recommended first prototype

1. BM25 returns ranked page IDs.
2. Vector search returns ranked chunks.
3. Aggregate vector evidence by parent page, initially using the best chunk rank/distance.
4. Fuse the page-ID lists with `search::rrf()`.
5. Fetch the best chunks and adjacent context for the fused pages.

Advantages:

- preserves the existing page-level BM25 index;
- avoids another full-text index;
- aligns with current page results and adjacent-chunk expansion;
- prevents many chunks from one page dominating the fused list.

#### Option B: chunk-level RRF — evaluate only if page-level results are insufficient

1. Add a full-text index on `chunk.chunk_text`.
2. Run BM25 and KNN over chunks.
3. Fuse chunk IDs directly.
4. Cap or diversify results per parent page.

This can provide more precise section-level lexical matching, but adds full-text index storage/write overhead and can allow multiple chunks from one page to crowd the results.

Start with page-level RRF, then justify chunk-level BM25 only with measured retrieval improvements.

### 7.7 RRF reduces score-normalization pressure, not the need for clear semantics

BM25 scores and vector distances are on incompatible scales and point in opposite directions. RRF avoids normalization by using rank positions rather than raw values.

Nevertheless, `vector::distance::knn()` should still be exposed honestly as `vector_distance` (or converted through a documented similarity formula). This keeps API output understandable and prevents BM25/vector semantics from being confused outside the RRF call.

Graph enrichment should remain a later step. Current crawls do not persist discovered-link edges, so the immediate context stage is:

```text
RRF result
  → best chunk(s)
  → adjacent-chunk expansion
```

Linked-page enrichment can follow after relation persistence and export are correct.

### 7.8 Revised implementation sequence

#### Phase 1 — unchanged correctness work

Continue to prioritize:

- response `.check()` on every statement;
- transactional migrations, resets, and chunk replacement;
- page/chunk/relation identity and retry semantics;
- embedding model/dimension isolation;
- export/re-import fidelity;
- correct reset behavior.

RRF cannot compensate for duplicate chunks, mixed embedding spaces, missing writes, or stale index generations.

#### Phase 2 — establish correct, benchmarkable query primitives

1. Carry page IDs through the current cascade.
2. Use `page = $page_id` for adjacent-chunk expansion.
3. Add `idx_discovered_group`.
4. Distinguish `vector_distance` from relevance scores.
5. Add HNSW readiness reporting.
6. Implement exact candidate reranking behind a benchmarkable strategy boundary.

A conceptual strategy interface could support:

```rust
enum VectorStrategy {
    Hnsw,
    ExactCandidates,
    Adaptive,
}
```

The adaptive threshold should be selected through measurements rather than guessed.

#### Phase 3 — run a retrieval bake-off

Compare:

1. current BM25-gated HNSW cascade;
2. BM25 candidates + exact vector rerank;
3. adaptive exact/HNSW cascade;
4. page-level RRF;
5. chunk-level RRF only if page-level results justify further work.

Use realistic vector dimensions and a ready HNSW index. Measure:

- exact-name, conceptual, and mixed-query recall;
- empty/short result rates;
- small- and large-group behavior;
- candidate-set selectivity;
- p50/p95 latency;
- index build time and memory;
- expansion time separately from retrieval time.

The filter article’s absolute timings came from an in-memory `3.2.4` environment on different hardware. Treat its mechanisms and ratios as guidance, then validate them on VibeEye with SurrealDB `4.0.0`.

#### Phase 4 — select the retrieval architecture from evidence

A reasonable expected outcome is:

```text
Plain vector command
  → planner-filtered HNSW
  → exact group-scoped fallback only for measured small slices

Cascade mode
  → BM25 page IDs
  → adaptive exact/HNSW rerank
  → adjacent chunks

Hybrid mode
  → independent BM25 + vector lists
  → page-level RRF
  → best chunks + adjacent context
```

Add tracing around embedding, BM25, vector retrieval, fusion, expansion, and index readiness. Retrieval-quality regressions otherwise remain difficult to diagnose.

### Refined bottom line

The filter article **validates the current planner-visible filter shape** while pushing the performance plan toward **adaptive exact reranking for small candidate slices**.

The RRF article has the larger architectural implication: **the current hybrid is a BM25-gated vector rerank, not independent hybrid retrieval**. Page-level `search::rrf()` is worth prototyping after correctness fixes, using page IDs as the common fusion identity.

The original priorities remain intact: response errors, identity/uniqueness, export correctness, transactional boundaries, and reset safety come first.
