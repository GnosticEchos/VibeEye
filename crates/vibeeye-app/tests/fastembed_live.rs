//! Opt-in live inference test for the fastembed backend.
//!
//! Downloads a small BERT model from the Hub on first run (network required),
//! so it is skipped unless VIBEYE_FASTEMBED_TEST=1. Verifies real in-process
//! embedding: correct dimension, L2-normalized, and sane similarity ordering.
//!
//! Run: VIBEYE_FASTEMBED_TEST=1 \
//!      cargo test -p vibeeye-app --features fastembed-embed,servo --test fastembed_live

#[tokio::test]
async fn fastembed_local_inference() -> anyhow::Result<()> {
    if std::env::var("VIBEYE_FASTEMBED_TEST").as_deref() != Ok("1") {
        eprintln!("VIBEYE_FASTEMBED_TEST not set; skipping live fastembed test");
        return Ok(());
    }
    let config = vibeeye_app::config::embeddings::EmbeddingConfig {
        provider: "fastembed".to_string(),
        model: "BAAI/bge-small-en-v1.5".to_string(),
        context_window: 512,
        ..Default::default()
    };
    let provider = vibeeye_app::embed::EmbeddingProvider::new(&config)?;

    let batch = provider
        .embed_batch(&[
            "Mars is the fourth planet from the Sun, known as the red planet.".to_string(),
            "A balanced diet and regular exercise support good health.".to_string(),
        ])
        .await?;
    assert_eq!(batch.len(), 2);
    // bge-small-en-v1.5 is 384-dimensional.
    assert_eq!(batch[0].len(), 384, "expected 384-dim bge-small vectors");
    assert_eq!(batch[1].len(), 384);

    // L2-normalized (fastembed normalizes).
    for v in &batch {
        let norm: f32 = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-3, "vector not normalized: {norm}");
    }

    // Query embedding (bge instruction prefix applied) is also 384-d.
    let q = provider
        .embed_single("which planet is known as the red planet")
        .await?;
    assert_eq!(q.len(), 384);

    // Cosine similarity: the Mars passage must score clearly higher than an
    // unrelated health passage for a Mars query (normalized => dot == cosine).
    let dot = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f32>();
    let sim_mars = dot(&q, &batch[0]);
    let sim_unrelated = dot(&q, &batch[1]);
    assert!(
        sim_mars > sim_unrelated + 0.05,
        "expected Mars clearly > unrelated, got {sim_mars} vs {sim_unrelated}"
    );
    Ok(())
}
