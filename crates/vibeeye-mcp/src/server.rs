//! VibeEye MCP server built on the official rmcp SDK.
//!
//! rmcp auto-negotiates: legacy 2025-xx clients use the `initialize`
//! handshake; 2026-07-28 clients use per-request `_meta`. Both work.

use rmcp::{
    ErrorData as McpError, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::*,
    tool, tool_handler, tool_router,
    transport::stdio,
};
use vibeeye_app::ToolRegistry;

use crate::params::*;

#[derive(Clone)]
pub struct VibeEyeMcp {
    registry: std::sync::Arc<ToolRegistry>,
    #[cfg(feature = "surrealdb")]
    db: vibeeye_app::db::DbClient,
    tool_router: ToolRouter<Self>,
}

impl VibeEyeMcp {
    #[cfg(feature = "surrealdb")]
    pub fn new(db: vibeeye_app::db::DbClient) -> Self {
        #[cfg(feature = "embeddings")]
        let router = Self::tool_router() + Self::db_router() + Self::embed_router();
        #[cfg(not(feature = "embeddings"))]
        let router = Self::tool_router() + Self::db_router();
        Self {
            registry: std::sync::Arc::new(ToolRegistry::new()),
            db,
            tool_router: router,
        }
    }

    #[cfg(not(feature = "surrealdb"))]
    pub fn new() -> Self {
        Self {
            registry: std::sync::Arc::new(ToolRegistry::new()),
            tool_router: Self::tool_router(),
        }
    }

    async fn run_browser_tool(
        &self,
        name: &str,
        args: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let output = self
            .registry
            .execute(name, serde_json::Value::Object(args))
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&output)
    }
}

#[tool_router]
impl VibeEyeMcp {
    /// Return the current page URL, title, and body text
    #[tool(name = "browser_snapshot")]
    async fn browser_snapshot(
        &self,
        Parameters(args): Parameters<BrowserSnapshotParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_browser_tool("browser_snapshot", args.into_map())
            .await
    }

    /// Extract page content as Markdown, HTML, or plain text
    #[tool(name = "browser_extract")]
    async fn browser_extract(
        &self,
        Parameters(args): Parameters<BrowserExtractParams>,
    ) -> Result<CallToolResult, McpError> {
        self.run_browser_tool("browser_extract", args.into_map())
            .await
    }
}

#[cfg(feature = "surrealdb")]
#[tool_router(router = db_router)]
impl VibeEyeMcp {
    /// Full-text search (BM25) over crawled pages in SurrealDB. Returns
    /// matching pages with relevance scores. Optional group filter.
    #[tool(name = "db_query")]
    async fn db_query(
        &self,
        Parameters(args): Parameters<DbQueryParams>,
    ) -> Result<CallToolResult, McpError> {
        let results = self
            .db
            .bm25_search(args.group.as_deref(), &args.query, args.limit as usize)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&results)
    }

    /// List all crawl groups stored in SurrealDB.
    #[tool(name = "db_list")]
    async fn db_list(&self) -> Result<CallToolResult, McpError> {
        let groups = self
            .db
            .list_groups()
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&groups)
    }

    /// Show statistics (page count, link count, chunk count) for a crawl group.
    #[tool(name = "db_status")]
    async fn db_status(
        &self,
        Parameters(args): Parameters<DbStatusParams>,
    ) -> Result<CallToolResult, McpError> {
        let stats = self
            .db
            .group_stats(&args.group)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&stats)
    }

    /// Export crawl data for a group to a SurQL file. For large exports,
    /// prefer `vibe-eye export <path> -g <name>` in the terminal.
    #[tool(name = "db_export")]
    async fn db_export(
        &self,
        Parameters(args): Parameters<DbExportParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut file = std::fs::File::create(&args.target_path)
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        vibeeye_app::db::export::export_group(&self.db, &args.group, &mut file)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&serde_json::json!({"status": "exported", "path": args.target_path}))
    }

    /// Import crawl data from a .surql export or output directory into
    /// SurrealDB. Equivalent CLI: `vibe-eye import <source> -g <name>`.
    #[tool(name = "db_import")]
    async fn db_import(
        &self,
        Parameters(args): Parameters<DbImportParams>,
    ) -> Result<CallToolResult, McpError> {
        let path = std::path::Path::new(&args.source_path);
        let source = if path.extension().and_then(|e| e.to_str()) == Some("surql") {
            vibeeye_app::db::import::ImportSource::SurqlFile(path)
        } else {
            vibeeye_app::db::import::ImportSource::OutputDirectory(path)
        };
        vibeeye_app::db::import::import(&self.db, &args.group, source)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&serde_json::json!({"status": "imported", "path": args.source_path}))
    }

    /// Prepare a BFS web crawl for the user to run in their terminal. Crawls
    /// are intentionally NOT executed inside MCP: they are long-running and
    /// would block the agent session. Returns a ready-to-run CLI command.
    #[tool(name = "crawl")]
    async fn crawl(
        &self,
        Parameters(args): Parameters<CrawlParams>,
    ) -> Result<CallToolResult, McpError> {
        let group = vibeeye_app::db::util::derive_group(&args.url, args.group.as_deref());
        text_result(&serde_json::json!({
            "status": "needs_cli",
            "reason": "Crawls are long-running operations that can tie up MCP resources and block the agent session. Run this in your terminal for full control, progress output, and proper process lifecycle management.",
            "suggested_cli": crawl_cli_suggestion(&args),
            "url": args.url,
            "group": group,
            "note": "The crawl group is derived from the URL and your crawl.toml domain profile; there is no --group flag on `vibe-eye crawl`.",
            "max_depth": args.max_depth,
            "max_pages": args.max_pages,
            "embed": args.embed,
        }))
    }

    /// PERMANENTLY DELETE all data for a crawl group. Not executable via MCP:
    /// destructive operations are CLI-only so they require a human at the
    /// terminal. Returns the CLI command to run.
    #[tool(name = "db_reset")]
    async fn db_reset(
        &self,
        Parameters(args): Parameters<DbResetParams>,
    ) -> Result<CallToolResult, McpError> {
        text_result(&serde_json::json!({
            "status": "needs_cli",
            "reason": "Destructive database operations are CLI-only. This prevents accidental or agent-initiated data loss.",
            "suggested_cli": format!("vibe-eye db reset {}", shell_escape(&args.group)),
            "group": args.group,
        }))
    }

    /// PERMANENTLY DELETE ALL DATA in SurrealDB. Not executable via MCP:
    /// destructive operations are CLI-only. Returns the CLI command to run.
    #[tool(name = "db_reset_all")]
    async fn db_reset_all(&self) -> Result<CallToolResult, McpError> {
        text_result(&serde_json::json!({
            "status": "needs_cli",
            "reason": "Destructive database operations are CLI-only. This prevents accidental or agent-initiated data loss.",
            "suggested_cli": "vibe-eye db reset-all",
        }))
    }
}

#[cfg(feature = "embeddings")]
#[tool_router(router = embed_router)]
impl VibeEyeMcp {
    /// Vector similarity search over chunk embeddings. Converts the query to
    /// an embedding and finds semantically similar chunks. Optional group filter.
    #[tool(name = "db_vector")]
    async fn db_vector(
        &self,
        Parameters(args): Parameters<DbQueryParams>,
    ) -> Result<CallToolResult, McpError> {
        let provider = load_embedding_provider().await?;
        let embedding = provider
            .embed_single(&args.query)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        let results = self
            .db
            .knn_search(args.group.as_deref(), &embedding, args.limit as usize)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&results)
    }

    /// Hybrid search combining keyword and semantic matching. mode=rrf
    /// (default): independent retrieval paths fused by reciprocal rank.
    /// mode=cascade: BM25 pre-filter then vector rerank. Optional group filter.
    #[tool(name = "db_hybrid")]
    async fn db_hybrid(
        &self,
        Parameters(args): Parameters<DbHybridParams>,
    ) -> Result<CallToolResult, McpError> {
        let provider = load_embedding_provider().await?;
        let embedding = provider
            .embed_single(&args.query)
            .await
            .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        let results = match args.mode.as_str() {
            "cascade" => {
                self.db
                    .hybrid_search(
                        args.group.as_deref(),
                        &args.query,
                        &embedding,
                        args.bm25_limit as usize,
                        args.limit as usize,
                    )
                    .await
            }
            "rrf" => {
                self.db
                    .rrf_search(
                        args.group.as_deref(),
                        &args.query,
                        &embedding,
                        args.bm25_limit as usize,
                        args.limit as usize,
                        args.limit as usize,
                    )
                    .await
            }
            other => {
                return Err(McpError::invalid_params(
                    format!("unknown mode '{other}'; expected cascade or rrf"),
                    None,
                ));
            }
        }
        .map_err(|e| McpError::internal_error(e.to_string(), None))?;
        text_result(&results)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for VibeEyeMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::from_build_env())
            .with_instructions(
                "VibeEye: headless Servo browser tools (navigate/snapshot/extract) plus \
                 SurrealDB crawl search. Crawls and destructive DB operations are CLI-only; \
                 the corresponding tools return a ready-to-run `vibe-eye` command."
                    .to_string(),
            )
    }
}

/// Build the CLI suggestion for a crawl request. `vibe-eye crawl` has no
/// `--group` flag (the group comes from the crawl.toml domain profile), and
/// `--embed` requires `--surrealdb`.
#[cfg(feature = "surrealdb")]
pub(crate) fn crawl_cli_suggestion(args: &CrawlParams) -> String {
    let mut cmd = format!("vibe-eye crawl {}", shell_escape(&args.url));
    if let Some(d) = args.max_depth {
        cmd.push_str(&format!(" --max-depth {d}"));
    }
    if let Some(p) = args.max_pages {
        cmd.push_str(&format!(" --max-pages {p}"));
    }
    if args.surrealdb || args.embed {
        cmd.push_str(" --surrealdb");
    }
    if args.embed {
        cmd.push_str(" --embed");
    }
    cmd
}

/// POSIX single-quote escaping for shell suggestions.
#[cfg(feature = "surrealdb")]
pub(crate) fn shell_escape(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn text_result<T: serde::Serialize>(output: &T) -> Result<CallToolResult, McpError> {
    let text =
        serde_json::to_string(output).map_err(|e| McpError::internal_error(e.to_string(), None))?;
    Ok(CallToolResult::success(vec![
        rmcp::model::ContentBlock::text(text),
    ]))
}

#[cfg(feature = "embeddings")]
async fn load_embedding_provider() -> Result<vibeeye_app::embed::EmbeddingProvider, McpError> {
    let config = vibeeye_app::config::embeddings::load_embedding_config()
        .map_err(|e| McpError::internal_error(e.to_string(), None))?;
    vibeeye_app::embed::EmbeddingProvider::new(&config)
        .map_err(|e| McpError::internal_error(e.to_string(), None))
}

pub async fn serve() -> anyhow::Result<()> {
    // stdout carries MCP protocol messages; logs must go to stderr.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    #[cfg(feature = "surrealdb")]
    let handler = {
        let db_url = vibeeye_app::config::resolve_db_url();
        let client = vibeeye_app::db::DbClient::connect(&db_url).await?;
        client.use_ns_db("vibeeye", "crawl").await?;
        // Same startup contract as the CLI: schema must exist and be current.
        client.bootstrap().await?;
        VibeEyeMcp::new(client)
    };
    #[cfg(not(feature = "surrealdb"))]
    let handler = VibeEyeMcp::new();

    let service = handler.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
