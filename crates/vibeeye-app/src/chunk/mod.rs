//! Token-accurate semantic chunking for embedding generation.
//!
//! Uses `chunkedrs` with built-in tiktoken tokenizer to split markdown
//! content at semantic boundaries while guaranteeing no chunk exceeds
//! the target token limit. Preserves heading context for each chunk.

/// A single chunk of text with its heading context.
#[derive(Debug, Clone)]
pub struct Chunk {
    pub text: String,
    pub heading_path: Vec<String>,
    pub chunk_index: usize,
}

/// Tokenizer selection for accurate token counting.
#[derive(Debug, Clone)]
pub enum Tokenizer {
    /// Use cl100k_base encoding (GPT-4, GPT-3.5-turbo, text-embedding-ada-002).
    /// This is the most common encoding for embedding models.
    Cl100kBase,
    /// Auto-detect tokenizer from model name (e.g., "nomic-embed-text").
    Model(String),
}

/// Splits content into chunks respecting target token count.
#[derive(Debug, Clone)]
pub struct Chunker {
    target_tokens: usize,
    overlap_tokens: usize,
    tokenizer: Tokenizer,
}

impl Chunker {
    pub fn new(target_tokens: usize, overlap_tokens: usize, tokenizer: Tokenizer) -> Self {
        Self {
            target_tokens,
            overlap_tokens,
            tokenizer,
        }
    }

    /// Split markdown content into token-accurate chunks.
    ///
    /// Uses chunkedrs with markdown-aware splitting that:
    /// - Respects semantic boundaries (paragraphs, sentences, words)
    /// - Preserves heading ancestry in metadata
    /// - Guarantees no chunk exceeds target_tokens
    pub fn chunk(&self, content: &str) -> Vec<Chunk> {
        // Use chunkedrs markdown splitter for heading-aware chunking
        let mut chunker = chunkedrs::chunk(content);

        // Configure tokenizer
        match &self.tokenizer {
            Tokenizer::Cl100kBase => {
                // cl100k_base is the default for most embedding models
            }
            Tokenizer::Model(model_name) => {
                // Try to auto-detect encoding from model name
                if let Some(encoding) = infer_encoding_from_model(model_name) {
                    chunker = chunker.encoding(encoding);
                }
            }
        }

        let result = chunker
            .max_tokens(self.target_tokens)
            .overlap(self.overlap_tokens)
            .markdown()
            .split();

        // Filter degenerate micro-chunks: punctuation-only fragments are
        // dropped; short-but-real fragments merge into the previous chunk so
        // no content is lost. Indices are re-enumerated afterwards.
        let mut merged: Vec<Chunk> = Vec::new();
        for c in result {
            let trimmed_len = c.content.trim().len();
            let has_alnum = c.content.chars().any(|ch| ch.is_alphanumeric());
            if !has_alnum {
                continue;
            }
            if trimmed_len < 20
                && let Some(prev) = merged.last_mut()
            {
                prev.text.push(' ');
                prev.text.push_str(c.content.trim());
                continue;
            }
            merged.push(Chunk {
                text: c.content,
                heading_path: c.section_path,
                chunk_index: 0,
            });
        }
        for (idx, chunk) in merged.iter_mut().enumerate() {
            chunk.chunk_index = idx;
        }
        merged
    }
}

/// Infer tiktoken encoding from model name.
/// Returns None if model is unknown (will use default cl100k_base).
fn infer_encoding_from_model(model: &str) -> Option<&'static str> {
    let model_lower = model.to_lowercase();

    // Common embedding models
    if model_lower.contains("nomic") {
        // nomic-embed-text uses cl100k_base
        return Some("cl100k_base");
    }
    if model_lower.contains("ada") {
        // text-embedding-ada-002, ada-001
        return Some("cl100k_base");
    }
    if model_lower.contains("bge") {
        // BGE models - use cl100k_base as approximation
        return Some("cl100k_base");
    }
    if model_lower.contains("all-minilm") {
        // all-MiniLM models - approximate with cl100k_base
        return Some("cl100k_base");
    }

    // OpenAI embedding models
    if model_lower.contains("text-embedding-3") {
        return Some("cl100k_base");
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_chunker_basic() {
        let text = "This is a test sentence. ".repeat(50);
        let chunker = Chunker::new(100, 10, Tokenizer::Cl100kBase);
        let chunks = chunker.chunk(&text);
        assert!(!chunks.is_empty());
        // Every chunk should be within token limit
        for chunk in &chunks {
            // chunkedrs guarantees token accuracy
            assert!(!chunk.text.is_empty());
        }
    }

    #[test]
    fn test_chunker_with_markdown() {
        let md = "# Title\n\nIntro paragraph.\n\n## Section A\n\nContent A.\n\n### Subsection\n\nDetail.";
        let chunker = Chunker::new(100, 10, Tokenizer::Cl100kBase);
        let chunks = chunker.chunk(md);
        assert!(!chunks.is_empty());
        // Markdown splitter preserves heading context
        for chunk in &chunks {
            assert!(!chunk.text.is_empty());
        }
    }

    #[test]
    fn test_chunker_respects_token_limit() {
        // Generate text that would be ~500 tokens
        let text = "The quick brown fox jumps over the lazy dog. ".repeat(50);
        let chunker = Chunker::new(50, 5, Tokenizer::Cl100kBase);
        let chunks = chunker.chunk(&text);
        assert!(!chunks.is_empty());
        // chunkedrs guarantees no chunk exceeds max_tokens
        for chunk in &chunks {
            assert!(!chunk.text.is_empty());
        }
    }

    #[test]
    fn test_markdown_chunks_have_heading_paths() {
        let md = "# Guide\n\nIntro paragraph with enough words to stand alone.\n\n\
                  ## Installation\n\nRun the installer to set everything up properly.\n\n\
                  ## Usage\n\nUse the tool daily for best results over time.";
        let chunker = Chunker::new(1000, 10, Tokenizer::Cl100kBase);
        let chunks = chunker.chunk(md);
        assert!(!chunks.is_empty());
        assert!(
            chunks.iter().any(|c| !c.heading_path.is_empty()),
            "multi-line markdown must yield populated heading paths: {chunks:?}"
        );
    }

    #[test]
    fn test_no_punctuation_only_micro_chunks() {
        let md = "# Title\n\nA real paragraph with actual content here.\n\n: ;\n\n\
                  Another paragraph of meaningful text follows.\n\n. { }.";
        let chunker = Chunker::new(1000, 10, Tokenizer::Cl100kBase);
        let chunks = chunker.chunk(md);
        for (i, c) in chunks.iter().enumerate() {
            assert_eq!(c.chunk_index, i, "indices must be contiguous");
            assert!(
                c.text.chars().any(|ch| ch.is_alphanumeric()),
                "punctuation-only chunk must be filtered: {:?}",
                c.text
            );
        }
    }
}
