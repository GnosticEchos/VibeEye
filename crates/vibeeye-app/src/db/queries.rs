//! Read-only database queries (CQRS query side): BM25, freshness, stats.

use anyhow::Result;

use crate::db::DbClient;
use crate::db::models::QueryResult;

fn find_first_term_pos(content_lower: &str, terms: &[&str]) -> Option<usize> {
    let mut best: Option<usize> = None;
    for term in terms {
        let term_lower = term.to_lowercase();
        if let Some(pos) = content_lower.find(&term_lower) {
            best = Some(best.map_or(pos, |b| b.min(pos)));
        }
    }
    best
}

fn compute_snippet_bounds(start: usize, content_len: usize, max_len: usize) -> (usize, usize) {
    let half = max_len / 2;
    let snippet_start = start.saturating_sub(half);
    let snippet_end = (snippet_start + max_len).min(content_len);
    let adjusted_start = if snippet_end - snippet_start < max_len && content_len > max_len {
        content_len.saturating_sub(max_len)
    } else {
        snippet_start
    };
    (adjusted_start, snippet_end)
}

pub(super) fn extract_match_snippet(content: &str, query: &str, max_len: usize) -> String {
    let terms: Vec<&str> = query
        .split_whitespace()
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()))
        .filter(|t| !t.is_empty())
        .collect();

    // Work in char indices: lowercasing can change byte lengths (e.g. 'İ'),
    // so byte offsets from the lowercased copy are not valid slice bounds
    // for the original content.
    let content_lower = content.to_lowercase();
    let byte_pos = find_first_term_pos(&content_lower, &terms).unwrap_or(0);
    let char_pos = content_lower[..byte_pos].chars().count();
    let total_chars = content.chars().count();
    let (adjusted_start, snippet_end) = compute_snippet_bounds(char_pos, total_chars, max_len);

    let mut snippet: String = content
        .chars()
        .skip(adjusted_start)
        .take(snippet_end - adjusted_start)
        .collect();
    if adjusted_start > 0 {
        snippet.insert_str(0, "...");
    }
    if snippet_end < total_chars {
        snippet.push_str("...");
    }
    snippet
}

impl DbClient {
    /// Perform a BM25 full-text search over page content.
    ///
    /// If `group` is `Some`, restricts to that group. Returns top `limit`
    /// results ordered by BM25 score descending.
    pub async fn bm25_search(
        &self,
        group: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<QueryResult>> {
        let raw: Vec<serde_json::Value> = if let Some(g) = group {
            self.query(
                "SELECT url, title, content, crawled_at,
                 search::score(0) AS score
                 FROM page WHERE `group` = $group AND content @@ $query
                 ORDER BY score DESC LIMIT $limit",
            )
            .bind(("group", g.to_string()))
            .bind(("query", query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?
        } else {
            self.query(
                "SELECT url, title, content, crawled_at,
                 search::score(0) AS score
                 FROM page WHERE content @@ $query
                 ORDER BY score DESC LIMIT $limit",
            )
            .bind(("query", query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?
        };
        let results: Vec<QueryResult> = raw
            .into_iter()
            .filter_map(|v| {
                let content = v.get("content")?.as_str()?;
                let snippet = extract_match_snippet(content, query, 300);
                Some(QueryResult {
                    url: v.get("url")?.as_str()?.to_string(),
                    title: v.get("title")?.as_str()?.to_string(),
                    snippet,
                    score: v.get("score")?.as_f64(),
                    crawled_at: v
                        .get("crawled_at")
                        .and_then(|c| c.as_str())
                        .and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok())
                        .map(|c| c.with_timezone(&chrono::Utc)),
                })
            })
            .collect();
        Ok(results)
    }

    /// List all distinct crawl groups.
    pub async fn list_groups(&self) -> Result<Vec<String>> {
        let raw: Vec<serde_json::Value> = self
            .query("SELECT VALUE `group` FROM page GROUP BY `group`")
            .await?
            .take(0)?;
        let groups: Vec<String> = raw
            .into_iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        Ok(groups)
    }

    /// Freshness state of a persisted page (incremental crawling, 6.7).
    pub async fn get_page_freshness(
        &self,
        group: &str,
        url: &str,
    ) -> Result<Option<crate::output::PageFreshness>> {
        let mut resp = self
            .query("SELECT etag, last_modified, content_hash, pipeline_version FROM ONLY $id")
            .bind(("id", super::ids::page_id(group, url)))
            .await?;
        let raw: Option<serde_json::Value> = resp.take(0)?;
        Ok(raw.map(|v| crate::output::PageFreshness {
            etag: v["etag"].as_str().map(|s| s.to_string()),
            last_modified: v["last_modified"].as_str().map(|s| s.to_string()),
            content_hash: v["content_hash"].as_str().map(|s| s.to_string()),
            pipeline_version: v["pipeline_version"].as_str().map(|s| s.to_string()),
        }))
    }

    /// Batched freshness lookup: one direct-key query (`FROM $ids`) for a
    /// whole emit batch. Missing pages are absent from the map.
    pub async fn get_pages_freshness(
        &self,
        group: &str,
        urls: &[String],
    ) -> Result<std::collections::HashMap<String, crate::output::PageFreshness>> {
        let mut map = std::collections::HashMap::new();
        if urls.is_empty() {
            return Ok(map);
        }
        let ids: Vec<surrealdb::types::RecordId> =
            urls.iter().map(|u| super::ids::page_id(group, u)).collect();
        let mut resp = self
            .query("SELECT url, etag, last_modified, content_hash, pipeline_version FROM $ids")
            .bind(("ids", ids))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        for v in raw {
            if let Some(url) = v["url"].as_str() {
                map.insert(
                    url.to_string(),
                    crate::output::PageFreshness {
                        etag: v["etag"].as_str().map(|s| s.to_string()),
                        last_modified: v["last_modified"].as_str().map(|s| s.to_string()),
                        content_hash: v["content_hash"].as_str().map(|s| s.to_string()),
                        pipeline_version: v["pipeline_version"].as_str().map(|s| s.to_string()),
                    },
                );
            }
        }
        Ok(map)
    }

    /// Resolve URLs to page record IDs within a group.
    ///
    /// IDs are deterministic (`page:[group, url]`), so this is pure
    /// client-side construction — no query is issued. The page may not
    /// exist yet; callers use the IDs for RELATE/UPSERT targets.
    pub async fn resolve_page_ids(
        &self,
        group: &str,
        urls: &[String],
    ) -> Result<std::collections::HashMap<String, surrealdb::types::RecordId>> {
        Ok(urls
            .iter()
            .map(|u| (u.clone(), super::ids::page_id(group, u)))
            .collect())
    }

    /// Resolve page record IDs back to URLs (for error messages).
    pub async fn resolve_page_urls(
        &self,
        ids: impl IntoIterator<Item = &surrealdb::types::RecordId>,
    ) -> Result<std::collections::HashMap<surrealdb::types::RecordId, String>> {
        let ids: Vec<surrealdb::types::RecordId> = ids.into_iter().cloned().collect();
        // RecordId contains interior mutability; keys are never mutated here.
        #[allow(clippy::mutable_key_type)]
        let mut map = std::collections::HashMap::new();
        if ids.is_empty() {
            return Ok(map);
        }
        let mut resp = self
            .query("SELECT `group`, url FROM $ids")
            .bind(("ids", ids))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        for v in raw {
            if let (Some(group), Some(url)) = (
                v.get("group").and_then(|g| g.as_str()),
                v.get("url").and_then(|u| u.as_str()),
            ) {
                map.insert(super::ids::page_id(group, url), url.to_string());
            }
        }
        Ok(map)
    }

    /// Return stats (page count, link count, chunk count) for a group.
    ///
    /// Page and chunk counts are compound-ID prefix ranges (CountScan over
    /// the primary key); discovered keeps its indexed group filter.
    pub async fn group_stats(&self, group: &str) -> Result<crate::db::models::DbStats> {
        async fn count(db: &DbClient, sql: &str, group: &str) -> Result<u64> {
            let mut resp = db
                .query(sql)
                .bind(("group", group.to_string()))
                .bind(("max", i64::MAX))
                .await?;
            let raw: Vec<serde_json::Value> = resp.take(0)?;
            Ok(raw
                .into_iter()
                .next()
                .and_then(|v| v["count"].as_u64())
                .unwrap_or(0))
        }

        let page_count = count(
            self,
            "SELECT count() FROM page:[$group]..=[$group, ..] GROUP ALL",
            group,
        )
        .await?;
        let link_count = count(
            self,
            "SELECT count() FROM discovered WHERE `group` = $group GROUP ALL",
            group,
        )
        .await?;
        let chunk_count = count(
            self,
            "SELECT count() FROM chunk:[page:[$group, NONE], 0]..=[page:[$group, ..], $max] GROUP ALL",
            group,
        )
        .await?;

        Ok(crate::db::models::DbStats {
            page_count,
            link_count,
            chunk_count,
        })
    }
}

#[cfg(feature = "embeddings")]
pub(super) struct PageHit {
    pub(super) id: surrealdb::types::RecordId,
    pub(super) url: String,
    pub(super) title: Option<String>,
    pub(super) score: f64,
}

#[cfg(feature = "embeddings")]
impl DbClient {
    /// BM25 pre-filter: ranked candidate pages (ID-keyed) plus URL→score map
    /// for display.
    pub(super) async fn bm25_candidates(
        &self,
        group: Option<&str>,
        text_query: &str,
        limit: usize,
    ) -> Result<Vec<PageHit>> {
        let raw = self.run_bm25_query(group, text_query, limit).await?;
        Ok(Self::parse_bm25_rows(raw))
    }

    pub(super) async fn run_bm25_query(
        &self,
        group: Option<&str>,
        text_query: &str,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let sql = if group.is_some() {
            "SELECT `group`, url, title, search::score(0) AS score
             FROM page WHERE `group` = $group AND content @@ $query
             ORDER BY score DESC LIMIT $limit"
                .to_string()
        } else {
            "SELECT `group`, url, title, search::score(0) AS score
             FROM page WHERE content @@ $query
             ORDER BY score DESC LIMIT $limit"
                .to_string()
        };
        let mut q = self.query(&sql);
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        Ok(q.bind(("query", text_query.to_string()))
            .bind(("limit", limit))
            .await?
            .take(0)?)
    }

    pub(super) fn parse_bm25_rows(raw: Vec<serde_json::Value>) -> Vec<PageHit> {
        let mut hits = Vec::new();
        for v in raw {
            let Some(url) = v["url"].as_str() else {
                continue;
            };
            let Some(group) = v["group"].as_str() else {
                continue;
            };
            let id = super::ids::page_id(group, url);
            hits.push(PageHit {
                id,
                url: url.to_string(),
                title: v["title"].as_str().map(|t| t.to_string()),
                score: v["score"].as_f64().unwrap_or(0.0),
            });
        }
        hits
    }
}
