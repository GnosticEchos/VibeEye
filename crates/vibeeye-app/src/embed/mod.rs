//! Embedding providers.
//!
//! Two backends behind one facade:
//! - HTTP (default): OpenAI-compatible endpoints (Ollama, OpenAI, vLLM, LM
//!   Studio). Selected by `provider = "openai-compatible"` (or any value other
//!   than the local aliases).
//! - Local (opt-in, `fastembed-embed` feature): in-process CPU inference of
//!   BERT-family models via fastembed's Candle backend. Selected by
//!   `provider = "fastembed"` (or `"local"` / `"candle"`). Removes the
//!   external-server round-trip and queueing.
//!
//! Call sites use [`EmbeddingProvider::new`] / `embed_batch` / `embed_single`
//! and are agnostic to the backend.

mod provider;
pub use provider::HttpProvider;

mod subprocess;
pub use subprocess::SubprocessProvider;

#[cfg(feature = "fastembed-embed")]
mod local;
#[cfg(feature = "fastembed-embed")]
pub use local::LocalProvider;

use anyhow::Result;

/// Which embedding space a call belongs to. `Query` and `Document` must
/// resolve to the same alias; `Route` may use a different (cheaper) model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbeddingRole {
    Document,
    Query,
    Route,
}

impl EmbeddingRole {
    pub fn key(self) -> &'static str {
        match self {
            Self::Document => "document",
            Self::Query => "query",
            Self::Route => "route",
        }
    }
}

/// Backend-agnostic embedding provider.
#[derive(Clone)]
pub enum EmbeddingProvider {
    Http(HttpProvider),
    #[cfg(feature = "fastembed-embed")]
    Local(LocalProvider),
    /// A local long-lived child process (embed-osmos / embed-vulkan).
    Subprocess(SubprocessProvider),
}

impl EmbeddingProvider {
    /// Construct the provider selected by `config.provider`.
    pub fn new(config: &crate::config::embeddings::EmbeddingConfig) -> Result<Self> {
        config.validate_roles().map_err(anyhow::Error::msg)?;
        let provider = config.provider.to_ascii_lowercase();
        if matches!(provider.as_str(), "subprocess" | "osmos" | "embed") {
            return Ok(Self::Subprocess(SubprocessProvider::new(config)?));
        }
        let is_local = matches!(provider.as_str(), "fastembed" | "local" | "candle");
        #[cfg(feature = "fastembed-embed")]
        if is_local {
            return Ok(Self::Local(LocalProvider::new(config)?));
        }
        #[cfg(not(feature = "fastembed-embed"))]
        if is_local {
            anyhow::bail!(
                "provider '{}' requires the 'fastembed-embed' feature (rebuild with --features fastembed-embed)",
                config.provider
            );
        }
        Ok(Self::Http(HttpProvider::new(config)?))
    }

    /// Embed a batch of texts.
    pub async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        match self {
            Self::Http(p) => p.embed_batch(texts).await,
            #[cfg(feature = "fastembed-embed")]
            Self::Local(p) => p.embed_batch(texts).await,
            Self::Subprocess(p) => p.embed_batch(texts).await,
        }
    }

    /// Embed a batch with an explicit model alias (role routing).
    pub async fn embed_batch_as(&self, model: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        match self {
            Self::Http(p) => p.embed_batch_as(model, texts).await,
            #[cfg(feature = "fastembed-embed")]
            Self::Local(p) => p.embed_batch_as(model, texts).await,
            Self::Subprocess(p) => p.embed_batch_as(model, texts).await,
        }
    }

    /// Embed a single text with an explicit model alias.
    pub async fn embed_single_as(&self, model: &str, text: &str) -> Result<Vec<f32>> {
        let mut v = self.embed_batch_as(model, &[text.to_string()]).await?;
        anyhow::ensure!(
            v.len() == 1,
            "provider returned {} embeddings for one text",
            v.len()
        );
        Ok(v.remove(0))
    }

    /// Embed a single text.
    pub async fn embed_single(&self, text: &str) -> Result<Vec<f32>> {
        match self {
            Self::Http(p) => p.embed_single(text).await,
            #[cfg(feature = "fastembed-embed")]
            Self::Local(p) => p.embed_single(text).await,
            Self::Subprocess(p) => {
                let mut v = p.embed_batch(&[text.to_string()]).await?;
                anyhow::ensure!(
                    v.len() == 1,
                    "subprocess returned {} embeddings for one text",
                    v.len()
                );
                Ok(v.remove(0))
            }
        }
    }
}
