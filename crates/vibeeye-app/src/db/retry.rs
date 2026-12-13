use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::DbClient;
use super::failures::category;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetryUrl {
    pub url: String,
    pub depth: i64,
    pub http_status: Option<i64>,
    pub error: String,
    pub failure_category: Option<String>,
    pub backend: Option<String>,
    pub last_seen: Option<String>,
}

pub async fn retry_urls(
    client: &DbClient,
    group: &str,
    wanted_category: &str,
    limit: usize,
) -> Result<Vec<RetryUrl>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    let wanted_category = wanted_category.to_ascii_lowercase();
    let mut response = client
        .query(
            "SELECT url, depth, http_status, error, failure_category, backend, last_seen \
             FROM crawl_url WHERE `group` = $group AND index_status = 'failed' \
             AND error != NONE ORDER BY last_seen DESC",
        )
        .bind(("group", group.to_string()))
        .await?;
    let rows: Vec<Value> = response.take(0)?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let error = string_field(&row, "error")?;
            Some(RetryUrl {
                url: string_field(&row, "url")?,
                depth: number_field(&row, "depth"),
                http_status: optional_number_field(&row, "http_status"),
                error,
                failure_category: optional_string_field(&row, "failure_category"),
                backend: optional_string_field(&row, "backend"),
                last_seen: optional_string_field(&row, "last_seen"),
            })
        })
        .filter(|row| {
            row.failure_category
                .as_deref()
                .unwrap_or_else(|| category(&row.error).as_str())
                == wanted_category
        })
        .take(limit)
        .collect())
}

fn string_field(row: &Value, key: &str) -> Option<String> {
    row.get(key)?.as_str().map(str::to_owned)
}

fn optional_string_field(row: &Value, key: &str) -> Option<String> {
    string_field(row, key).filter(|value| !value.is_empty())
}

fn number_field(row: &Value, key: &str) -> i64 {
    row.get(key)
        .and_then(|value| {
            value
                .as_i64()
                .or_else(|| value.as_u64().map(|number| number as i64))
        })
        .unwrap_or(0)
}

fn optional_number_field(row: &Value, key: &str) -> Option<i64> {
    row.get(key).and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_u64().map(|number| number as i64))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn selects_only_requested_failure_category() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;
        db.query(
            "UPSERT crawl_url:['retry', 'https://example.com/a'] SET `group` = 'retry', \
             url = 'https://example.com/a', depth = 0, http_status = NONE, \
             error = 'bot challenge detected', backend = 'servo', index_status = 'failed', \
             page = NONE, job = NONE; \
             UPSERT crawl_url:['retry', 'https://example.com/b'] SET `group` = 'retry', \
             url = 'https://example.com/b', depth = 1, http_status = 404, \
             error = 'HTTP 404', backend = 'servo', index_status = 'failed', \
             page = NONE, job = NONE;",
        )
        .await?
        .check()?;
        let rows = retry_urls(&db, "retry", "bot-challenge", 10).await?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].url, "https://example.com/a");
        assert_eq!(rows[0].depth, 0);
        assert_eq!(rows[0].backend.as_deref(), Some("servo"));
        Ok(())
    }

    #[tokio::test]
    async fn limit_is_respected() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;
        db.query(
            "UPSERT crawl_url:['retry', 'https://example.com/a'] SET `group` = 'retry', \
             url = 'https://example.com/a', depth = 0, http_status = NONE, \
             error = 'bot challenge detected', backend = 'servo', index_status = 'failed', \
             page = NONE, job = NONE; \
             UPSERT crawl_url:['retry', 'https://example.com/b'] SET `group` = 'retry', \
             url = 'https://example.com/b', depth = 0, http_status = NONE, \
             error = 'bot challenge detected', backend = 'servo', index_status = 'failed', \
             page = NONE, job = NONE;",
        )
        .await?
        .check()?;
        let rows = retry_urls(&db, "retry", "bot-challenge", 1).await?;
        assert_eq!(rows.len(), 1);
        Ok(())
    }
}
