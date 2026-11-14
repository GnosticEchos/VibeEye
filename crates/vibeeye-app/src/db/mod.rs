//! SurrealDB embedded storage for crawled content.
//!
//! Feature-gated behind `surrealdb`. All operations use a single database
//! with a `group` field for logical crawl isolation.

pub mod client;
pub mod export;
pub mod ids;
pub mod import;
pub mod migrations;
pub mod models;
pub mod ops;
pub mod output;
pub mod schema;
pub mod util;

pub use client::DbClient;
pub use models::{LinkRecord, PageRecord, QueryResult};
pub use output::SurrealOutput;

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
