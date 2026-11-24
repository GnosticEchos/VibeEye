//! Section-expansion and provenance tests (split from ops_tests.rs).

use crate::db::DbClient;
use crate::db::models::PageRecord;
use anyhow::Result;
use chrono::Utc;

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
fn chunk_with_path(
    page: &surrealdb::types::RecordId,
    index: i32,
    text: &str,
    path: &[&str],
) -> crate::db::models::ChunkRecord {
    crate::db::models::ChunkRecord {
        heading_path: path.iter().map(|s| s.to_string()).collect(),
        ..make_chunk(page, index, text)
    }
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_expansion_returns_whole_section() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    let pid = crate::db::ids::page_id("g", "https://example.com/doc");
    db.insert_page(&PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/doc".to_string(),
        title: "Doc".to_string(),
        content: "doc".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    })
    .await?;

    // Section A: chunks 0-1; Section B: chunks 2-4; heading-less tail: 5.
    let a = &["# Doc", "## A"][..];
    let b = &["# Doc", "## B"][..];
    db.insert_chunks(&[
        chunk_with_path(&pid, 0, "alpha one", a),
        chunk_with_path(&pid, 1, "alpha two", a),
        chunk_with_path(&pid, 2, "beta one", b),
        chunk_with_path(&pid, 3, "beta two", b),
        chunk_with_path(&pid, 4, "beta three", b),
        chunk_with_path(&pid, 5, "tail text", &[]),
    ])
    .await?;

    let keys = vec![
        ("https://example.com/doc".to_string(), 3, pid.clone()),
        ("https://example.com/doc".to_string(), 0, pid.clone()),
        ("https://example.com/doc".to_string(), 5, pid.clone()),
    ];
    let expanded = db.expand_chunks(&keys).await?;

    // Hit in section B gets ALL of B (2..4), not just ±1, and none of A.
    let b_text = &expanded[&("https://example.com/doc".to_string(), 3)];
    assert!(
        b_text.contains("beta one") && b_text.contains("beta two") && b_text.contains("beta three")
    );
    assert!(!b_text.contains("alpha"), "must not cross section boundary");

    // Hit in section A gets all of A only.
    let a_text = &expanded[&("https://example.com/doc".to_string(), 0)];
    assert!(a_text.contains("alpha one") && a_text.contains("alpha two"));
    assert!(!a_text.contains("beta"));

    // Heading-less hit falls back to ±1 (chunk 4 + 5).
    let tail = &expanded[&("https://example.com/doc".to_string(), 5)];
    assert!(tail.contains("tail text") && tail.contains("beta three"));
    Ok(())
}

#[cfg(feature = "embeddings")]
#[tokio::test]
async fn test_expansion_oversized_section_falls_back_to_window() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    let pid = crate::db::ids::page_id("g", "https://example.com/big");
    db.insert_page(&PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/big".to_string(),
        title: "Big".to_string(),
        content: "big".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    })
    .await?;

    // One 30-chunk section (> MAX_SECTION_CHUNKS=20) → ±2 window fallback.
    let path = &["# Big", "## Giant"][..];
    let chunks: Vec<_> = (0..30)
        .map(|i| chunk_with_path(&pid, i, &format!("piece {i:02}"), path))
        .collect();
    db.insert_chunks(&chunks).await?;

    let keys = vec![("https://example.com/big".to_string(), 15, pid.clone())];
    let expanded = db.expand_chunks(&keys).await?;
    let text = &expanded[&("https://example.com/big".to_string(), 15)];
    assert!(text.contains("piece 13") && text.contains("piece 17"));
    assert!(
        !text.contains("piece 12") && !text.contains("piece 18"),
        "±2 only: {text}"
    );
    Ok(())
}

#[tokio::test]
async fn test_bm25_result_carries_crawled_at() -> Result<()> {
    let db = DbClient::connect_mem().await?;
    db.use_ns_db("test", &crate::db::unique_test_db()).await?;
    db.bootstrap().await?;
    db.insert_page(&PageRecord {
        id: None,
        group: "g".to_string(),
        url: "https://example.com/prov".to_string(),
        title: "Prov".to_string(),
        content: "provenance marker text".to_string(),
        depth: 0,
        format: "markdown".to_string(),
        crawled_at: Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    })
    .await?;
    let results = db.bm25_search(Some("g"), "provenance", 5).await?;
    assert!(!results.is_empty());
    assert!(
        results[0].crawled_at.is_some(),
        "BM25 hit must carry crawl freshness"
    );
    Ok(())
}

#[cfg(feature = "embeddings")]
#[test]
fn test_heading_path_strips_anchor_links() {
    let noisy = vec![
        "# [17. Embeddings](#17-embeddings)".to_string(),
        "## [Types of Embeddings](#types-of-embeddings)".to_string(),
        "### Plain heading".to_string(),
    ];
    let cleaned = crate::db::search::clean_heading_path(noisy);
    assert_eq!(cleaned[0], "# 17. Embeddings");
    assert_eq!(cleaned[1], "## Types of Embeddings");
    assert_eq!(cleaned[2], "### Plain heading");
}
