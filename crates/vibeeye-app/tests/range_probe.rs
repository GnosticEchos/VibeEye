//! Live-server regression probe for compound-ID range reads.
//!
//! Skipped unless VIBEYE_PROBE_URL points at a running SurrealDB with the
//! surrealdb_com group crawled. Guards the parse_simple trap: a compound
//! page ID reconstructed as a string key silently matches zero rows over
//! the wire, while native array-key IDs range-read correctly.
//!
//! Run: VIBEYE_PROBE_URL=ws://user:pass@host:port \
//!      cargo test -p vibeeye-app --all-features --test range_probe

#[tokio::test]
async fn probe_live_range_forms() -> anyhow::Result<()> {
    let Ok(url) = std::env::var("VIBEYE_PROBE_URL") else {
        eprintln!("VIBEYE_PROBE_URL not set; skipping live probe");
        return Ok(());
    };
    let db = vibeeye_app::db::DbClient::connect(&url).await?;
    db.use_ns_db("vibeeye", "crawl").await?;
    let pid = vibeeye_app::db::ids::page_id(
        "surrealdb_com",
        "https://surrealdb.com/docs/agent-memory/agents/instructions.md",
    );

    // Native compound ID: inline range construction must read all chunks.
    let mut r = db
        .query("SELECT chunk_index FROM chunk:[$pid, 0]..=[$pid, $max]")
        .bind(("pid", pid.clone()))
        .bind(("max", i64::MAX))
        .await?;
    let a: Vec<serde_json::Value> = r.take(0)?;

    // The string-key misparse must NOT match the same records.
    let misparsed = surrealdb::types::RecordId::parse_simple(
        "page:['surrealdb_com','https://surrealdb.com/docs/agent-memory/agents/instructions.md']",
    )?;
    let mut r = db
        .query("SELECT chunk_index FROM chunk:[$pid, 0]..=[$pid, $max]")
        .bind(("pid", misparsed))
        .bind(("max", i64::MAX))
        .await?;
    let bad: Vec<serde_json::Value> = r.take(0)?;

    println!("PROBE native={} misparsed={}", a.len(), bad.len());
    assert!(a.len() >= 10, "native range must read the page's chunks");
    assert_eq!(bad.len(), 0, "string-key misparse must match nothing");
    Ok(())
}
