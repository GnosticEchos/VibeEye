//! Database unit/integration tests (split from ops.rs).

use crate::db::DbClient;
use crate::db::models::{LinkRecord, PageRecord};
use crate::db::queries::extract_match_snippet;
use anyhow::Result;
use chrono::Utc;

#[test]
fn test_snippet_multibyte_content_does_not_panic() {
    let content = "Ünïcödé content with İstanbul and emoji 🦀🦀🦀 repeated many times over \
                       to exceed the snippet window length easily and force boundary math 🦀🦀🦀";
    let snippet = extract_match_snippet(content, "emoji", 40);
    assert!(snippet.contains("emoji"));
}

#[test]
fn test_snippet_no_match_returns_prefix() {
    let content: String = "a🦀".repeat(200);
    let snippet = extract_match_snippet(&content, "zzz", 50);
    assert!(snippet.ends_with("..."));
    assert!(snippet.chars().count() <= 53);
}

#[test]
fn test_snippet_case_folding_length_change() {
    // 'İ' lowercases to 'i\u{307}' (2 chars); offsets must remain valid.
    let content = format!("{} İSTANBUL {}", "x".repeat(300), "y".repeat(300));
    let snippet = extract_match_snippet(&content, "stanbul", 60);
    assert!(snippet.contains("İSTANBUL"));
}

#[tokio::test]
async fn test_insert_and_search() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let page = PageRecord {
        id: None,
        group: "docs".to_string(),
        url: "https://example.com/a".to_string(),
        title: "Hello".to_string(),
        content: "Hello world this is a test page".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    db.insert_page(&page).await?;

    let results = db.bm25_search(Some("docs"), "hello", 10).await?;
    assert!(!results.is_empty());
    assert_eq!(results[0].url, "https://example.com/a");
    Ok(())
}

#[tokio::test]
async fn test_full_pipeline() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    // Insert two pages in the same group
    let page1 = PageRecord {
        id: None,
        group: "blog".to_string(),
        url: "https://example.com/post1".to_string(),
        title: "First Post".to_string(),
        content: "SurrealDB is a multi-model database with full-text search".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let page2 = PageRecord {
        id: None,
        group: "blog".to_string(),
        url: "https://example.com/post2".to_string(),
        title: "Second Post".to_string(),
        content: "Graph traversal is powerful in SurrealDB".to_string(),
        depth: 1,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let id1 = db.insert_page(&page1).await?;
    let id2 = db.insert_page(&page2).await?;

    // Insert a discovered link between them
    let link = LinkRecord {
        group: "blog".to_string(),
        from_page: id1.clone(),
        to_page: id2.clone(),
        anchor_text: Some("read more".to_string()),
        discovered_at: Utc::now(),
    };
    db.insert_discovered(&[link]).await?;

    // Relation retry: duplicate edge is a successful no-op, not an error.
    let retry = LinkRecord {
        group: "blog".to_string(),
        from_page: id1.clone(),
        to_page: id2.clone(),
        anchor_text: Some("read more".to_string()),
        discovered_at: Utc::now(),
    };
    db.insert_discovered(&[retry]).await?;
    let stats = db.group_stats("blog").await?;
    assert_eq!(stats.link_count, 1, "duplicate edge must not be created");

    // Cross-group page
    let page3 = PageRecord {
        id: None,
        group: "docs".to_string(),
        url: "https://docs.example.com/intro".to_string(),
        title: "Introduction".to_string(),
        content: "Welcome to the documentation".to_string(),
        depth: 0,
        format: "html".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    db.insert_page(&page3).await?;

    // BM25 search scoped to group
    let blog_results = db.bm25_search(Some("blog"), "SurrealDB", 10).await?;
    assert_eq!(blog_results.len(), 2, "should find both blog posts");

    // BM25 search across all groups
    let all_results = db.bm25_search(None, "SurrealDB", 10).await?;
    assert_eq!(all_results.len(), 2, "cross-group search finds blog posts");

    // Group stats
    let stats = db.group_stats("blog").await?;
    assert_eq!(stats.page_count, 2);
    assert_eq!(stats.link_count, 1);

    // List groups
    let groups = db.list_groups().await?;
    assert!(groups.contains(&"blog".to_string()));
    assert!(groups.contains(&"docs".to_string()));

    // Reset group and verify
    db.reset_group("blog").await?;
    let stats_after = db.group_stats("blog").await?;
    assert_eq!(stats_after.page_count, 0);
    assert_eq!(stats_after.link_count, 0);

    // Docs group should still exist
    let groups_after = db.list_groups().await?;
    assert!(!groups_after.contains(&"blog".to_string()));
    assert!(groups_after.contains(&"docs".to_string()));

    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_reset_all_leaves_clean_slate() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    db.ensure_embeddings_index(4).await?;

    db.reset_all().await?;

    let mut resp = db.query("INFO FOR DB").await?;
    let info: Vec<serde_json::Value> = resp.take(0)?;
    let info = &info[0];
    assert_eq!(info["tables"], serde_json::json!({}));
    assert_eq!(info["analyzers"], serde_json::json!({}));

    // Bootstrap recovers a working schema from the clean slate.
    db.bootstrap().await?;
    let groups = db.list_groups().await?;
    assert!(groups.is_empty());
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_prune_crawl_attempts_removes_old_rows() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    db.query(
        "CREATE crawl_url_attempt:old SET `group` = 'g', url = 'https://example.com/old', \
         requested_url = NONE, depth = 0, http_status = 404, error = 'HTTP 404', \
         filter_reason = NONE, failure_category = 'http-404', backend = 'servo', \
         index_status = 'failed', page = NONE, job = NONE, attempted_at = time::now() - 40d; \
         CREATE crawl_url_attempt:new SET `group` = 'g', url = 'https://example.com/new', \
         requested_url = NONE, depth = 0, http_status = 200, error = NONE, \
         filter_reason = NONE, failure_category = NONE, backend = 'servo', \
         index_status = 'indexed', page = NONE, job = NONE, attempted_at = time::now();",
    )
    .await?
    .check()?;
    let removed = db.prune_crawl_attempts("g", 30).await?;
    assert_eq!(removed, 1);
    let mut response = db
        .query("SELECT count() FROM crawl_url_attempt WHERE `group` = 'g' GROUP ALL")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows[0]["count"], 1);
    Ok(())
}

#[tokio::test]
async fn test_reset_group_clears_observability_tables() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let job = db.begin_crawl_job("blog", "https://a.com").await?;
    let results = vec![crate::output::CrawlResult {
        url: "https://a.com/x".to_string(),
        requested_url: String::new(),
        depth: 0,
        content: "content here".to_string(),
        format: "markdown".to_string(),
        title: None,
        links_found: 0,
        error: Some("boom".to_string()),
        filter_reason: None,
        backend: None,
        http_status: Some(500),
        local_storage: None,
        meta: None,
        links: vec![],
        content_hash: None,
        etag: None,
        last_modified: None,
        unchanged: false,
    }];
    db.upsert_crawl_urls("blog", Some(&job), &results, &Default::default())
        .await?;

    async fn table_count(db: &DbClient, table: &str) -> u64 {
        let sql = format!("SELECT count() FROM {table} GROUP ALL");
        let mut resp = db.query(sql).await.unwrap();
        let rows: Vec<serde_json::Value> = resp.take(0).unwrap();
        rows[0]["count"].as_u64().unwrap_or(0)
    }
    assert_eq!(table_count(&db, "crawl_url").await, 1);
    assert_eq!(table_count(&db, "crawl_url_attempt").await, 1);
    assert_eq!(table_count(&db, "crawl_job").await, 1);

    db.reset_group("blog").await?;

    for table in [
        "page",
        "chunk",
        "chunk_stage",
        "discovered",
        "crawl_url_attempt",
        "crawl_url",
        "crawl_job",
    ] {
        assert_eq!(
            table_count(&db, table).await,
            0,
            "{table} must be empty after reset"
        );
    }
    Ok(())
}

#[cfg(feature = "embeddings")]
fn make_chunk(
    page: &surrealdb::types::RecordId,
    index: i32,
    text: &str,
) -> crate::db::models::ChunkRecord {
    crate::db::models::ChunkRecord {
        group: "g".to_string(),
        page: page.clone(),
        chunk_index: index,
        chunk_text: text.to_string(),
        heading_path: vec![],
        embedding: vec![0.1, 0.2, 0.3],
        model: "test-model".to_string(),
        dimensions: 3,
        created_at: Utc::now(),
    }
}

#[cfg(feature = "embeddings")]
async fn count_chunks_for_page(db: &DbClient, page: &surrealdb::types::RecordId) -> Result<usize> {
    let mut resp = db
        .query("SELECT count() FROM chunk WHERE page = $page GROUP ALL")
        .bind(("page", page.clone()))
        .await?;
    let raw: Vec<serde_json::Value> = resp.take(0)?;
    Ok(raw
        .into_iter()
        .next()
        .and_then(|v| v["count"].as_u64())
        .unwrap_or(0) as usize)
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_insert_chunks_processes_everything() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let page = PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/big".to_string(),
        title: "Big".to_string(),
        content: "big page".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let page_id = db.insert_page(&page).await?;

    let chunks: Vec<_> = (0..1200)
        .map(|i| make_chunk(&page_id, i, &format!("chunk {i}")))
        .collect();
    db.insert_chunks(&chunks).await?;

    assert_eq!(count_chunks_for_page(&db, &page_id).await?, 1200);
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_replace_chunks_is_atomic_per_batch() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let page = PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/replace".to_string(),
        title: "Replace".to_string(),
        content: "replaceable page".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let page_id = db.insert_page(&page).await?;

    let old: Vec<_> = (0..3).map(|i| make_chunk(&page_id, i, "old")).collect();
    db.insert_chunks(&old).await?;
    assert_eq!(count_chunks_for_page(&db, &page_id).await?, 3);

    let new: Vec<_> = (0..2).map(|i| make_chunk(&page_id, i, "new")).collect();
    db.replace_chunks_for_page(&page_id, &new).await?;

    assert_eq!(count_chunks_for_page(&db, &page_id).await?, 2);
    let mut resp = db
        .query("SELECT chunk_text FROM chunk WHERE page = $page ORDER BY chunk_index")
        .bind(("page", page_id.clone()))
        .await?;
    let rows: Vec<serde_json::Value> = resp.take(0)?;
    assert!(rows.iter().all(|r| r["chunk_text"] == "new"));
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_large_chunk_replacement_uses_staging() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let page = PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/staged".to_string(),
        title: "Staged".to_string(),
        content: "staged page".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let page_id = db.insert_page(&page).await?;
    let old: Vec<_> = (0..2).map(|i| make_chunk(&page_id, i, "old")).collect();
    db.insert_chunks(&old).await?;

    let text = "x".repeat(30_000);
    let new: Vec<_> = (0..300).map(|i| make_chunk(&page_id, i, &text)).collect();
    db.replace_chunks_for_page(&page_id, &new).await?;

    assert_eq!(count_chunks_for_page(&db, &page_id).await?, 300);
    let mut response = db
        .query("SELECT count() FROM chunk_stage GROUP ALL")
        .await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows[0]["count"], 0);
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_replace_chunks_failure_preserves_previous_generation() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    let page = PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/atomic".to_string(),
        title: "Atomic".to_string(),
        content: "atomic page".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    };
    let page_id = db.insert_page(&page).await?;

    let old: Vec<_> = (0..2).map(|i| make_chunk(&page_id, i, "old")).collect();
    db.insert_chunks(&old).await?;

    // A batch whose INSERT violates schema (wrong embedding type) must roll
    // back the DELETE as well, preserving the previous generation.
    let sql = "BEGIN;
             DELETE chunk WHERE page = $page_id;
             INSERT INTO chunk [{ group: 'g', page: $page_id, chunk_index: 0,
                 chunk_text: 'bad', heading_path: [], embedding: 'not-a-vector',
                 model: 'm', dimensions: 3, created_at: time::now() }];
             COMMIT;";
    let response = db.query(sql).bind(("page_id", page_id.clone())).await?;
    assert!(response.check().is_err(), "bad insert must error");

    assert_eq!(
        count_chunks_for_page(&db, &page_id).await?,
        2,
        "failed replacement must not destroy previous chunks"
    );
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_ensure_embeddings_index_sets_metadata_and_is_idempotent() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;

    db.ensure_embeddings_index(4).await?;
    let dim = crate::db::schema::get_metadata(&db, "hnsw_dimension").await?;
    assert_eq!(dim.as_deref(), Some("4"));

    // Second call with same dimension is a no-op.
    db.ensure_embeddings_index(4).await?;
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_dimension_mismatch_is_rejected_without_deleting_chunks() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    db.ensure_embeddings_index(4).await?;
    db.query(
        "CREATE chunk:[page:['audit', 'https://example.com/'], 0] SET `group` = 'audit', \
         page = page:['audit', 'https://example.com/'], chunk_index = 0, \
         chunk_text = 'keep', heading_path = [], embedding = array::repeat(0.0, 4), \
         model = 'test', dimensions = 4, created_at = time::now()",
    )
    .await?
    .check()?;

    let error = db.ensure_embeddings_index(8).await.expect_err("mismatch");
    assert!(error.to_string().contains("automatic reindex is disabled"));
    let mut response = db.query("SELECT count() FROM chunk GROUP ALL").await?;
    let rows: Vec<serde_json::Value> = response.take(0)?;
    assert_eq!(rows[0]["count"], 1);
    assert_eq!(
        crate::db::schema::get_metadata(&db, "hnsw_dimension")
            .await?
            .as_deref(),
        Some("4")
    );
    Ok(())
}
