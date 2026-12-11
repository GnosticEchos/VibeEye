#[cfg(feature = "surrealdb")]
use anyhow::Result;

#[cfg(feature = "surrealdb")]
use super::db_url;
#[cfg(feature = "surrealdb")]
use vibeeye_app::config::CrawlProfile;
#[cfg(feature = "surrealdb")]
use vibeeye_app::crawl::CrawlOptions;

#[cfg(feature = "surrealdb")]
pub(super) async fn load_retry_urls(
    profile: &mut CrawlProfile,
    group: Option<String>,
    category: Option<String>,
    limit: usize,
    surrealdb: bool,
    has_urls_file: bool,
) -> Result<Vec<String>> {
    let Some(group) = group else {
        return Ok(Vec::new());
    };
    if !surrealdb {
        return Err(anyhow::anyhow!("--retry-group requires --surrealdb"));
    }
    if has_urls_file {
        return Err(anyhow::anyhow!(
            "--retry-group cannot be combined with --urls-file"
        ));
    }
    if limit == 0 {
        return Err(anyhow::anyhow!("--retry-limit must be greater than zero"));
    }
    let category = category
        .ok_or_else(|| anyhow::anyhow!("--retry-category is required with --retry-group"))?;
    if category.eq_ignore_ascii_case("language-policy") {
        return Err(anyhow::anyhow!(
            "language-policy failures are already handled and cannot be retried"
        ));
    }
    let client = vibeeye_app::db::DbClient::connect_ready(
        &db_url(),
        profile.surrealdb_ns.as_deref().unwrap_or("vibeeye"),
        profile.surrealdb_db.as_deref().unwrap_or("crawl"),
    )
    .await?;
    let rows = vibeeye_app::db::retry::retry_urls(&client, &group, &category, limit).await?;
    if rows.is_empty() {
        return Err(anyhow::anyhow!(
            "no failed URLs found for group '{group}' and category '{category}'"
        ));
    }
    profile.group = Some(group.clone());
    tracing::info!(group = %group, category = %category, urls = rows.len(), "retry crawl selected");
    Ok(rows.into_iter().map(|row| row.url).collect())
}

#[cfg(feature = "surrealdb")]
pub(super) fn apply_retry_options(opts: &mut CrawlOptions, urls: &[String]) {
    if urls.is_empty() {
        return;
    }
    opts.url = urls[0].clone();
    opts.seed_urls = urls.to_vec();
    opts.max_depth = Some(0);
    opts.max_pages = Some(urls.len());
    opts.max_discovered_urls = Some(0);
    opts.use_sitemap = false;
}
