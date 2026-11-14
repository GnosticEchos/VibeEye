# Compound Record IDs — design brief

Sources: `.agents/skills/surrealql-performance/references/keys.md`, SurrealDB
docs (`record-id-best-practices`, `record-ids-and-addressing`, `datamodel/ids`),
the record-ID blog posts (all embedded in the `surrealdb_com` group), and our
live EXPLAIN validation.

## Rules that drive the design

1. **IDs are immutable** — migration is recreate-with-new-ID + delete old
   (docs' canonical pattern: `CREATE type::record(...)` + `DELETE $old`).
2. **Relations complicate ID migration** — `discovered.in/out` and
   `chunk.page` hold the old IDs; they must be rebuilt in the same rollout.
3. **Exact-match components go first** in array IDs; range-friendly last.
4. **Record ranges beat WHERE** — `chunk:[$page, 0]..=[$page, 2]` is a sorted
   key walk; no index needed.
5. **ULID for time-ordered append streams** — `crawl_job:ulid()` gives
   time-sorted job history for free.
6. **`UPSERT table:[key]` is a direct key write** — no unique index, no WHERE,
   race-free by construction.

## Target ID scheme

| Table | ID | Wins |
|---|---|---|
| `crawl_url` | `crawl_url:[group, url]` | UPSERT by key; drops `idx_crawl_url_unique` |
| `page` | `page:[group, url]` | UPSERT by key; group export = prefix range; drops `idx_url_group` |
| `chunk` | `chunk:[page_id, chunk_index]` | expansion = record range walk; drops `idx_chunk_unique`; replace = range delete |
| `crawl_job` | `crawl_job:ulid()` | time-sorted history |
| `discovered` | keep random + `idx_discovered_unique` | edges identified by (in,out); ID design low-leverage |
| `db_metadata` | `db_metadata:key` (string ID) | direct key read; drops `idx_metadata_key` |

## Migration mechanics (per table, as SurrealKit rollout steps)

```surql
-- crawl_url example (no inbound links — simplest)
FOR $r IN SELECT * FROM crawl_url {
    CREATE type::record("crawl_url", [$r.`group`, $r.url]) CONTENT $r;
    DELETE $r;
};
```

`page` is hardest: its ID is referenced by `chunk.page`, `discovered.in/out`,
`crawl_url.page/job`. Step order within one rollout:

1. Recreate pages with `page:[group, url]` (keep old rows until links rebuilt).
2. Rewrite `chunk.page` → new page ID (chunk itself gets `chunk:[new_page, idx]`).
3. Rebuild `discovered` edges (delete + RELATE with new IDs — relation IDs are
   immutable too).
4. Rewrite `crawl_url.page`.
5. Delete old-ID pages.
6. Code deploys in the same window (see below).

## Code impact (Rust)

- All `RecordId` construction moves through one helper:
  `page_id(group, url)`, `chunk_id(page, idx)`, `crawl_url_id(group, url)`.
- `insert_pages_batch` → `UPSERT page:[$group, $url] SET ...` (drop the
  ON DUPLICATE KEY UPDATE + unique-index reliance).
- `upsert_crawl_urls` → `UPSERT crawl_url:[$group, $url] SET ...` (no WHERE).
- `replace_chunks_for_page` → `DELETE chunk:[$page, NONE]..=[$page, <max>]`
  + INSERT with compound IDs (still one transaction).
- `resolve_page_ids` (URL→ID) becomes pure client-side construction — **no
  query at all**; the current SELECT disappears.
- Export/import: IDs become deterministic, so relinking via
  `array::first(SELECT ...)` simplifies to direct `type::record` construction.
- Export gains **idempotent re-import** for free (same IDs → UPSERT semantics).

## Order

1. `crawl_url` (self-contained, no inbound links)
2. `crawl_job` (trivial; new jobs only — old jobs keep random IDs)
3. `chunk` + `page` together (one rollout; they reference each other)
4. `db_metadata` (trivial)

Each: schema file edit + rollout plan review + code change + round-trip test.

## Risks

- **URL strings in array IDs**: valid (Unicode text), but URL length is
  unbounded — pathological multi-KB URLs inflate keys. Mitigate: cap at
  e.g. 2048 chars with a hash suffix for longer.
- **Group name in every key**: group renames become migrations. Groups are
  derived from hostnames and stable; acceptable.
- **Partial rollout**: code and data must move together; rollout `start` is
  staged — run the data rewrite, deploy code, `complete`. Rollback = restore
  from `vibe-eye export` taken immediately before.
