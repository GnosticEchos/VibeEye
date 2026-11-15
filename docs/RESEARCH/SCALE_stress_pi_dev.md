# Scale stress test — pi_dev (16,150 pages / 112,069 chunks / 122,431 edges)

Dataset: pi.dev crawl interrupted at 16,150 pages (96% near-duplicate
`/models` catalog pages — provider × model combinatorial URLs). Used as a
stress corpus before reset. Best-of-3 CLI wall times (includes ~50ms process
startup + ~30ms query embedding):

| Query type | BM25 | Vector (HNSW) | Hybrid cascade | Hybrid RRF |
|---|---|---|---|---|
| exact term ("kimi-k3 context window") | 102ms | 67ms | 2,213ms | 819ms |
| natural language | 76ms | 89ms | 968ms | 801ms |
| stopword ("the", 50 candidates) | 371ms | 90ms | 2,508ms | 1,134ms |
| nonexistent token | 73ms | 90ms | 84ms (early exit) | 810ms |

## Findings

1. **BM25 and HNSW scale fine** at 112k chunks (~100ms).
2. **Cascade rerank was 4s** pre-fix: `page IN $page_ids` had no index, so
   the group index scanned all 112k chunks. Fixed with
   `idx_chunk_page` (migration 010) → BitmapAnd of group+page indexes.
3. **SurrealDB 4.0 `vector::distance::cosine` costs ~1ms/row in ORDER BY**
   (1s for 769 candidate chunks). Fixed by fetching the bounded candidate set
   and computing cosine in Rust (`exact_cosine_chunks`). Server-side fetch of
   769 embedding rows is 13MB JSON / ~0.7s — the remaining cascade cost.
4. **Chunk expansion** (`page.url IN $urls`) scanned the group index; now
   direct primary-key fetches via `chunk:[page_id, idx±1]`. Same for
   `first_chunk_text` (`chunk:[page_id, 0]`).
5. **RRF is now the default mode** (CLI + MCP): equal-or-better quality
   (see HYBRID_bakeoff.md), ~3x faster at scale, and degrades gracefully
   (vector path still answers when BM25 finds nothing — cascade returns
   empty).
6. **`db reset <group>` failed on large groups**: one transaction over
   112k chunks → "failed transaction". Now batched (5k/round), looping on
   remaining count (SurrealDB 4.0 `DELETE` returns an empty result set, so
   deleted-row counting doesn't work).

## Data-quality note (pi_dev)

The `/models` combinatorial catalog (15,464 pages) makes duplicate results
the norm: "Kimi K3" returns the same card once per `?provider=` variant.
Crawler has no `exclude_patterns`/query-param canonicalization — deferred
(user decision: not yet). pi_dev group to be reset and re-crawled later.
