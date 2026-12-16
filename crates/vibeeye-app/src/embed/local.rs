//! In-process CPU embedding inference via fastembed's Candle-backed BERT
//! encoder (`bert-text` feature). Opt-in alternative to the HTTP endpoint
//! provider (`provider = "fastembed"` or `"local"`).
//!
//! Removes the external-server round-trip and queueing that caused SLOW
//! embedding episodes. CPU-only here: Candle has no ROCm/Vulkan backend, but
//! small BERT models (bge-small/base, mxbai) run fast on a many-core CPU.
//!
//! fastembed handles hub download/caching, tokenization, batching, CLS pooling
//! and L2 normalization. Models are CLS-pooled BERT-family encoders; bge-en-v1.5
//! retrieval queries get the standard instruction prefix.

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use candle_core::{DType, Device};
use fastembed::BertTextEmbedding;

/// Loaded model, shared across calls (embed takes `&self`).
struct Inner {
    model: BertTextEmbedding,
}

/// In-process fastembed embedding provider.
#[derive(Clone)]
pub struct LocalProvider {
    model_id: String,
    query_prefix: Option<String>,
    max_length: usize,
    inner: tokio::sync::OnceCell<Arc<Inner>>,
}

impl LocalProvider {
    /// Build a provider from config. The model is loaded lazily on first embed
    /// (downloads weights on first use), so construction is cheap and sync.
    pub fn new(config: &crate::config::embeddings::EmbeddingConfig) -> Result<Self> {
        if config.model.is_empty() {
            return Err(anyhow!(
                "fastembed provider requires a model id (e.g. BAAI/bge-small-en-v1.5)"
            ));
        }
        let is_bge = config.model.to_lowercase().contains("bge");
        // bge-en-v1.5 retrieval: prefix short queries with this instruction.
        let query_prefix = if is_bge {
            Some("Represent this sentence for searching relevant passages: ".to_string())
        } else {
            None
        };
        let max_length = if config.context_window > 0 {
            config.context_window
        } else {
            512
        };
        Ok(Self {
            model_id: config.model.clone(),
            query_prefix,
            max_length,
            inner: tokio::sync::OnceCell::new(),
        })
    }

    /// Role routing: the local backend has one loaded model, so a different
    /// alias is only noted (never silently changes the embedding space).
    pub async fn embed_batch_as(&self, model: &str, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if model != self.model_id {
            tracing::debug!(requested = model, loaded = %self.model_id, "local provider ignores alias");
        }
        self.embed_batch(texts).await
    }

    async fn inner(&self) -> Result<&Arc<Inner>> {
        self.inner
            .get_or_try_init(|| async {
                let model_id = self.model_id.clone();
                let max_length = self.max_length;
                // from_hf downloads (cached) + mmap-loads weights: blocking.
                let model = tokio::task::spawn_blocking(move || {
                    match BertTextEmbedding::from_hf(&model_id, &Device::Cpu, DType::F32, max_length) {
                        Ok(m) => Ok(m),
                        Err(e) => {
                            // bert-text only supports absolute position embeddings.
                            // ALiBi models (jina-v2/v3) lack a learned position table
                            // and fail with a cryptic tensor error — translate it.
                            let msg = e.to_string();
                            if msg.contains("position_embeddings")
                                && let Some(pos) = cached_position_type(&model_id)
                                && !pos.eq_ignore_ascii_case("absolute")
                            {
                                Err(anyhow!(
                                    "model '{model_id}' uses '{pos}' position embeddings, which the \
                                     fastembed bert-text backend does not support (absolute only). \
                                     Use an absolute-position BERT model such as BAAI/bge-base-en-v1.5 \
                                     (768-d) or BAAI/bge-small-en-v1.5 (384-d), or serve this model \
                                     over an OpenAI-compatible endpoint (provider = \"openai-compatible\")."
                                ))
                            } else {
                                Err(anyhow!("loading model weights: {msg}"))
                            }
                        }
                    }
                })
                .await
                .context("fastembed model load task panicked")?
                .with_context(|| format!("loading fastembed model {}", self.model_id))?;
                tracing::info!(model = %self.model_id, "fastembed embedding model loaded (CPU)");
                Ok::<_, anyhow::Error>(Arc::new(Inner { model }))
            })
            .await
    }

    /// Embed a batch of texts (fastembed batches internally; CLS + L2 norm).
    pub async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let inner = self.inner().await?.clone();
        let texts = texts.to_vec();
        tokio::task::spawn_blocking(move || {
            inner
                .model
                .embed(&texts)
                .map_err(|e| anyhow!("fastembed embed failed: {e}"))
        })
        .await
        .context("fastembed embed task panicked")?
    }

    /// Embed a single text (query). Applies the bge retrieval instruction when
    /// the model is a bge variant.
    pub async fn embed_single(&self, text: &str) -> Result<Vec<f32>> {
        let input = match &self.query_prefix {
            Some(prefix) => format!("{prefix}{text}"),
            None => text.to_string(),
        };
        let mut batch = self.embed_batch(&[input]).await?;
        batch
            .pop()
            .ok_or_else(|| anyhow!("empty embedding response"))
    }
}

/// Read `position_embedding_type` from a model's cached config.json, if present.
///
/// fastembed caches HF repos as `<cache>/models--<owner>--<name>/snapshots/<rev>/`.
/// Used to translate ALiBi load failures into actionable guidance.
fn cached_position_type(model_id: &str) -> Option<String> {
    let cache = std::path::PathBuf::from(fastembed::get_cache_dir());
    let repo_dir = cache.join(format!("models--{}", model_id.replace('/', "--")));
    let snapshots = repo_dir.join("snapshots");
    for entry in std::fs::read_dir(snapshots).ok()?.flatten() {
        let cfg_path = entry.path().join("config.json");
        if let Ok(bytes) = std::fs::read(&cfg_path)
            && let Ok(cfg) = serde_json::from_slice::<serde_json::Value>(&bytes)
            && let Some(pos) = cfg.get("position_embedding_type").and_then(|v| v.as_str())
        {
            return Some(pos.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider(model: &str) -> LocalProvider {
        let config = crate::config::embeddings::EmbeddingConfig {
            provider: "fastembed".to_string(),
            model: model.to_string(),
            ..Default::default()
        };
        LocalProvider::new(&config).unwrap()
    }

    #[test]
    fn bge_gets_query_prefix() {
        assert!(provider("BAAI/bge-small-en-v1.5").query_prefix.is_some());
    }

    #[test]
    fn non_bge_no_prefix() {
        assert!(
            provider("mixedbread-ai/mxbai-embed-large-v1")
                .query_prefix
                .is_none()
        );
    }

    #[test]
    fn empty_model_rejected() {
        let config = crate::config::embeddings::EmbeddingConfig {
            provider: "fastembed".to_string(),
            model: String::new(),
            ..Default::default()
        };
        assert!(LocalProvider::new(&config).is_err());
    }

    #[tokio::test]
    async fn empty_batch_returns_empty() {
        let p = provider("BAAI/bge-small-en-v1.5");
        assert!(p.embed_batch(&[]).await.unwrap().is_empty());
    }
}
