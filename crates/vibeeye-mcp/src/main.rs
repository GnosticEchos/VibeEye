//! VibeEye MCP server entry point (rmcp, stdio transport).

mod params;
mod server;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    server::serve().await
}
