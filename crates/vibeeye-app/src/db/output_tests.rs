use super::*;
use crate::output::{CrawlOutput, CrawlResult, JobStats};

fn result(url: &str, links: Vec<String>, error: Option<String>) -> CrawlResult {
    CrawlResult {
        url: url.to_string(),
        requested_url: String::new(),
        depth: 0,
        content: format!("content of {url}"),
        format: "markdown".to_string(),
        title: Some(url.to_string()),
        links_found: links.len(),
        error,
        filter_reason: None,
        backend: None,
        http_status: Some(200),
        local_storage: None,
        meta: None,
        links,
        content_hash: None,
        etag: None,
        last_modified: None,
        unchanged: false,
    }
}

#[cfg(feature = "servo")]
#[tokio::test]
async fn test_layer2_skip_on_matching_hash_and_pipeline() -> anyhow::Result<()> {
    let client = DbClient::connect_mem().await?;
    client
        .use_ns_db("test", &crate::db::unique_test_db())
        .await?;
    client.bootstrap().await?;
    let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));

    let mut r = result("https://example.com/a", vec![], None);
    r.content = "original content".to_string();
    r.content_hash = Some(crate::tools::common::content_hash(&r.content));
    output.emit_results(&[r.clone()]).await?;

    let mut r2 = r.clone();
    r2.content = "different payload, same hash".to_string();
    let (ids, skipped) = output.emit_pages_batch(&[r2]).await?;
    assert!(skipped.contains("https://example.com/a"));
    assert!(ids.contains_key("https://example.com/a"));
    let mut resp = client
        .query("SELECT content FROM ONLY page:['g', 'https://example.com/a']")
        .await?;
    let row: Option<serde_json::Value> = resp.take(0)?;
    let row = row.expect("page exists");
    assert_eq!(row["content"], "original content");

    client
        .query("UPDATE page:['g', 'https://example.com/a'] SET pipeline_version = 'old'")
        .await?
        .check()?;
    let (_, skipped) = output.emit_pages_batch(&[r.clone()]).await?;
    assert!(skipped.is_empty());

    let mut r3 = r.clone();
    r3.content = "new content".to_string();
    r3.content_hash = Some(crate::tools::common::content_hash(&r3.content));
    let (_, skipped) = output.emit_pages_batch(&[r3]).await?;
    assert!(skipped.is_empty());
    let mut resp = client
        .query("SELECT content FROM ONLY page:['g', 'https://example.com/a']")
        .await?;
    let row: Option<serde_json::Value> = resp.take(0)?;
    let row = row.expect("page exists");
    assert_eq!(row["content"], "new content");
    Ok(())
}

#[tokio::test]
async fn filtered_results_are_not_persisted_as_pages() -> anyhow::Result<()> {
    let client = DbClient::connect_mem().await?;
    client
        .use_ns_db("test", &crate::db::unique_test_db())
        .await?;
    client.bootstrap().await?;
    let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));
    output.begin_job("https://example.com").await?;
    output
        .emit_results(&[CrawlResult::filtered(
            "https://example.com/de/",
            0,
            &vibeeye_core::ContentFormat::Markdown,
            "language-policy",
        )])
        .await?;

    let mut resp = client
        .query("SELECT url FROM page WHERE url = 'https://example.com/de/'")
        .await?;
    let pages: Vec<serde_json::Value> = resp.take(0)?;
    assert!(pages.is_empty());

    let mut resp = client
        .query("SELECT index_status, filter_reason, error FROM crawl_url WHERE url = 'https://example.com/de/'")
        .await?;
    let urls: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(urls.len(), 1);
    assert_eq!(urls[0]["index_status"], "filtered");
    assert_eq!(urls[0]["filter_reason"], "language-policy");
    assert!(urls[0]["error"].is_null());
    Ok(())
}

#[tokio::test]
async fn test_observability_job_urls_and_edges() -> anyhow::Result<()> {
    let client = DbClient::connect_mem().await?;
    client
        .use_ns_db("test", &crate::db::unique_test_db())
        .await?;
    client.bootstrap().await?;

    let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));
    output.begin_job("https://example.com").await?;

    let results = vec![
        result(
            "https://example.com/a",
            vec!["https://example.com/b".to_string()],
            None,
        ),
        result("https://example.com/b", vec![], None),
        result(
            "https://example.com/broken",
            vec![],
            Some("robots noindex".to_string()),
        ),
    ];
    output.emit_results(&results).await?;
    output
        .finish_job(JobStats {
            total: 3,
            successful: 2,
            unchanged: 0,
            filtered: 0,
            errors: 1,
            failed: false,
        })
        .await?;

    let mut resp = client
        .query("SELECT status, total, successful, errors FROM crawl_job")
        .await?;
    let jobs: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["status"], "completed");
    assert_eq!(jobs[0]["total"], 3);
    assert_eq!(jobs[0]["errors"], 1);

    let mut resp = client
        .query("SELECT url, index_status, error FROM crawl_url ORDER BY url")
        .await?;
    let urls: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(urls.len(), 3);
    let broken = urls
        .iter()
        .find(|url| url["url"] == "https://example.com/broken")
        .expect("failed URL must be recorded");
    assert_eq!(broken["index_status"], "failed");
    assert_eq!(broken["error"], "robots noindex");

    let mut resp = client
        .query("SELECT in.url AS from_url, out.url AS to_url FROM discovered")
        .await?;
    let edges: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(edges.len(), 1);
    assert_eq!(edges[0]["from_url"], "https://example.com/a");
    assert_eq!(edges[0]["to_url"], "https://example.com/b");
    Ok(())
}

#[tokio::test]
async fn test_redirect_ghost_cleanup() -> anyhow::Result<()> {
    let client = DbClient::connect_mem().await?;
    client
        .use_ns_db("test", &crate::db::unique_test_db())
        .await?;
    client.bootstrap().await?;
    let output = SurrealOutput::new(client.clone(), "https://example.com", Some("g"));

    async fn page_exists(client: &DbClient, url: &str) -> anyhow::Result<bool> {
        let mut resp = client
            .query("SELECT url FROM ONLY page:['g', $url]")
            .bind(("url", url.to_string()))
            .await?;
        let row: Option<serde_json::Value> = resp.take(0)?;
        Ok(row.is_some())
    }

    output
        .emit_results(&[result("https://example.com/old", vec![], None)])
        .await?;
    output
        .emit_results(&[result(
            "https://example.com/src",
            vec!["https://example.com/old".to_string()],
            None,
        )])
        .await?;
    assert!(page_exists(&client, "https://example.com/old").await?);

    let mut redirected = result("https://example.com/new", vec![], None);
    redirected.requested_url = "https://example.com/old".to_string();
    output.emit_results(&[redirected]).await?;
    assert!(!page_exists(&client, "https://example.com/old").await?);
    assert!(page_exists(&client, "https://example.com/new").await?);

    let mut resp = client
        .query("SELECT url FROM crawl_url WHERE url = 'https://example.com/old'")
        .await?;
    let old_urls: Vec<serde_json::Value> = resp.take(0)?;
    assert!(old_urls.is_empty());

    let mut resp = client
        .query("SELECT url, requested_url FROM crawl_url_attempt WHERE url = 'https://example.com/new'")
        .await?;
    let attempts: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(attempts.len(), 1);
    assert_eq!(attempts[0]["requested_url"], "https://example.com/old");

    let mut resp = client
        .query("SELECT count() FROM discovered WHERE out = page:['g', 'https://example.com/old'] GROUP ALL")
        .await?;
    let count: Vec<serde_json::Value> = resp.take(0)?;
    assert_eq!(
        count.first().and_then(|value| value["count"].as_u64()),
        Some(0)
    );

    let mut first = result("https://example.com/a", vec![], None);
    first.requested_url = "https://example.com/b".to_string();
    let second = result("https://example.com/b", vec![], None);
    output.emit_results(&[first, second]).await?;
    assert!(page_exists(&client, "https://example.com/b").await?);
    assert!(page_exists(&client, "https://example.com/a").await?);
    Ok(())
}
