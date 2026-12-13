use anyhow::Result;
use surrealdb::Surreal;
use surrealdb::engine::any::Any;
use surrealdb::opt::auth::Root;

use super::schema;

/// Wrapper around a SurrealDB connection (local SurrealKV, remote WS/HTTP, or memory).
#[derive(Debug, Clone)]
pub struct DbClient {
    inner: Surreal<Any>,
}

impl DbClient {
    /// Connect to a SurrealDB instance via a URL.
    ///
    /// Supported schemes:
    /// - `surrealkv://path` – embedded file-based database
    /// - `ws://user:pass@host:port` / `wss://...` – remote WebSocket
    /// - `http://user:pass@host:port` / `https://...` – remote HTTP
    /// - `mem://` – in-memory (ephemeral)
    pub async fn connect(url: &str) -> Result<Self> {
        let db = surrealdb::engine::any::connect(url).await?;

        // For remote endpoints, extract credentials from the URL and sign in.
        // SurrealDB's Any engine establishes the connection but does not
        // automatically authenticate using URL credentials.
        if let Ok(parsed) = url::Url::parse(url) {
            let scheme = parsed.scheme();
            if matches!(scheme, "ws" | "wss" | "http" | "https")
                && let Some(password) = parsed.password()
                && let Some(username) = (!parsed.username().is_empty()).then_some(parsed.username())
            {
                db.signin(Root {
                    username: username.to_owned(),
                    password: password.to_owned(),
                })
                .await?;
            }
        }

        Ok(Self { inner: db })
    }

    /// Connect to an in-memory database (for tests).
    pub async fn connect_mem() -> Result<Self> {
        let db = surrealdb::engine::any::connect("mem://").await?;
        Ok(Self { inner: db })
    }

    /// Select namespace and database.
    pub async fn use_ns_db(&self, ns: &str, db: &str) -> Result<()> {
        self.inner.use_ns(ns).use_db(db).await?;
        Ok(())
    }

    /// Bootstrap schema if not already present.
    pub async fn bootstrap(&self) -> Result<()> {
        schema::bootstrap(&self.inner).await
    }

    /// Connect, select namespace/database, and bootstrap in one call — the
    /// shared startup sequence for CLI and MCP entry points (DRY-4).
    pub async fn connect_ready(url: &str, ns: &str, db: &str) -> Result<Self> {
        let client = Self::connect(url).await?;
        client.use_ns_db(ns, db).await?;
        client.bootstrap().await?;
        Ok(client)
    }

    /// Connect to the configured default endpoint (`vibeeye`/`crawl`), ready
    /// for queries. Resolves the URL from config/env like the CLI does.
    pub async fn connect_default() -> Result<Self> {
        Self::connect_ready(&crate::config::resolve_db_url(), "vibeeye", "crawl").await
    }

    /// Remove all data for a specific group.
    ///
    /// Batched deletes (5k rows/round): a single transaction over a large
    /// group (16k pages / 112k chunks) fails with "failed transaction" on
    /// SurrealDB 4.0. Each batch commits independently; re-running after a
    /// failure is safe (deletes are idempotent).
    pub async fn reset_group(&self, group: &str) -> Result<()> {
        const BATCH: i64 = 5000;
        for table in [
            "chunk",
            "chunk_stage",
            "discovered",
            "crawl_url_attempt",
            "crawl_url",
            "page",
            "crawl_job",
        ] {
            // Compound-ID tables scan a primary-key prefix range; discovered
            // and crawl_job keep their indexed group filter.
            let source = match table {
                "page" => "page:[$group]..=[$group, ..]".to_string(),
                "crawl_url" => "crawl_url:[$group]..=[$group, ..]".to_string(),
                "chunk" => "chunk:[page:[$group, NONE], 0]..=[page:[$group, ..], $max]".to_string(),
                _ => format!("{table} WHERE `group` = $group"),
            };
            loop {
                // SurrealDB 4.0: DELETE returns an empty result, so loop on
                // the remaining count, not on deleted rows.
                let resp = self
                    .inner
                    .query(format!("DELETE (SELECT id FROM {source} LIMIT {BATCH});"))
                    .bind(("group", group.to_string()))
                    .bind(("max", i64::MAX))
                    .await?;
                resp.check()?;
                let mut resp = self
                    .inner
                    .query(format!(
                        "SELECT VALUE count() FROM ONLY (SELECT 1 FROM {source} LIMIT 1) GROUP ALL"
                    ))
                    .bind(("group", group.to_string()))
                    .bind(("max", i64::MAX))
                    .await?;
                let remaining: Option<i64> = resp.take(0)?;
                if remaining.unwrap_or(0) == 0 {
                    break;
                }
            }
        }
        Ok(())
    }

    /// Reset everything (all groups). Used with extreme caution.
    pub async fn reset_all(&self) -> Result<()> {
        // DDL statements cannot run inside a transaction; each is checked
        // individually so failures surface instead of being silently ignored.
        // Indexes and analyzers are removed before their tables: tearing down
        // a table with a live HNSW index pays per-row index maintenance.
        for stmt in [
            "REMOVE INDEX IF EXISTS hnsw_chunk_embedding ON chunk",
            "REMOVE TABLE IF EXISTS page",
            "REMOVE TABLE IF EXISTS discovered",
            "REMOVE TABLE IF EXISTS chunk",
            "REMOVE TABLE IF EXISTS chunk_stage",
            "REMOVE TABLE IF EXISTS crawl_url",
            "REMOVE TABLE IF EXISTS crawl_url_attempt",
            "REMOVE TABLE IF EXISTS crawl_job",
            "REMOVE TABLE IF EXISTS db_metadata",
            // SurrealKit catalog: clear stale entity/rollout/seed bookkeeping
            // so a re-bootstrap starts from a clean slate (S-9).
            "REMOVE TABLE IF EXISTS __entity",
            "REMOVE TABLE IF EXISTS __rollout",
            "REMOVE TABLE IF EXISTS __seed",
            "REMOVE ANALYZER IF EXISTS doc_analyzer",
        ] {
            let response = self.inner.query(stmt).await?;
            response.check()?;
        }
        Ok(())
    }
}

impl std::ops::Deref for DbClient {
    type Target = Surreal<Any>;

    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}
