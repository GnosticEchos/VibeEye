//! Export crawl data to SurQL data-only format (vibeeye-export v1).
//!
//! Full-fidelity: page metadata, relation endpoints, and chunk vectors are
//! preserved. Output is deterministic (ordered, keyset-paginated) so backups
//! diff cleanly. Importing a file into a group other than the exported one is
//! rejected by `import_surql`.

use anyhow::{Result, bail};
use std::io::Write;

use super::DbClient;

const EXPORT_VERSION: &str = "vibeeye-export v2";
const PAGE_SIZE: usize = 1000;

/// Exports a group's data as `CREATE` statements (no schema).
pub async fn export_group(
    db: &DbClient,
    group: &str,
    writer: &mut (dyn Write + Send),
) -> Result<()> {
    super::util::validate_group(group).map_err(|error| anyhow::anyhow!(error))?;
    let count: Option<i64> = db
        .query("SELECT VALUE count() FROM ONLY (SELECT 1 FROM page:[$group]..=[$group, ..] LIMIT 1) GROUP ALL")
        .bind(("group", group.to_string()))
        .await?
        .take(0)?;
    if count.unwrap_or(0) == 0 {
        bail!("group '{group}' has no pages (does it exist? check `vibe-eye db list`)");
    }
    writeln!(writer, "-- {EXPORT_VERSION}")?;
    writeln!(writer, "-- group: {group}")?;
    export_pages(db, group, writer).await?;
    export_links(db, group, writer).await?;
    export_chunks(db, group, writer).await?;
    Ok(())
}

/// Parse the exported group from the `-- group: X` header line.
pub fn exported_group(content: &str) -> Option<&str> {
    content
        .lines()
        .find_map(|l| l.strip_prefix("-- group: ").map(str::trim))
}

async fn export_pages(db: &DbClient, group: &str, writer: &mut (dyn Write + Send)) -> Result<()> {
    // Keyset cursor over the compound primary key (S-2): each batch resumes
    // after the last id instead of re-scanning from the start (O(N²) offset).
    let mut cursor = super::ids::page_id(group, "");
    let mut total = 0usize;
    loop {
        let pages: Vec<serde_json::Value> = db
            .query(
                "SELECT url, title, content, depth, format, crawled_at, meta, \
                 etag, last_modified, content_hash, pipeline_version \
                 FROM page:[$group]..=[$group, ..] WHERE id > $cursor ORDER BY id LIMIT $limit",
            )
            .bind(("group", group.to_string()))
            .bind(("cursor", cursor))
            .bind(("limit", PAGE_SIZE as i64))
            .await?
            .take(0)?;
        if pages.is_empty() {
            break;
        }
        total += pages.len();
        cursor = super::ids::page_id(group, pages.last().unwrap()["url"].as_str().unwrap_or(""));

        for page in &pages {
            let content = escape_string(page["content"].as_str().unwrap_or(""));
            let title = escape_string(page["title"].as_str().unwrap_or(""));
            let url = escape_string(page["url"].as_str().unwrap_or(""));
            let depth = page["depth"].as_i64().unwrap_or(0);
            let format = escape_string(page["format"].as_str().unwrap_or("markdown"));
            let crawled_at = page["crawled_at"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(|value| format!("d'{}'", escape_string(value)))
                .unwrap_or_else(|| "NONE".to_string());
            let meta = match &page["meta"] {
                serde_json::Value::Null => "NONE".to_string(),
                v => serde_json::to_string(v).unwrap_or_else(|_| "NONE".to_string()),
            };

            let opt_str = |v: &serde_json::Value| match v.as_str() {
                Some(s) => format!("'{}'", escape_string(s)),
                None => "NONE".to_string(),
            };
            let etag = opt_str(&page["etag"]);
            let last_modified = opt_str(&page["last_modified"]);
            let content_hash = opt_str(&page["content_hash"]);
            let pipeline_version = opt_str(&page["pipeline_version"]);

            writeln!(
                writer,
                "UPSERT page:['{group}', '{url}'] SET `group` = '{group}', url = '{url}', title = '{title}', \
                 content = '{content}', depth = {depth}, format = '{format}', \
                 crawled_at = {crawled_at}, meta = {meta}, etag = {etag}, \
                 last_modified = {last_modified}, content_hash = {content_hash}, \
                 pipeline_version = {pipeline_version};",
            )?;
        }
    }
    writeln!(writer, "-- Pages: {total}")?;
    Ok(())
}

async fn export_links(db: &DbClient, group: &str, writer: &mut (dyn Write + Send)) -> Result<()> {
    let mut cursor =
        surrealdb::types::RecordId::new("discovered", surrealdb::types::RecordIdKey::from(""));
    let mut total = 0usize;
    loop {
        let links: Vec<serde_json::Value> = db
            .query(
                "SELECT id, in.url AS from_url, out.url AS to_url, anchor_text, discovered_at \
                 FROM discovered WHERE `group` = $group AND id > $cursor \
                 AND in.url IS NOT NONE AND out.url IS NOT NONE \
                 ORDER BY id LIMIT $limit",
            )
            .bind(("group", group.to_string()))
            .bind(("cursor", cursor.clone()))
            .bind(("limit", PAGE_SIZE as i64))
            .await?
            .take(0)?;
        if links.is_empty() {
            break;
        }
        total += links.len();
        let last_id = links
            .last()
            .and_then(|link| link["id"].as_str())
            .ok_or_else(|| anyhow::anyhow!("discovered export row is missing its id"))?;
        cursor = surrealdb::types::RecordId::parse_simple(last_id)?;

        for link in &links {
            let from_url = escape_string(link["from_url"].as_str().unwrap_or(""));
            let to_url = escape_string(link["to_url"].as_str().unwrap_or(""));
            let anchor = match &link["anchor_text"] {
                serde_json::Value::Null => "NONE".to_string(),
                v => format!("'{}'", escape_string(v.as_str().unwrap_or(""))),
            };
            let discovered_at = link["discovered_at"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(|value| format!("d'{}'", escape_string(value)))
                .unwrap_or_else(|| "NONE".to_string());

            // Guarded RELATE: re-import skips edges that already exist
            // (idx_discovered_unique on in/out) instead of failing.
            writeln!(
                writer,
                "IF array::is_empty(SELECT VALUE id FROM discovered \
                 WHERE in = page:['{group}', '{from_url}'] AND out = page:['{group}', '{to_url}']) {{ \
                 RELATE page:['{group}', '{from_url}']->discovered->page:['{group}', '{to_url}'] \
                 SET `group` = '{group}', anchor_text = {anchor}, \
                  discovered_at = {discovered_at}; \
                 }};",
            )?;
        }
    }
    writeln!(writer, "-- Discovered links: {total}")?;
    Ok(())
}

async fn export_chunks(db: &DbClient, group: &str, writer: &mut (dyn Write + Send)) -> Result<()> {
    // Keyset cursor over chunk:[page_id, chunk_index] (S-2).
    let mut cursor = super::ids::chunk_id(&super::ids::page_id(group, ""), 0);
    let mut total = 0usize;
    loop {
        let chunks: Vec<serde_json::Value> = db
            .query(
                "SELECT page.url AS page_url, chunk_index, chunk_text, heading_path, \
                 embedding, model, dimensions, created_at \
                 FROM chunk:[page:[$group, NONE], 0]..=[page:[$group, ..], $max] \
                 WHERE id > $cursor ORDER BY id LIMIT $limit",
            )
            .bind(("group", group.to_string()))
            .bind(("max", i64::MAX))
            .bind(("cursor", cursor))
            .bind(("limit", PAGE_SIZE as i64))
            .await?
            .take(0)?;
        if chunks.is_empty() {
            break;
        }
        total += chunks.len();
        let last = chunks.last().unwrap();
        cursor = super::ids::chunk_id(
            &super::ids::page_id(group, last["page_url"].as_str().unwrap_or("")),
            last["chunk_index"].as_i64().unwrap_or(0),
        );

        for chunk in &chunks {
            let page_url = escape_string(chunk["page_url"].as_str().unwrap_or(""));
            let chunk_index = chunk["chunk_index"].as_i64().unwrap_or(0);
            let chunk_text = escape_string(chunk["chunk_text"].as_str().unwrap_or(""));
            let heading_path = serde_json::to_string(&chunk["heading_path"]).unwrap_or_default();
            let embedding = serde_json::to_string(&chunk["embedding"]).unwrap_or_default();
            let model = escape_string(chunk["model"].as_str().unwrap_or(""));
            let dimensions = chunk["dimensions"].as_i64().unwrap_or(0);
            let created_at = chunk["created_at"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(|value| format!("d'{}'", escape_string(value)))
                .unwrap_or_else(|| "NONE".to_string());

            writeln!(
                writer,
                "UPSERT chunk:[page:['{group}', '{page_url}'], {chunk_index}] SET `group` = '{group}', \
                 page = page:['{group}', '{page_url}'], \
                 chunk_index = {chunk_index}, chunk_text = '{chunk_text}', \
                 heading_path = {heading_path}, embedding = {embedding}, model = '{model}', \
                 dimensions = {dimensions}, created_at = {created_at};",
            )?;
        }
    }
    writeln!(writer, "-- Chunks: {total}")?;
    Ok(())
}

fn escape_string(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "\\'")
}

#[cfg(test)]
mod tests {
    use super::escape_string;

    #[test]
    fn test_escape_string_quotes() {
        assert_eq!(escape_string("it's"), "it\\'s");
        assert_eq!(escape_string("don't"), "don\\'t");
    }

    #[test]
    fn test_escape_string_backslashes() {
        assert_eq!(escape_string("C:\\Users\\test"), "C:\\\\Users\\\\test");
        assert_eq!(escape_string("a\\b"), "a\\\\b");
    }

    #[test]
    fn test_escape_string_both() {
        let input = "It's at C:\\Program Files\\App";
        let expected = "It\\'s at C:\\\\Program Files\\\\App";
        assert_eq!(escape_string(input), expected);
    }

    #[test]
    fn test_escape_string_no_special_chars() {
        assert_eq!(escape_string("hello world"), "hello world");
    }

    #[cfg(feature = "embeddings")]
    #[tokio::test]
    async fn test_export_import_round_trip() -> anyhow::Result<()> {
        use super::export_group;
        use crate::db::DbClient;
        use crate::db::import::{ImportSource, import};
        use crate::db::models::{ChunkRecord, LinkRecord, PageRecord};
        use chrono::Utc;

        // Source database with pages, an edge, and vectorized chunks.
        let src = DbClient::connect_mem().await?;
        src.use_ns_db("test", &crate::db::unique_test_db()).await?;
        src.bootstrap().await?;

        let page = |url: &str, title: &str, content: &str| PageRecord {
            id: None,
            group: "g".to_string(),
            url: url.to_string(),
            title: title.to_string(),
            content: content.to_string(),
            depth: 0,
            format: "markdown".to_string(),
            crawled_at: Utc::now(),
            meta: Some(serde_json::json!({"json_ld": {"type": "Article"}})),
            etag: None,
            last_modified: None,
            content_hash: None,
            pipeline_version: None,
        };
        let id_a = src
            .insert_page(&page("https://x/a", "Alpha", "hello surreal world"))
            .await?;
        let id_b = src
            .insert_page(&page("https://x/b", "Beta", "graph databases rock"))
            .await?;
        src.insert_discovered(&[LinkRecord {
            group: "g".to_string(),
            from_page: id_a.clone(),
            to_page: id_b.clone(),
            anchor_text: Some("next".to_string()),
            discovered_at: Utc::now(),
        }])
        .await?;

        let chunk =
            |page: &surrealdb::types::RecordId, idx: i32, text: &str, emb: Vec<f32>| ChunkRecord {
                group: "g".to_string(),
                page: page.clone(),
                chunk_index: idx,
                chunk_text: text.to_string(),
                heading_path: vec!["H1".to_string()],
                embedding: emb,
                model: "m".to_string(),
                dimensions: 3,
                created_at: Utc::now(),
            };
        src.insert_chunks(&[
            chunk(&id_a, 0, "hello surreal", vec![1.0, 0.0, 0.0]),
            chunk(&id_a, 1, "world", vec![0.9, 0.1, 0.0]),
            chunk(&id_b, 0, "graph databases", vec![0.0, 1.0, 0.0]),
        ])
        .await?;

        let mut buf: Vec<u8> = Vec::new();
        export_group(&src, "g", &mut buf).await?;
        let exported = String::from_utf8(buf)?;
        assert!(exported.contains("-- vibeeye-export v2"));
        assert!(exported.contains("https://x/a"));

        // Import into a fresh database.
        let dst = DbClient::connect_mem().await?;
        dst.use_ns_db("test", &crate::db::unique_test_db()).await?;
        dst.bootstrap().await?;

        let mut file = tempfile::NamedTempFile::with_suffix(".surql")?;
        std::io::Write::write_all(&mut file, exported.as_bytes())?;
        import(&dst, "g", ImportSource::SurqlFile(file.path())).await?;

        let stats = dst.group_stats("g").await?;
        assert_eq!(stats.page_count, 2, "pages round-trip");
        assert_eq!(stats.link_count, 1, "edges round-trip");
        assert_eq!(stats.chunk_count, 3, "chunks round-trip");

        // Metadata survived.
        let mut resp = dst
            .query("SELECT meta FROM page WHERE url = 'https://x/a'")
            .await?;
        let rows: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(rows[0]["meta"]["json_ld"]["type"], "Article");

        // Edge endpoints survived.
        let mut resp = dst
            .query("SELECT in.url AS f, out.url AS t FROM discovered")
            .await?;
        let edges: Vec<serde_json::Value> = resp.take(0)?;
        assert_eq!(edges[0]["f"], "https://x/a");
        assert_eq!(edges[0]["t"], "https://x/b");

        // Search works on imported data: BM25, KNN, hybrid.
        let bm25 = dst.bm25_search(Some("g"), "surreal", 10).await?;
        assert!(!bm25.is_empty(), "BM25 works on imported pages");

        dst.ensure_embeddings_index(3).await?;
        let knn = dst.knn_search(Some("g"), &[1.0, 0.0, 0.0], 2).await?;
        assert_eq!(knn.len(), 2, "KNN works on imported vectors");

        let hybrid = dst
            .hybrid_search(Some("g"), "surreal", &[1.0, 0.0, 0.0], 10, 2)
            .await?;
        assert!(!hybrid.is_empty(), "hybrid works on imported data");

        let rrf = dst
            .rrf_search(Some("g"), "surreal", &[1.0, 0.0, 0.0], 10, 2, 2)
            .await?;
        assert!(!rrf.is_empty(), "RRF fusion works on imported data");
        assert!(
            rrf.iter()
                .all(|r| r.vector_distance.is_some() || r.bm25_score.is_some()),
            "RRF results carry source scores"
        );

        // Group mismatch is rejected, not silently diverted.
        let err = import(&dst, "other", ImportSource::SurqlFile(file.path())).await;
        assert!(err.is_err(), "importing under wrong group must fail");

        Ok(())
    }
}
