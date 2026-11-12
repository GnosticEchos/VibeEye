# Comparison result

This was a **substantially better crawl**, but it still has measurable coverage loss and one confirmed validator bug.

The different behavior came from the positional `/docs` URL: VibeEye fetched `/docs/sitemap.xml`, which is a `urlset` with 1,127 entries. It avoided the root sitemap-index recursion problem entirely.

## Exact overlap after URL normalization

Normalizing trailing slashes, `.html` aliases, and HTML-escaped query strings gives:

| Metric | Count |
|---|---:|
| VibeEye pages | 1,710 |
| Spider URLs, raw | 1,985 |
| Spider URLs after alias normalization | 1,970 |
| Shared URLs | **1,692** |
| VibeEye-only URLs | **18** |
| Spider-only URLs | **278** |

The 18 VibeEye-only entries include current documentation pages, `llms.txt`, `llms-full.txt`, `.well-known/security.txt`, and some static documents. So VibeEye found useful resources Spider missed as well.

## What happened to the 278 Spider-only URLs

They are **not all missing content**:

| Classification | Count | Meaning |
|---|---:|---|
| Redirect to a page VibeEye already has | 145 | Covered through a different canonical URL |
| Return 404 | 4 | Broken or removed links |
| Live URL not persisted by VibeEye | **129** | Genuine remaining coverage gap |

The 145 redirects are primarily legacy `/docs/surrealdb/...` and `/docs/surrealql/...` routes. Treating those as missing pages would exaggerate the problem.

Of the 129 live misses:

- **116 were present in the sitemap**, so they were seeded but failed or were rejected during the crawl.
- **13 were not in the sitemap**, so those were discovery misses or alternate URLs.

This is useful evidence: most of the remaining problem is **fetch/validation/persistence**, not simply failure to discover URLs.

---

# Confirmed bug: false `robots noindex` rejection

The five-page probe produced:

```text
SELECT:
  HTTP 200
  error = "robots noindex"

releases/4.0:
  HTTP 200
  error = "robots noindex"
```

But both pages explicitly declare:

```html
<meta name="robots" content="index, follow"/>
```

They are being rejected because their documentation contains the SurrealQL keyword `WITH NOINDEX`.

The current validator checks:

```rust
if lower.contains("noindex") && lower.contains("<meta") && lower.contains("robots") {
    return Err("robots noindex".to_string());
}
```

That treats **any occurrence of `noindex` anywhere in the document** as an exclusion directive, even when the actual robots metadata says `index, follow`.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/crawl/validator.rs" lines="83-91" />

### Required correction

Parse actual robots meta elements and inspect only their `content`:

```text
<meta name="robots" content="index, follow">  → allow
<meta name="robots" content="noindex">        → reject
Body contains “WITH NOINDEX”                 → ignore
```

Add regression tests for:

- `index, follow` plus `WITH NOINDEX` in body content;
- genuine `noindex`;
- `noindex, nofollow`;
- mixed tokens such as `index, follow, noarchive`;
- unrelated uses of “robots” and “noindex” elsewhere in HTML.

This explains at least some of the live misses, especially SurrealQL reference pages and release notes containing `WITH NOINDEX`.

---

# The remaining failures are not all deterministic

A second probe tried these five live, previously missing URLs:

- `/learn/ai/ai-foundations`
- `/learn/book/chapter-04`
- `/customer/cobrainer`
- `/solutions/healthcare`
- `/whitepapers/architecture-of-trust`

**All five succeeded** with HTTP 200 and no validation error.

Direct extraction of `/docs/reference/query-language/statements/select` also succeeds.

Therefore, the original crawl contains a mixture of:

1. deterministic false rejection from the validator;
2. transient or state-dependent failures that succeed on retry;
3. persistence/output failures that cannot be reconstructed from the current artifacts.

The original run did not preserve per-URL error records, so the exact transient category cannot be assigned retroactively.

---

# Discovery is improved, but still loses links in empty rendered roots

The depth distribution is healthy enough to show substantial BFS discovery:

- **997 pages at depth 0**
- **713 pages at depth 1 or deeper**
- maximum observed depth: **14**

However, `/learn/ai` again demonstrates the rendering problem:

| Capture | HTML size | Anchors |
|---|---:|---:|
| Static GET | 278,867 bytes | 197 |
| Servo snapshot | 39,388 bytes | 0 |

Servo contains an empty `<div id="root"></div>`, while static HTML has the complete link set.

So the static fallback remains necessary for pages that were not sitemap-seeded. The sitemap compensates for many empty-render cases, but it cannot repair discovery through pages omitted from the sitemap.

---

# Logging also needs attention

The five-page verbose probe generated:

- **6.6 GB**
- approximately **40 million lines**
- mostly repeated `new frame ready` DEBUG messages

I removed the oversized temporary file and repeated the probe without `-v`; the quiet output was only about 51 KB and exposed the actual errors.

Avoid `-v` for full crawls until logging is scoped/filtered. In particular, `notify_new_frame_ready` should not emit unbounded DEBUG messages for every frame.

<ref_snippet file="/home/james/Projects/VibeEye/crates/vibeeye-app/src/browser/engine.rs" lines="438-460" />

---

# Recommended next steps

1. **Fix robots metadata parsing first.** It is deterministic, proven, and likely rejects other pages containing `WITH NOINDEX`.
2. **Persist or emit per-URL errors.** Record fetch error, validation error, status, depth, and capture backend; currently successful-page-only SurrealDB output hides the failure set.
3. **Add static fallback for empty rendered roots.** Compare static and rendered content/link signals rather than assuming Servo is always better.
4. **Retain the recursive sitemap-index fix on the roadmap.** This run avoided that bug by starting at `/docs`; the root crawl still needs it.
5. **Scope logging.** Suppress per-frame DEBUG messages and avoid full dependency-tree DEBUG logging for large crawls.
6. **Repeat with a fresh group and quiet error capture.** Compare URL sets using canonical URLs, not just top-level buckets.

## Bottom line

The second crawl is meaningful progress: **1,710 pages and deep BFS discovery**, with no sitemap XML records polluting the current group.

But the remaining gap is now precisely understood:

- **145 of 278 are already covered through redirects**
- **4 are dead links**
- **129 are genuinely missing live pages**
- at least some are rejected by a **proven false-positive `noindex` validator**
- others succeed on retry and require proper per-URL error capture to classify reliably.
