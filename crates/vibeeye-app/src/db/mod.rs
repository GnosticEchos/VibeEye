//! SurrealDB embedded storage for crawled content.
//!
//! Feature-gated behind `surrealdb`. All operations use a single database
//! with a `group` field for logical crawl isolation.

pub mod audit;
pub mod client;
mod commands;
mod failures;
#[cfg(feature = "embeddings")]
mod expansion;
pub mod export;
pub mod ids;
pub mod import;
pub mod migrations;
pub mod models;
pub mod output;
mod queries;
pub mod retry;
pub mod schema;
mod search;
#[cfg(feature = "embeddings")]
mod search_text;
pub mod util;

#[cfg(test)]
mod expansion_tests;
#[cfg(test)]
mod ops_tests;

pub use client::DbClient;
pub use models::{LinkRecord, PageRecord, QueryResult};
pub use output::SurrealOutput;
#[cfg(feature = "embeddings")]
pub use search_text::HybridMode;

#[cfg(test)]
pub(crate) fn unique_test_db() -> String {
    // mem:// connections share one in-process store, so parallel tests need
    // distinct databases to isolate schema and data.
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    format!(
        "t{}_{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    )
}
