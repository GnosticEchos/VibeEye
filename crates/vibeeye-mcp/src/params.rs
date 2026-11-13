//! Tool parameter structs (schemars-derived input schemas).

use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[cfg(feature = "surrealdb")]
fn default_limit() -> u64 {
    10
}

#[cfg(feature = "embeddings")]
fn default_bm25_limit() -> u64 {
    50
}

#[cfg(feature = "surrealdb")]
fn default_true() -> bool {
    true
}

#[cfg(feature = "surrealdb")]
fn default_false() -> bool {
    false
}

/// Convert a serializable params struct into the JSON map the ToolRegistry
/// expects.
pub(crate) trait IntoMap {
    fn into_map(self) -> serde_json::Map<String, serde_json::Value>;
}

impl<T: Serialize> IntoMap for T {
    fn into_map(self) -> serde_json::Map<String, serde_json::Value> {
        match serde_json::to_value(self).unwrap_or(serde_json::Value::Null) {
            serde_json::Value::Object(map) => map,
            _ => serde_json::Map::new(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrowserNavigateParams {
    /// URL to navigate to
    pub url: String,
    /// Optional wait condition (stub for WP05)
    #[serde(default)]
    pub wait_until: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrowserSnapshotParams {
    /// URL to capture (if not already navigated)
    pub url: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct BrowserExtractParams {
    /// URL to extract content from
    pub url: String,
    /// Output format: markdown, html, or text
    #[serde(default = "default_format")]
    pub format: String,
}

fn default_format() -> String {
    "markdown".to_string()
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbQueryParams {
    /// Search query string
    pub query: String,
    /// Group to search (all groups if omitted)
    #[serde(default)]
    pub group: Option<String>,
    /// Maximum results
    #[serde(default = "default_limit")]
    pub limit: u64,
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbStatusParams {
    /// Group name
    pub group: String,
}

#[cfg(feature = "embeddings")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbHybridParams {
    /// Search query string
    pub query: String,
    /// Group to search (all groups if omitted)
    #[serde(default)]
    pub group: Option<String>,
    /// Maximum final results
    #[serde(default = "default_limit")]
    pub limit: u64,
    /// BM25 candidate pool size
    #[serde(default = "default_bm25_limit")]
    pub bm25_limit: u64,
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbExportParams {
    /// Group name
    pub group: String,
    /// Output file path
    pub target_path: String,
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbImportParams {
    /// Group name
    pub group: String,
    /// Source file (.surql export) or output directory path
    pub source_path: String,
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct CrawlParams {
    /// Seed URL to start crawling from
    pub url: String,
    /// Maximum crawl depth (omit for unlimited)
    #[serde(default)]
    pub max_depth: Option<u32>,
    /// Maximum pages to crawl (omit for unlimited)
    #[serde(default)]
    pub max_pages: Option<u64>,
    /// Target group name (informational; the CLI derives it from the URL and
    /// crawl.toml domain profile)
    #[serde(default)]
    pub group: Option<String>,
    /// Persist to SurrealDB (default: true)
    #[serde(default = "default_true")]
    pub surrealdb: bool,
    /// Generate embeddings after crawl (implies --surrealdb)
    #[serde(default = "default_false")]
    pub embed: bool,
}

#[cfg(feature = "surrealdb")]
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct DbResetParams {
    /// Group name
    pub group: String,
}

#[cfg(all(test, feature = "surrealdb"))]
mod tests {
    use super::*;

    #[test]
    fn test_crawl_cli_suggestion_no_group_flag() {
        let args = CrawlParams {
            url: "https://example.com".to_string(),
            max_depth: None,
            max_pages: None,
            group: Some("example_com".to_string()),
            surrealdb: true,
            embed: false,
        };
        let cmd = crate::server::crawl_cli_suggestion(&args);
        assert_eq!(cmd, "vibe-eye crawl 'https://example.com' --surrealdb");
        assert!(!cmd.contains("--group"), "crawl has no --group flag");
    }

    #[test]
    fn test_crawl_cli_suggestion_embed_implies_surrealdb() {
        let args = CrawlParams {
            url: "https://example.com".to_string(),
            max_depth: Some(2),
            max_pages: Some(100),
            group: None,
            surrealdb: false,
            embed: true,
        };
        let cmd = crate::server::crawl_cli_suggestion(&args);
        assert_eq!(
            cmd,
            "vibe-eye crawl 'https://example.com' --max-depth 2 --max-pages 100 --surrealdb --embed"
        );
    }

    #[test]
    fn test_shell_escape_single_quotes() {
        assert_eq!(crate::server::shell_escape("it's"), "'it'\\''s'");
    }
}
