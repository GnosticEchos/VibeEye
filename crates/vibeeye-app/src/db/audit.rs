use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

use super::DbClient;
use crate::filter_reasons::FilterReason;

mod candidates;
pub mod config;
mod facts;
mod normalize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditKind {
    Integrity,
    ErrorPage,
    Locale,
    ThinContent,
    Asset,
    Template,
    Segment,
}

impl AuditKind {
    pub fn kind_name(self) -> &'static str {
        match self {
            Self::Integrity => "integrity",
            Self::ErrorPage => "error_page",
            Self::Locale => "locale",
            Self::ThinContent => "thin_content",
            Self::Asset => "asset",
            Self::Template => "template",
            Self::Segment => "segment",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditRuleDisposition {
    None,
    Fallback,
    Review,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditFinding {
    pub kind: AuditKind,
    pub label: String,
    pub score: u32,
    pub confidence: f64,
    pub url_count: usize,
    pub stored_page_count: usize,
    pub stored_chunk_count: usize,
    pub rejected_url_count: usize,
    pub attempted_url_count: usize,
    pub edge_count: usize,
    pub failure_rate: f64,
    pub hosts: Vec<String>,
    pub examples: Vec<String>,
    pub signals: Vec<String>,
    pub rationale: String,
    pub recommended_action: String,
    pub rule_disposition: AuditRuleDisposition,
    pub suggested_rules: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditSegment {
    pub label: String,
    pub url_count: usize,
    pub examples: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditGroup {
    pub category: String,
    pub url_count: usize,
    pub stored_page_count: usize,
    pub segments: Vec<AuditSegment>,
    pub examples: Vec<String>,
    pub urls: Vec<String>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditReport {
    pub group: String,
    pub page_count: usize,
    pub chunk_count: usize,
    pub crawl_url_count: usize,
    pub discovered_count: usize,
    pub pages_without_chunks: usize,
    pub orphan_chunk_count: usize,
    pub actionable_count: usize,
    pub actionable: Vec<AuditFinding>,
    pub filtered: Vec<AuditGroup>,
    pub diagnostics: Vec<AuditGroup>,
}

#[derive(Debug, Clone)]
pub struct AuditOptions {
    pub limit: usize,
    pub include_failure_urls: bool,
    pub failure_category: Option<String>,
}

impl Default for AuditOptions {
    fn default() -> Self {
        Self {
            limit: 20,
            include_failure_urls: false,
            failure_category: None,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct AuditPage {
    pub url: String,
    pub title: String,
    pub format: String,
    pub content_chars: u64,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub(crate) struct AuditChunk {
    pub url: String,
    pub count: u64,
    pub chars: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct AuditAttempt {
    pub url: String,
    pub error: Option<String>,
    pub filter_reason: Option<String>,
    pub failure_category: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone)]
pub(crate) struct AuditEdge {
    pub from_url: String,
    pub to_url: String,
}

#[derive(Debug, Clone)]
pub(crate) struct AuditInput {
    pub pages: Vec<AuditPage>,
    pub chunks: Vec<AuditChunk>,
    pub attempts: Vec<AuditAttempt>,
    pub edges: Vec<AuditEdge>,
    pub total_chunks: u64,
    pub pages_without_chunks: usize,
    pub orphan_chunk_count: u64,
}

pub async fn audit_group(
    client: &DbClient,
    group: &str,
    options: &AuditOptions,
) -> Result<AuditReport> {
    let pages = load_pages(client, group).await?;
    let chunks = load_chunks(client, group).await?;
    let attempts = load_attempts(client, group).await?;
    let edges = load_edges(client, group).await?;
    let total_chunks = count_chunks(client, group).await?;
    let discovered_count = count_discovered(client, group).await?;
    let chunked_urls: HashSet<&str> = chunks.iter().map(|chunk| chunk.url.as_str()).collect();
    let pages_without_chunks = pages
        .iter()
        .filter(|page| !chunked_urls.contains(page.url.as_str()))
        .count();
    let linked_chunks: u64 = chunks.iter().map(|chunk| chunk.count).sum();
    let orphan_chunk_count = total_chunks.saturating_sub(linked_chunks);
    let input = AuditInput {
        pages,
        chunks,
        attempts,
        edges,
        total_chunks,
        pages_without_chunks,
        orphan_chunk_count,
    };
    let sections = candidates::build(&input, options);
    let actionable_count = sections.actionable.len();
    let mut actionable = sections.actionable;
    actionable.truncate(options.limit);
    Ok(AuditReport {
        group: group.to_string(),
        page_count: input.pages.len(),
        chunk_count: total_chunks as usize,
        crawl_url_count: input.attempts.len(),
        discovered_count: discovered_count as usize,
        pages_without_chunks,
        orphan_chunk_count: orphan_chunk_count as usize,
        actionable_count,
        actionable,
        filtered: sections.filtered,
        diagnostics: sections.diagnostics,
    })
}

async fn query_rows(client: &DbClient, sql: &str, group: &str) -> Result<Vec<Value>> {
    let mut response = client.query(sql).bind(("group", group.to_string())).await?;
    Ok(response.take(0)?)
}

async fn load_pages(client: &DbClient, group: &str) -> Result<Vec<AuditPage>> {
    let rows = query_rows(
        client,
        "SELECT url, title, format, string::len(content) AS content_chars, \
         string::slice(content, 0, 4000) AS content_preview \
         FROM page WHERE `group` = $group ORDER BY id",
        group,
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(AuditPage {
                url: string_field(&row, "url")?,
                title: string_field(&row, "title").unwrap_or_default(),
                format: string_field(&row, "format").unwrap_or_else(|| "markdown".to_string()),
                content_chars: number_field(&row, "content_chars"),
                preview: string_field(&row, "content_preview").unwrap_or_default(),
            })
        })
        .collect())
}

async fn load_chunks(client: &DbClient, group: &str) -> Result<Vec<AuditChunk>> {
    let rows = query_rows(
        client,
        "SELECT page.url AS url, count() AS chunk_count, \
         math::sum(string::len(chunk_text)) AS chunk_chars \
         FROM chunk WHERE `group` = $group GROUP BY page.url",
        group,
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(AuditChunk {
                url: string_field(&row, "url")?,
                count: number_field(&row, "chunk_count"),
                chars: number_field(&row, "chunk_chars"),
            })
        })
        .collect())
}

async fn load_attempts(client: &DbClient, group: &str) -> Result<Vec<AuditAttempt>> {
    let rows = query_rows(
        client,
        "SELECT url, error, filter_reason, failure_category, index_status FROM crawl_url \
         WHERE `group` = $group ORDER BY id",
        group,
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let error = optional_string_field(&row, "error");
            let filter_reason = optional_string_field(&row, "filter_reason").or_else(|| {
                error
                    .as_deref()
                    .and_then(FilterReason::legacy_filter_reason)
                    .map(str::to_owned)
            });
            let failure_category = optional_string_field(&row, "failure_category");
            let status = string_field(&row, "index_status").unwrap_or_else(|| {
                if error.is_some() {
                    "failed".to_string()
                } else if filter_reason.is_some() {
                    "filtered".to_string()
                } else {
                    "indexed".to_string()
                }
            });
            Some(AuditAttempt {
                url: string_field(&row, "url")?,
                error,
                filter_reason,
                failure_category,
                status,
            })
        })
        .collect())
}

async fn load_edges(client: &DbClient, group: &str) -> Result<Vec<AuditEdge>> {
    let rows = query_rows(
        client,
        "SELECT in.url AS from_url, out.url AS to_url \
         FROM discovered WHERE `group` = $group ORDER BY id",
        group,
    )
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            Some(AuditEdge {
                from_url: string_field(&row, "from_url")?,
                to_url: string_field(&row, "to_url")?,
            })
        })
        .collect())
}

async fn count_chunks(client: &DbClient, group: &str) -> Result<u64> {
    let rows = query_rows(
        client,
        "SELECT count() AS count FROM chunk WHERE `group` = $group GROUP ALL",
        group,
    )
    .await?;
    Ok(rows.first().map_or(0, |row| number_field(row, "count")))
}

async fn count_discovered(client: &DbClient, group: &str) -> Result<u64> {
    let rows = query_rows(
        client,
        "SELECT count() AS count FROM discovered WHERE `group` = $group GROUP ALL",
        group,
    )
    .await?;
    Ok(rows.first().map_or(0, |row| number_field(row, "count")))
}

fn string_field(row: &Value, key: &str) -> Option<String> {
    row.get(key)?.as_str().map(str::to_owned)
}

fn optional_string_field(row: &Value, key: &str) -> Option<String> {
    string_field(row, key).filter(|value| !value.is_empty())
}

fn number_field(row: &Value, key: &str) -> u64 {
    row.get(key)
        .and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
                .or_else(|| value.as_f64().map(|number| number.max(0.0) as u64))
        })
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::models::PageRecord;
    use chrono::Utc;

    #[tokio::test]
    async fn audit_empty_group_is_read_only() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;
        let report = audit_group(&db, "missing", &AuditOptions::default()).await?;
        assert_eq!(report.page_count, 0);
        assert_eq!(report.chunk_count, 0);
        assert!(report.actionable.is_empty());
        assert!(report.filtered.is_empty());
        assert!(report.diagnostics.is_empty());
        Ok(())
    }

    #[tokio::test]
    async fn audit_reports_pages_without_chunks_without_writing() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;
        db.insert_page(&PageRecord {
            id: None,
            group: "audit".to_string(),
            url: "https://example.com/".to_string(),
            title: "Example".to_string(),
            content: "content".to_string(),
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
        let report = audit_group(&db, "audit", &AuditOptions::default()).await?;
        assert_eq!(report.page_count, 1);
        assert_eq!(report.pages_without_chunks, 1);
        assert_eq!(report.actionable[0].kind, AuditKind::Integrity);
        let stats = db.group_stats("audit").await?;
        assert_eq!(stats.page_count, 1);
        Ok(())
    }
}
