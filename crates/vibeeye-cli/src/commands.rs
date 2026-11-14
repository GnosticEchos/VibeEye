//! CLI command handlers

use anyhow::Result;
use serde::Serialize;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use vibeeye_app::TypedTool;
use vibeeye_app::config::CrawlConfig;
use vibeeye_app::crawl::{self, CrawlOptions};
use vibeeye_app::tools::{ExtractInput, ExtractTool, SnapshotInput, SnapshotTool};
use vibeeye_core::ContentFormat;

use crate::cli::Commands;
#[cfg(feature = "surrealdb")]
use crate::cli::{DbCommands, OutputFormat};
#[cfg(feature = "surrealdb")]
use crate::format::format_value;

/// Exit the process cleanly, bypassing Servo's SpiderMonkey teardown segfault.
/// Servo embeds SpiderMonkey, whose global mutex destructor segfaults during
/// normal process teardown. `std::process::exit` runs atexit handlers, so we
/// use `libc::_exit` which bypasses them entirely.
fn clean_exit() -> ! {
    let _ = std::io::stdout().flush();
    let _ = std::io::stderr().flush();
    unsafe { libc::_exit(0) }
}

/// Return the SurrealDB connection URL.
#[cfg(feature = "surrealdb")]
fn db_url() -> String {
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

#[allow(clippy::too_many_arguments)]
async fn crawl_command(
    url: String,
    config_path: Option<PathBuf>,
    max_depth: Option<u32>,
    max_pages: Option<usize>,
    max_discovered_urls: Option<usize>,
    format: Option<String>,
    output: Option<PathBuf>,
    urls_file: Option<PathBuf>,
    output_urls: Option<PathBuf>,
    respect_robots: Option<bool>,
    requests_per_second: Option<f64>,
    same_origin: Option<bool>,
    timeout: Option<u64>,
    sitemap: Option<bool>,
    #[cfg(feature = "surrealdb")] surrealdb: bool,
    #[cfg(feature = "embeddings")] embed: bool,
    devtools: bool,
    engine: Option<String>,
) -> Result<()> {
    if devtools {
        // SAFETY: called before any threads are spawned (engine starts after this)
        unsafe { std::env::set_var("VIBEYE_DEVTOOLS", "1") };
    }
    tracing::debug!(%url, "crawl command");

    let (_config, profile) = load_profile(config_path.as_deref(), &url)?;
    let content_format = resolve_content_format(format.as_deref(), profile.format.as_deref())?;

    #[cfg(all(feature = "embeddings", feature = "surrealdb"))]
    if embed && !surrealdb {
        return Err(anyhow::anyhow!("--embed requires --surrealdb"));
    }

    let seed_urls = if let Some(ref path) = urls_file {
        read_seed_urls(path)?
    } else {
        vec![]
    };

    #[cfg(feature = "surrealdb")]
    let surreal_output = setup_surreal_output(surrealdb, &profile, &url).await?;

    // Engine selection: servo (default, renders JS) or spider (HTTP-first).
    match engine.as_deref() {
        None | Some("servo") => {}
        #[cfg(feature = "spider-crawl")]
        Some("spider") => {
            let opts = build_crawl_options(
                url,
                seed_urls,
                max_depth,
                max_pages,
                max_discovered_urls,
                content_format,
                respect_robots,
                requests_per_second,
                same_origin,
                timeout,
                sitemap,
                output,
                output_urls,
                profile,
                #[cfg(feature = "surrealdb")]
                surreal_output,
                #[cfg(feature = "embeddings")]
                embed,
            );
            vibeeye_app::crawl::spider_driver::run(opts).await?;
            clean_exit();
        }
        #[cfg(not(feature = "spider-crawl"))]
        Some("spider") => {
            return Err(anyhow::anyhow!(
                "--engine spider requires building with the spider-crawl feature"
            ));
        }
        Some(other) => {
            return Err(anyhow::anyhow!(
                "unknown engine '{other}'; expected servo or spider"
            ));
        }
    }

    let opts = build_crawl_options(
        url,
        seed_urls,
        max_depth,
        max_pages,
        max_discovered_urls,
        content_format,
        respect_robots,
        requests_per_second,
        same_origin,
        timeout,
        sitemap,
        output,
        output_urls,
        profile,
        #[cfg(feature = "surrealdb")]
        surreal_output,
        #[cfg(feature = "embeddings")]
        embed,
    );

    crawl::run(opts).await?;
    clean_exit()
}

#[allow(clippy::too_many_arguments)]
async fn batch_command(
    urls_file: PathBuf,
    format: Option<String>,
    output: Option<PathBuf>,
    timeout: Option<u64>,
    settle_ms: Option<u64>,
    #[cfg(feature = "surrealdb")] surrealdb: bool,
    #[cfg(feature = "surrealdb")] group: Option<String>,
    #[cfg(feature = "embeddings")] embed: bool,
) -> Result<()> {
    tracing::debug!(?urls_file, "batch command");

    let urls = read_seed_urls(&urls_file)?;
    if urls.is_empty() {
        return Err(anyhow::anyhow!("no URLs found in {:?}", urls_file));
    }

    let content_format = resolve_content_format(format.as_deref(), None)?;

    #[cfg(all(feature = "embeddings", feature = "surrealdb"))]
    if embed && !surrealdb {
        return Err(anyhow::anyhow!("--embed requires --surrealdb"));
    }

    #[cfg(feature = "surrealdb")]
    let surreal_output = if surrealdb {
        let group_name =
            group.ok_or_else(|| anyhow::anyhow!("--group is required when using --surrealdb"))?;
        let client = vibeeye_app::db::DbClient::connect(&db_url()).await?;
        client.use_ns_db("vibeeye", "crawl").await?;
        client.bootstrap().await?;
        let mut surreal = vibeeye_app::db::SurrealOutput::new(client, &urls[0], Some(&group_name));
        #[cfg(feature = "embeddings")]
        if embed {
            let config = vibeeye_app::config::embeddings::load_embedding_config()?;
            surreal.embed_config = Some(config);
        }
        Some(surreal)
    } else {
        None
    };

    let mut outputs: Vec<Arc<dyn vibeeye_app::crawl::output::CrawlOutput>> = Vec::new();

    #[cfg(feature = "surrealdb")]
    if let Some(surreal) = surreal_output {
        outputs.push(Arc::new(surreal));
    }

    if let Some(dir) = output {
        let ext = match content_format {
            ContentFormat::Markdown => "md",
            ContentFormat::Html => "html",
            ContentFormat::Text => "txt",
        };
        outputs.push(Arc::new(vibeeye_app::crawl::output::DirectoryOutput::new(
            dir, ext,
        )));
    }

    if outputs.is_empty() {
        outputs.push(Arc::new(vibeeye_app::crawl::output::StdoutOutput));
    }

    let opts = vibeeye_app::batch::BatchOptions {
        urls,
        format: content_format,
        timeout_secs: timeout.unwrap_or(15),
        settle_ms: settle_ms.unwrap_or(2000),
        outputs,
    };

    vibeeye_app::batch::run(opts).await?;
    clean_exit()
}

fn load_profile(
    config_path: Option<&std::path::Path>,
    url: &str,
) -> Result<(CrawlConfig, vibeeye_app::config::CrawlProfile)> {
    let config = CrawlConfig::load(config_path)?;
    let profile = config.resolve(url)?;
    Ok((config, profile))
}

/// Read seed URLs from a file (one per line) or stdin when path is `-`.
fn read_seed_urls(path: &std::path::Path) -> Result<Vec<String>> {
    use std::io::BufRead;

    let is_stdin = path.as_os_str() == "-";
    let reader: Box<dyn std::io::BufRead> = if is_stdin {
        Box::new(std::io::BufReader::new(std::io::stdin()))
    } else {
        let file = std::fs::File::open(path)
            .map_err(|e| anyhow::anyhow!("failed to open urls-file: {e}"))?;
        Box::new(std::io::BufReader::new(file))
    };

    let mut urls = Vec::new();
    for line in reader.lines() {
        let line = line.map_err(|e| anyhow::anyhow!("failed to read urls-file: {e}"))?;
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            urls.push(trimmed.to_string());
        }
    }
    Ok(urls)
}

fn resolve_content_format(
    format: Option<&str>,
    profile_format: Option<&str>,
) -> Result<ContentFormat> {
    let format_str = format.or(profile_format).unwrap_or("markdown");
    match format_str {
        "markdown" => Ok(ContentFormat::Markdown),
        "html" => Ok(ContentFormat::Html),
        "text" => Ok(ContentFormat::Text),
        other => Err(anyhow::anyhow!(
            "unknown content format '{other}'; expected markdown, html, or text"
        )),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_crawl_options(
    url: String,
    seed_urls: Vec<String>,
    max_depth: Option<u32>,
    max_pages: Option<usize>,
    max_discovered_urls: Option<usize>,
    content_format: ContentFormat,
    respect_robots: Option<bool>,
    requests_per_second: Option<f64>,
    same_origin: Option<bool>,
    timeout: Option<u64>,
    sitemap: Option<bool>,
    output: Option<PathBuf>,
    output_urls: Option<PathBuf>,
    profile: vibeeye_app::config::CrawlProfile,
    #[cfg(feature = "surrealdb")] surreal_output: Option<vibeeye_app::db::SurrealOutput>,
    #[cfg(feature = "embeddings")] embed: bool,
) -> CrawlOptions {
    let outputs = build_outputs(
        content_format,
        output,
        output_urls,
        &profile,
        #[cfg(feature = "surrealdb")]
        surreal_output,
        #[cfg(feature = "embeddings")]
        embed,
    );

    CrawlOptions {
        url,
        seed_urls,
        max_depth: max_depth.or(profile.max_depth),
        max_pages: max_pages.or(profile.max_pages),
        max_discovered_urls,
        format: content_format,
        respect_robots: respect_robots.or(profile.respect_robots).unwrap_or(false),
        requests_per_second: requests_per_second
            .or(profile.requests_per_second)
            .unwrap_or(2.0),
        same_origin: same_origin.or(profile.same_origin).unwrap_or(true),
        timeout_secs: timeout.or(profile.timeout).unwrap_or(15),
        use_sitemap: sitemap.or(profile.sitemap).unwrap_or(false),
        settle_ms: 2000,
        outputs,
    }
}

fn build_outputs(
    content_format: ContentFormat,
    output: Option<PathBuf>,
    output_urls: Option<PathBuf>,
    profile: &vibeeye_app::config::CrawlProfile,
    #[cfg(feature = "surrealdb")] surreal_output: Option<vibeeye_app::db::SurrealOutput>,
    #[cfg(feature = "embeddings")] embed: bool,
) -> Vec<std::sync::Arc<dyn vibeeye_app::crawl::output::CrawlOutput>> {
    use std::sync::Arc;
    use vibeeye_app::crawl::output::{CrawlOutput, DirectoryOutput, StdoutOutput, UrlListOutput};

    let mut outputs: Vec<Arc<dyn CrawlOutput>> = Vec::new();

    #[cfg(feature = "surrealdb")]
    if let Some(mut surreal) = surreal_output {
        #[cfg(feature = "embeddings")]
        if embed {
            surreal.embed_config = profile.embeddings.clone();
        }
        outputs.push(Arc::new(surreal));
    }

    if let Some(path) = output_urls {
        outputs.push(Arc::new(UrlListOutput::new(path)));
    }

    let dir = output.or_else(|| profile.output.clone().map(PathBuf::from));
    if let Some(dir) = dir {
        let ext = match content_format {
            ContentFormat::Markdown => "md",
            ContentFormat::Html => "html",
            ContentFormat::Text => "txt",
        };
        outputs.push(Arc::new(DirectoryOutput::new(dir, ext)));
    }

    if outputs.is_empty() {
        outputs.push(Arc::new(StdoutOutput));
    }

    outputs
}

#[cfg(feature = "surrealdb")]
async fn setup_surreal_output(
    surrealdb: bool,
    profile: &vibeeye_app::config::CrawlProfile,
    url: &str,
) -> Result<Option<vibeeye_app::db::SurrealOutput>> {
    if !surrealdb {
        return Ok(None);
    }
    let client = vibeeye_app::db::DbClient::connect(&db_url()).await?;
    client
        .use_ns_db(
            profile.surrealdb_ns.as_deref().unwrap_or("vibeeye"),
            profile.surrealdb_db.as_deref().unwrap_or("crawl"),
        )
        .await?;
    client.bootstrap().await?;
    Ok(Some(vibeeye_app::db::SurrealOutput::new(
        client,
        url,
        profile.group.as_deref(),
    )))
}

#[cfg(feature = "embeddings")]
async fn import_command(source: PathBuf, group: String) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect(&db_url()).await?;
    client.use_ns_db("vibeeye", "crawl").await?;
    client.bootstrap().await?;

    let source = if source.extension().and_then(|e| e.to_str()) == Some("surql") {
        vibeeye_app::db::import::ImportSource::SurqlFile(&source)
    } else if source.join("manifest.json").exists() {
        vibeeye_app::db::import::ImportSource::OutputDirectory(&source)
    } else {
        vibeeye_app::db::import::ImportSource::TextDirectory(&source)
    };

    vibeeye_app::db::import::import(&client, &group, source).await?;
    println!("Imported into group: {}", group);
    Ok(())
}

#[cfg(feature = "embeddings")]
async fn export_command(target: PathBuf, group: Option<String>) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect(&db_url()).await?;
    client.use_ns_db("vibeeye", "crawl").await?;
    client.bootstrap().await?;

    let mut file = std::fs::File::create(&target)?;

    if let Some(group) = group {
        vibeeye_app::db::export::export_group(&client, &group, &mut file).await?;
    } else {
        let groups = client.list_groups().await?;
        for group in groups {
            vibeeye_app::db::export::export_group(&client, &group, &mut file).await?;
        }
    }
    println!("Exported to: {}", target.display());
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_command(command: DbCommands) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect(&db_url()).await?;
    client.use_ns_db("vibeeye", "crawl").await?;
    // Bootstrap so `db` subcommands work against a fresh/reset database
    // (migrations create any missing tables).
    client.bootstrap().await?;

    match command {
        DbCommands::List => db_list(&client).await,
        DbCommands::Status { group } => db_status(&client, &group).await,
        DbCommands::Query {
            query,
            group,
            limit,
            format,
        } => db_query(&client, query, group, limit, format).await,
        #[cfg(feature = "embeddings")]
        DbCommands::Vector {
            query,
            group,
            limit,
            format,
        } => db_vector(&client, query, group, limit, format).await,
        #[cfg(feature = "embeddings")]
        DbCommands::Hybrid {
            query,
            group,
            limit,
            bm25_limit,
            mode,
            format,
        } => db_hybrid(&client, query, group, limit, bm25_limit, mode, format).await,
        DbCommands::Reset { group } => db_reset(&client, &group).await,
        DbCommands::ResetAll => db_reset_all(&client).await,
    }
}

#[cfg(feature = "surrealdb")]
async fn db_list(client: &vibeeye_app::db::DbClient) -> Result<()> {
    let groups = client.list_groups().await?;
    println!(
        "{}",
        format_value(&serde_json::to_value(&groups)?, OutputFormat::Json)
    );
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_status(client: &vibeeye_app::db::DbClient, group: &str) -> Result<()> {
    let stats = client.group_stats(group).await?;
    println!(
        "{}",
        format_value(&serde_json::to_value(&stats)?, OutputFormat::Json)
    );
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_query(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    format: OutputFormat,
) -> Result<()> {
    let results = client.bm25_search(group.as_deref(), &query, limit).await?;
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(all(feature = "surrealdb", feature = "embeddings"))]
async fn db_vector(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    format: OutputFormat,
) -> Result<()> {
    let config = vibeeye_app::config::embeddings::load_embedding_config()?;
    let provider = vibeeye_app::embed::EmbeddingProvider::new(&config)?;
    let embedding = provider.embed_single(&query).await?;
    let results = client
        .knn_search(group.as_deref(), &embedding, limit)
        .await?;
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(all(feature = "surrealdb", feature = "embeddings"))]
async fn db_hybrid(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    bm25_limit: usize,
    mode: String,
    format: OutputFormat,
) -> Result<()> {
    let config = vibeeye_app::config::embeddings::load_embedding_config()?;
    let provider = vibeeye_app::embed::EmbeddingProvider::new(&config)?;
    let embedding = provider.embed_single(&query).await?;
    let results = match mode.as_str() {
        "cascade" => {
            client
                .hybrid_search(group.as_deref(), &query, &embedding, bm25_limit, limit)
                .await?
        }
        "rrf" => {
            client
                .rrf_search(
                    group.as_deref(),
                    &query,
                    &embedding,
                    bm25_limit,
                    limit,
                    limit,
                )
                .await?
        }
        other => {
            return Err(anyhow::anyhow!(
                "unknown hybrid mode '{other}'; expected cascade or rrf"
            ));
        }
    };
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_reset(client: &vibeeye_app::db::DbClient, group: &str) -> Result<()> {
    client.reset_group(group).await?;
    println!("Reset group: {}", group);
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_reset_all(client: &vibeeye_app::db::DbClient) -> Result<()> {
    client.reset_all().await?;
    println!("Reset all groups");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibeeye_app::config::CrawlProfile;
    use vibeeye_core::ContentFormat;

    #[test]
    fn test_unknown_format_errors() {
        assert!(resolve_content_format(Some("xml"), None).is_err());
        assert!(resolve_content_format(Some("markdown"), None).is_ok());
        assert!(resolve_content_format(None, Some("pdf")).is_err());
        assert!(resolve_content_format(None, None).is_ok());
    }

    // ── build_outputs tests ─────────────────────────────────────────────

    fn call_build_outputs(
        format: ContentFormat,
        output: Option<PathBuf>,
        profile: &CrawlProfile,
    ) -> Vec<std::sync::Arc<dyn vibeeye_app::crawl::output::CrawlOutput>> {
        #[cfg(feature = "surrealdb")]
        return build_outputs(format, output, None, profile, None, false);
        #[cfg(not(feature = "surrealdb"))]
        return build_outputs(format, output, None, profile);
    }

    #[test]
    fn test_build_outputs_stdout_fallback() {
        let outputs = call_build_outputs(ContentFormat::Markdown, None, &CrawlProfile::default());
        assert_eq!(outputs.len(), 1);
    }

    #[test]
    fn test_build_outputs_directory() {
        let outputs = call_build_outputs(
            ContentFormat::Html,
            Some(PathBuf::from("/tmp/out")),
            &CrawlProfile::default(),
        );
        assert_eq!(outputs.len(), 1);
    }

    #[test]
    fn test_build_outputs_profile_dir_fallback() {
        let profile = CrawlProfile {
            output: Some("/tmp/profile_out".to_string()),
            ..Default::default()
        };
        let outputs = call_build_outputs(ContentFormat::Text, None, &profile);
        assert_eq!(outputs.len(), 1);
    }

    // ── DB command tests ────────────────────────────────────────────────

    #[cfg(feature = "surrealdb")]
    mod db_tests {
        use super::*;
        use vibeeye_app::db::DbClient;

        async fn setup_db() -> Result<DbClient> {
            let db = DbClient::connect_mem().await?;
            db.use_ns_db("vibeeye", "crawl").await?;
            db.bootstrap().await?;
            Ok(db)
        }

        #[tokio::test]
        async fn test_db_list_empty() -> Result<()> {
            let client = setup_db().await?;
            db_list(&client).await?;
            Ok(())
        }

        #[tokio::test]
        async fn test_db_status_empty() -> Result<()> {
            let client = setup_db().await?;
            db_status(&client, "test-group").await?;
            Ok(())
        }

        #[tokio::test]
        async fn test_db_reset_nonexistent() -> Result<()> {
            let client = setup_db().await?;
            db_reset(&client, "nonexistent").await?;
            Ok(())
        }

        #[tokio::test]
        async fn test_db_reset_all_empty() -> Result<()> {
            let client = setup_db().await?;
            db_reset_all(&client).await?;
            Ok(())
        }

        #[tokio::test]
        async fn test_export_command_single_group() -> Result<()> {
            let client = setup_db().await?;
            let mut buf = Vec::new();
            // Empty/unknown groups are an error, not a silent empty file.
            let err = vibeeye_app::db::export::export_group(&client, "test", &mut buf).await;
            assert!(err.is_err(), "exporting a group with no pages must fail");
            Ok(())
        }
    }
}
