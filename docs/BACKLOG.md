# VibeEye Backlog

Remaining work consolidated from the research/plan corpus (Nov–Dec 2026) and the
completed `FOUNDATION_PLAN`. Completed research documents were removed from
`docs/RESEARCH/`; their full text and rationale remain in git history.

Items are sourced from the documents that proposed them. Verify against the
current code before starting any item.

## Build & test infrastructure

- [ ] **Feature matrix**: `surrealdb`/`embeddings` without `servo` does not
      compile (`db/output_tests.rs` calls servo-gated `tools::common::content_hash`).
      Gate the test or move the helper; CI runs this combination.
      *(Code-Quality #6, Foundation 0.1)*
- [ ] Add `cargo audit` to CI and triage advisories (five remain upstream-blocked;
      see `known_issues.md`). *(Foundation 0.3)*
- [ ] Coverage collection and a per-feature CRAP baseline. *(Foundation 0.4)*
- [ ] Controlled real-Servo smoke job in CI. *(Foundation 0.5)*

## Modularity

- [ ] Split the last files over 500 lines: `db/commands.rs` (582),
      `cli/commands/db.rs` (532), `db/ops_tests.rs` (519).
      *(Unified_Sprint_Plan, Foundation Phase 8)*

## Database & schema

- [ ] **One schema source of truth**: `database/schema/*.surql` and
      `db/migrations/*.surql` are duplicated; only a partial drift test guards them.
      *(Dry_Violations DRY-9)*
- [ ] Multi-model `embedding_space` design (deferred until multi-model is a real
      requirement). *(SurrealDB schema review)*
- [ ] Automated attempt-history retention (manual `db prune-attempts` exists).

## Servo / browser

- [ ] Pre-page-load script injection (`UserContentManager`/`UserScript`) not adopted.
      *(Servo_Optimizations)*
- [ ] Condvar/channel-based waker to replace the remaining per-navigation spin loop.
- [ ] Crawl-level `settle_ms` configuration.
- [ ] Extract a real `CrawlDriver` boundary trait (the spider driver is still a module).
      *(Foundation 6.4)*

## Crawl coverage (deferred ideas)

- [ ] Extra link elements (`<link>`, `<area>`, `<iframe>`, meta-refresh).
- [ ] SSG/SPA manifest discovery.
- [ ] URL normalization options (case-insensitive comparison, query parameter handling).

*(CRAWL_IMPROVEMENTS, Foundation 6.8)*

## Retrieval & performance

- [ ] Batched RRF hydration.
- [ ] Real fetch parallelism / worker design instead of the sequential BFS loop.
- [ ] Prefer static-first capture when the probe already has complete HTML.
- [ ] Decouple embedding from crawling; batch persistence; caches/canonicalization.

*(performanceIdea)*

## Docs & housekeeping

- [ ] LICENSE files for the workspace crates.
- [ ] Remove remaining unused `ToolRegistry` helpers (`has_tool`, `list_tools`, `register`).
- [ ] Full schema-source drift comparison (beyond the current field checks).
