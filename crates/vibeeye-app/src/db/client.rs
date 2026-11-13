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

    /// Remove all data for a specific group.
    pub async fn reset_group(&self, group: &str) -> Result<()> {
        // Use indexed SELECT subqueries because DELETE WHERE does not use
        // indexes as of SurrealDB v3 (fixed planned for v2.3.0+).
        // Chunk deletion is unconditional: a SurrealDB-only build can still
        // operate on a database that already contains chunks.
        let response = self
            .inner
            .query(
                "BEGIN;
                 DELETE (SELECT id FROM page WHERE `group` = $group);
                 DELETE (SELECT id FROM discovered WHERE `group` = $group);
                 DELETE (SELECT id FROM chunk WHERE `group` = $group);
                 DELETE (SELECT id FROM crawl_url WHERE `group` = $group);
                 DELETE (SELECT id FROM crawl_job WHERE `group` = $group);
                 COMMIT;",
            )
            .bind(("group", group.to_string()))
            .await?;
        response.check()?;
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
            "REMOVE TABLE IF EXISTS crawl_url",
            "REMOVE TABLE IF EXISTS crawl_job",
            "REMOVE TABLE IF EXISTS db_metadata",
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
