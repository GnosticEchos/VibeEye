//! CLI command dispatch and browser tool commands. Crawl/batch and DB
//! commands live in the `crawl` and `db` submodules.

use anyhow::Result;
use serde::Serialize;
use std::io::Write;

use vibeeye_app::TypedTool;
use vibeeye_app::tools::{ExtractInput, ExtractTool, SnapshotInput, SnapshotTool};

use crate::cli::Commands;

mod crawl;
mod crawl_retry;
mod db;

use crawl::{batch_command, crawl_command};
#[cfg(feature = "surrealdb")]
use db::db_command;
#[cfg(feature = "embeddings")]
use db::{export_command, import_command};

/// Exit the process cleanly, bypassing Servo's SpiderMonkey teardown segfault.
/// Servo embeds SpiderMonkey, whose global mutex destructor segfaults during
/// normal process teardown. `std::process::exit` runs atexit handlers, so we
/// use `libc::_exit` which bypasses them entirely.
pub(super) fn clean_exit() -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    unsafe { libc::_exit(0) }
}

/// Return the SurrealDB connection URL.
#[cfg(feature = "surrealdb")]
pub(super) fn db_url() -> String {
    vibeeye_app::config::resolve_db_url()
}

/// Run the selected command
pub async fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Snapshot { url } => snapshot(url).await,
        Commands::Extract { url, format } => extract(url, format).await,
        other => handle_complex_command(other).await,
    }
}

async fn handle_complex_command(command: Commands) -> Result<()> {
    match command {
        Commands::Crawl {
            url,
            config,
            max_depth,
            max_pages,
            max_discovered_urls,
            format,
            output,
            urls_file,
            output_urls,
            respect_robots,
            requests_per_second,
            same_origin,
            timeout,
            sitemap,
            #[cfg(feature = "surrealdb")]
            surrealdb,
            #[cfg(feature = "embeddings")]
            embed,
            devtools,
            engine,
            exclude,
            #[cfg(feature = "surrealdb")]
            retry_group,
            #[cfg(feature = "surrealdb")]
            retry_category,
            #[cfg(feature = "surrealdb")]
            retry_limit,
        } => {
            crawl_command(
                url,
                config,
                max_depth,
                max_pages,
                max_discovered_urls,
                format,
                output,
                urls_file,
                output_urls,
                respect_robots,
                requests_per_second,
                same_origin,
                timeout,
                sitemap,
                #[cfg(feature = "surrealdb")]
                surrealdb,
                #[cfg(feature = "embeddings")]
                embed,
                devtools,
                engine,
                exclude,
                #[cfg(feature = "surrealdb")]
                retry_group,
                #[cfg(feature = "surrealdb")]
                retry_category,
                #[cfg(feature = "surrealdb")]
                retry_limit,
            )
            .await
        }
        Commands::Batch {
            urls_file,
            format,
            output,
            timeout,
            settle_ms,
            #[cfg(feature = "surrealdb")]
            surrealdb,
            #[cfg(feature = "surrealdb")]
            group,
            #[cfg(feature = "embeddings")]
            embed,
        } => {
            batch_command(
                urls_file,
                format,
                output,
                timeout,
                settle_ms,
                #[cfg(feature = "surrealdb")]
                surrealdb,
                #[cfg(feature = "surrealdb")]
                group,
                #[cfg(feature = "embeddings")]
                embed,
            )
            .await
        }
        #[cfg(feature = "surrealdb")]
        Commands::Db { command } => db_command(command).await,
        #[cfg(feature = "embeddings")]
        Commands::Import { source, group } => import_command(source, group).await,
        #[cfg(feature = "embeddings")]
        Commands::Export { target, group } => export_command(target, group).await,
        _ => unreachable!("simple commands should be handled in run()"),
    }
}

async fn snapshot(url: String) -> Result<()> {
    tracing::debug!(%url, "snapshot command");
    let tool = SnapshotTool;
    let input = SnapshotInput { url };
    let output = TypedTool::execute(&tool, input).await?;
    tracing::debug!(title = ?output.title, html_len = output.html.len(), "snapshot complete");
    print_json(&output)
}

async fn extract(url: String, format: String) -> Result<()> {
    tracing::debug!(%url, %format, "extract command");
    let tool = ExtractTool;
    let input = ExtractInput { url, format };
    let output = TypedTool::execute(&tool, input).await?;
    tracing::debug!(content_len = output.content.len(), "extract complete");
    print_json(&output)
}

fn print_json<T: Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    clean_exit()
}
