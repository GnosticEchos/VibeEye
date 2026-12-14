# Development Guidelines: VibeEye

## Project Overview
A Rust-native headless browser for agentic content extraction using Servo.
**Tech Stack**: Rust 1.88+, Servo 0.9.0, Clap 4.6, Tokio 1.54, SurrealDB 4.0.

## Architectural Mandates
- **Thin Interface**: Core logic lives in `vibeeye-app` (browser engine under `src/browser/`); `vibeeye-cli` and `vibeeye-mcp` are thin adapters.
- **Headless First**: Zero dependencies on X11 or Wayland.

## The Sonar Pattern
- **Mandatory**: EVERY new command struct MUST implement the `TypedTool` trait.
- **Reflection**: Commands must return a JSON map of arguments and metadata for autonomous agent discovery.
- **Verification**: `vibe-eye --help-tree -f json` must always return a complete, valid capability map.

## Coding Standards
- **Quality Gate**: Every commit MUST pass `cargo fmt --check`, `cargo clippy -- -D warnings`, and `cargo test`.
- **Unified Errors**: Use the single `vibeeye_core::VibeError` (re-exported as `crate::Error` in `vibeeye-app`). Do not create new error enums or wrap errors in redundant `Core` variants.
- **Memory Constraint**: Size the machine for long crawls; the engine performs a bounded soft reset under memory pressure rather than restarting.
- **Exit Strategy**: All missions end with a clean process exit; errors exit nonzero.

## Code Quality & Complexity
- **Local Guardrail**: Before pushing significant refactors, run `cargo-crap --lcov lcov.info --workspace` locally to identify potential complexity regressions.
- **Baseline Updates**: If you intentionally refactor a complex function (e.g., splitting a god function) and the baseline needs updating, regenerate it locally before pushing:
  ```bash
  cargo llvm-cov --workspace --all-features --lcov --output-path lcov.info
  cargo-crap --lcov lcov.info --workspace --exclude '**/tests/**' --format json > .cargo-crap-baseline.json
  git add .cargo-crap-baseline.json
  ```

## Feature Gating
- **surrealdb feature**: All database operations (persistence, search, import/export).
- **embeddings feature**: Semantic chunking, embedding generation, vector/hybrid search (implies surrealdb).
- Default build (no features) — browser tools + crawl to stdout/directory work without external dependencies.

## Prohibitions
- **NO Chromium**: Do not introduce any WebKit/Chromium-based libraries (Playwright, Puppeteer).
- **NO Magic**: Do not use `.env` files for configuration. Use OS Keyring or CLI arguments.
- **NO Drift**: Implement only what is specified in the active Work Package.
