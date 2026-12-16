//! Live end-to-end test: VibeEye's subprocess provider against the real
//! `embed-osmos` / `embed-vulkan` binary.
//!
//! Ignored by default because it needs local models. Run with:
//!
//! ```sh
//! OSM_EMBED_BIN=./target/release/embed-osmos \
//! OSM_TOKENIZER_JSON=~/Projects/models/qwen3-embedding-0.6b/tokenizer.json \
//! OSM_DECISION_GGUF=~/Projects/models/qwen3-embedding-0.6b/Qwen3-Embedding-0.6B-Q8_0.gguf \
//! cargo test -p vibeeye-app --features embeddings --test subprocess_live -- --ignored --nocapture
//! ```

use vibeeye_app::config::embeddings::EmbeddingConfig;
use vibeeye_app::embed::{EmbeddingProvider, SubprocessProvider};

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} must be set for this live test"))
}

fn config() -> EmbeddingConfig {
    EmbeddingConfig {
        provider: "subprocess".into(),
        binary: Some(env("OSM_EMBED_BIN")),
        args: Some(vec![
            "--tokenizer".into(),
            env("OSM_TOKENIZER_JSON"),
            "--model".into(),
            format!("decision={}", env("OSM_DECISION_GGUF")),
        ]),
        model: "decision".into(),
        context_window: 512,
        dimensions: Some(1024),
        ..Default::default()
    }
}

fn check_unit_norm(v: &[f32], dim: usize) {
    assert_eq!(v.len(), dim);
    let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    assert!((norm - 1.0).abs() < 1e-3, "not unit norm: {norm}");
}

#[tokio::test]
#[ignore = "needs OSM_EMBED_BIN, OSM_TOKENIZER_JSON and OSM_DECISION_GGUF"]
async fn subprocess_provider_against_real_binary() {
    let p = SubprocessProvider::new(&config()).unwrap();
    let out = p
        .embed_batch(&["hello world".to_string(), "a second text".to_string()])
        .await
        .unwrap();
    assert_eq!(out.len(), 2);
    for v in &out {
        check_unit_norm(v, 1024);
    }
    // same text, later request: the child is reused and deterministic
    let again = p.embed_batch(&["hello world".to_string()]).await.unwrap();
    let dot: f32 = out[0].iter().zip(&again[0]).map(|(a, b)| a * b).sum();
    assert!(dot > 0.999, "reused child changed the vector: {dot}");
}

#[tokio::test]
#[ignore = "needs OSM_EMBED_BIN, OSM_TOKENIZER_JSON and OSM_DECISION_GGUF"]
async fn facade_selects_the_subprocess_backend() {
    let p = EmbeddingProvider::new(&config()).unwrap();
    assert!(matches!(p, EmbeddingProvider::Subprocess(_)));
    let v = p.embed_single("hello world").await.unwrap();
    check_unit_norm(&v, 1024);
}
