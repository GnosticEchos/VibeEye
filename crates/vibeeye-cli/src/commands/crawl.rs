//! Crawl and batch commands plus the shared option/output builders.

use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;

use vibeeye_app::config::CrawlConfig;
use vibeeye_app::crawl::{self, CrawlOptions};
use vibeeye_core::ContentFormat;

use super::clean_exit;
#[cfg(feature = "surrealdb")]
use super::db_url;

#[allow(clippy::too_many_arguments)]
pub(super) async fn crawl_command(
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
    exclude: Vec<String>,
) -> Result<()> {
    if devtools {
        // SAFETY: called before any threads are spawned (engine starts after this)
        unsafe { std::env::set_var("VIBEYE_DEVTOOLS", "1") };
    }
    tracing::debug!(%url, "crawl command");

    let (_config, profile) = load_profile(config_path.as_deref(), &url)?;
    let content_format = resolve_content_format(format.as_deref(), profile.format.as_deref())?;

    // Exclusion rules: config (union across global/domain/subdomain) plus any
    // --exclude flags. Compiled up front so a bad pattern fails before the
    // crawl starts rather than silently over- or under-filtering.
    let mut patterns = profile.exclude.clone().unwrap_or_default();
    patterns.extend(exclude.iter().cloned());
    let url_rules = crawl::UrlRules::new(&patterns)
        .map_err(|e| anyhow::anyhow!("invalid exclusion pattern: {e}"))?;
    if !url_rules.is_empty() {
        tracing::info!(
            rules = url_rules.len(),
            patterns = %url_rules.patterns().collect::<Vec<_>>().join(" | "),
            "URL exclusion rules active"
        );
    }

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
    #[cfg(feature = "surrealdb")]
    let summary_output = surreal_output.clone();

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
                url_rules,
            );
            vibeeye_app::crawl::spider_driver::run(opts).await?;
            #[cfg(feature = "surrealdb")]
            if let Some(output) = &summary_output {
                print_crawl_summary(output).await;
            }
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
        url_rules,
    );

    crawl::run(opts).await?;
    #[cfg(feature = "surrealdb")]
    if let Some(output) = &summary_output {
        print_crawl_summary(output).await;
    }
    clean_exit()
}

/// Final crawl summary on stdout (the library itself only logs via tracing,
/// so the CLI owns user-facing output).
#[cfg(feature = "surrealdb")]
async fn print_crawl_summary(output: &vibeeye_app::db::SurrealOutput) {
    match output.client.group_stats(&output.group).await {
        Ok(stats) => {
            let summary = serde_json::json!({
                "group": output.group,
                "page_count": stats.page_count,
                "link_count": stats.link_count,
                "chunk_count": stats.chunk_count,
            });
            println!("{summary}");
        }
        Err(e) => tracing::warn!(error = %e, "failed to read crawl summary"),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn batch_command(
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
        let client = vibeeye_app::db::DbClient::connect_default().await?;
        #[cfg_attr(not(feature = "embeddings"), allow(unused_mut))]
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
        let ext = content_format.extension();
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
    format_str.parse().map_err(|e: String| anyhow::anyhow!(e))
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
    url_rules: crawl::UrlRules,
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
        language_policy: crawl::LanguagePolicy::new(
            profile.default_language.as_deref(),
            profile.allowed_languages.as_deref(),
        ),
        url_rules,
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
    #[cfg_attr(not(feature = "embeddings"), allow(unused_mut))]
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
        let ext = content_format.extension();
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
    let client = vibeeye_app::db::DbClient::connect_ready(
        &db_url(),
        profile.surrealdb_ns.as_deref().unwrap_or("vibeeye"),
        profile.surrealdb_db.as_deref().unwrap_or("crawl"),
    )
    .await?;
    Ok(Some(vibeeye_app::db::SurrealOutput::new(
        client,
        url,
        profile.group.as_deref(),
    )))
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
}
