//! High-level text search entry points shared by CLI and MCP (DRY-3):
//! embed a query string, then dispatch to the SQL-level vector/hybrid search
//! in [`super::search`]. Keeping provider setup here means callers never
//! duplicate embedding-config loading.

use anyhow::Result;

use crate::db::DbClient;

/// Hybrid retrieval strategy: independent BM25 + vector paths fused by
/// reciprocal rank (Rrf), or BM25 pre-filter then vector rerank (Cascade).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HybridMode {
    Cascade,
    Rrf,
}

impl std::str::FromStr for HybridMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "cascade" => Ok(HybridMode::Cascade),
            "rrf" => Ok(HybridMode::Rrf),
            other => Err(format!(
                "unknown hybrid mode '{other}'; expected cascade or rrf"
            )),
        }
    }
}

impl DbClient {
    /// Embed a text query and run vector similarity search.
    pub async fn vector_search_text(
        &self,
        group: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<crate::db::models::VectorResult>> {
        let config = crate::config::embeddings::load_embedding_config()?;
        let provider = crate::embed::EmbeddingProvider::new(&config)?;
        let embedding = provider
            .embed_single_as(
                config.alias_for(crate::embed::EmbeddingRole::Query.key()),
                &config.query_text(query),
            )
            .await?;
        self.knn_search(group, &embedding, limit).await
    }

    /// Embed a text query and run hybrid search in the given mode.
    pub async fn hybrid_search_text(
        &self,
        group: Option<&str>,
        query: &str,
        mode: HybridMode,
        bm25_limit: usize,
        limit: usize,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        let config = crate::config::embeddings::load_embedding_config()?;
        let provider = crate::embed::EmbeddingProvider::new(&config)?;
        let embedding = provider
            .embed_single_as(
                config.alias_for(crate::embed::EmbeddingRole::Query.key()),
                &config.query_text(query),
            )
            .await?;
        match mode {
            HybridMode::Cascade => {
                self.hybrid_search(group, query, &embedding, bm25_limit, limit)
                    .await
            }
            HybridMode::Rrf => {
                self.rrf_search(group, query, &embedding, bm25_limit, limit, limit)
                    .await
            }
        }
    }
}
