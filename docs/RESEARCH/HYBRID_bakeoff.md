# Hybrid search bake-off — cascade vs RRF (2026-11-13)

Dataset: `book_servo_org` (65 pages, 483 chunks, HNSW 768d ready).
Runner: `vibe-eye db hybrid <q> -g book_servo_org -l 3 --mode cascade|rrf`.

## Results

### Q1: "how does Servo layout engine work" (the style-guide failure case)

- **cascade**: 3× `architecture.html` (relevant but single-page crowding;
  earlier pre-fix run: 3× `style-guide.html` — wrong page entirely)
- **rrf**: `architecture.html` (both signals) → **`layout.html`** (vector-only;
  BM25 missed it) → `style-guide.html` (bm25-only)

### Q2: "building servo from source"

- **rrf**: getting-started (both) → crate-dependencies (both) →
  **building/getting-the-code.html** (vector-only, correct page)

### Q3: "webview rendering pipeline"

- **rrf**: accessibility/tree (both) → **webview-internals.html** (vector-only)
  → canvas.html (vector-only)

## Verdict

RRF's independent vector path recovers pages BM25 misses on every probe query;
cascade cannot (BM25 gating). RRF is the retrieval-quality default candidate;
cascade remains available (`--mode cascade`) for comparison.

## Reproduce

```bash
for q in "how does Servo layout engine work" "building servo from source" "webview rendering pipeline"; do
  for m in cascade rrf; do
    echo "== $q [$m]";
    ./target/release/vibe-eye db hybrid "$q" -g book_servo_org -l 3 --mode $m;
  done;
done
```

## Follow-ups (benchmark hygiene)

- Latency (p50/p95) not yet measured; add when the query set grows.
- Exact-rerank threshold (currently 100 BM25 candidates) is a placeholder
  pending measurement at larger corpus sizes.
- Tracing: `hybrid_cascade` / `hybrid_rrf` spans report candidate counts (7.6).
