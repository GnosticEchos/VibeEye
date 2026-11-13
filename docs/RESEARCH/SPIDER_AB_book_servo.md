# Spider vs Servo A/B — book.servo.org (2026-11-13)

Build: `vibe-eye crawl --engine spider` (spider-crawl feature, spider 2.53.9
HTTP-only: `sync, encoding, time` — no Chrome).

| Metric | Servo engine | Spider engine |
|---|---|---|
| URLs attempted | 77 | 90 |
| Pages indexed | 65 | 65 |
| Correct rejections | 12 (11 soft-404 + 1 noindex) | 25 (24 HTTP 404 + 1 noindex) |
| Wall time | ~minutes | **46 s** |

- Identical valid-content sets: diff is trailing-slash normalization plus one
  `custom.css` Servo indexed and Spider skipped.
- Spider discovered the full 90-URL space (matches `SpiderList_book_servo.txt`),
  including 13 additional broken links Servo never reached; all correctly
  rejected as real 404s (5.9 status fix verified on both engines).
- Extraction quality identical (same pipeline downstream of fetch).

## Interpretation

For static content: Spider is ~30× faster with equal coverage. Servo remains
required for SPAs (octomind.run showed rendered-DOM-only signals: JS-injected
noindex meta, DOM-only links). Supports the 6.6 direction: Spider HTTP-first
with Servo as selective rendering fallback; keep `--engine servo` default until
the fallback logic (SPA detection → re-render) exists.

## Remaining gaps in the Spider driver (prototype scope)

- No BFS depth metadata (depth recorded as 0; spider owns the frontier)
- No localStorage / rendered-DOM capture (by design: HTTP-only)
- No SPA detection/fallback yet (that is what makes the split automatic)
- `same_origin` enforced by spider config (subdomains/tld off), not our filter
