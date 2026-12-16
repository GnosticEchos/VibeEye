//! Embedding provider configuration.
//!
//! Supports OpenAI-compatible HTTP endpoints (Ollama, OpenAI, etc.).

use serde::{Deserialize, Serialize};

/// Configuration for an external embedding provider.
#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct EmbeddingConfig {
    /// Provider type — only "openai-compatible" is supported.
    pub provider: String,
    /// HTTP endpoint URL (e.g. "http://localhost:11434/v1/embeddings").
    #[serde(default)]
    pub endpoint: String,
    /// Multiple HTTP endpoint URLs for load balancing across instances.
    pub endpoints: Option<Vec<String>>,
    /// Model name (e.g. "nomic-embed-text").
    pub model: String,
    /// Vector dimension expected from this model (optional — auto-detected from server response).
    pub dimensions: Option<usize>,
    /// Max tokens per context window.
    pub context_window: usize,
    /// Optional API key — may contain `${VAR}` env references.
    pub api_key: Option<String>,
    /// Target chunk size in tokens (default: 512).
    pub chunk_size: Option<usize>,
    /// Chunk overlap in tokens (default: 50).
    pub chunk_overlap: Option<usize>,
    /// Max concurrent embedding requests (default: 4).
    pub embed_concurrency: Option<usize>,

    // ---- subprocess provider (`provider = "subprocess"`) ----
    /// Binary path or PATH name (e.g. "embed-osmos").
    #[serde(default)]
    pub binary: Option<String>,
    /// Extra argv passed verbatim. Must not change stdin/stdout framing
    /// (`-f`/`--file`, `--format`, `--binary`); VibeEye appends nothing.
    #[serde(default)]
    pub args: Option<Vec<String>>,
    /// Wire protocol: "jsonl" (v1) or the reserved "binary".
    #[serde(default)]
    pub protocol: Option<String>,
    /// Reserved handshake version for the binary protocol.
    #[serde(default)]
    pub protocol_version: Option<u32>,
    /// Bound on spawn + first response, ms. 0 disables the startup bound.
    #[serde(default)]
    pub startup_timeout_ms: Option<u64>,
    /// Per-request timeout, ms (default 60000).
    #[serde(default)]
    pub request_timeout_ms: Option<u64>,
    /// Restart budget in a rolling window (default 3); resets after healthy
    /// requests.
    #[serde(default)]
    pub max_restarts: Option<u32>,

    /// Prefix prepended to queries only (never documents). Model-specific,
    /// e.g. Qwen3-Embedding's "Instruct: ...\nQuery: " or bge's
    /// "Represent this sentence for searching relevant passages: ".
    #[serde(default)]
    pub query_instruction: Option<String>,

    /// Per-role model aliases: `document`, `query`, `route`. Unset roles use
    /// `model`. `query` and `document` must resolve to the same alias (their
    /// vectors are compared); `route` may differ.
    #[serde(default)]
    pub roles: Option<std::collections::HashMap<String, String>>,
}

impl EmbeddingConfig {
    /// Resolve API key, interpolating `${VAR}` and `$VAR` references.
    pub fn resolved_api_key(&self) -> Option<String> {
        self.api_key.as_ref().map(|k| interpolate_env_vars(k))
    }

    /// Target chunk size with default.
    pub fn target_chunk_size(&self) -> usize {
        self.chunk_size.unwrap_or(512)
    }

    /// Chunk overlap with default.
    pub fn chunk_overlap(&self) -> usize {
        self.chunk_overlap.unwrap_or(50)
    }

    /// Embedding concurrency with default.
    pub fn embed_concurrency(&self) -> usize {
        self.embed_concurrency.unwrap_or(4).max(1)
    }

    pub fn binary(&self) -> Option<&str> {
        self.binary.as_deref()
    }

    pub fn args(&self) -> &[String] {
        self.args.as_deref().unwrap_or(&[])
    }

    pub fn protocol(&self) -> &str {
        self.protocol.as_deref().unwrap_or("jsonl")
    }

    pub fn request_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.request_timeout_ms.unwrap_or(60_000))
    }

    pub fn startup_timeout(&self) -> Option<std::time::Duration> {
        match self.startup_timeout_ms {
            Some(0) | None => None,
            Some(ms) => Some(std::time::Duration::from_millis(ms)),
        }
    }

    pub fn max_restarts(&self) -> u32 {
        self.max_restarts.unwrap_or(3)
    }

    /// The text a query is embedded from: instruction prefix (if any) + query.
    pub fn query_text<'a>(&self, query: &'a str) -> std::borrow::Cow<'a, str> {
        match &self.query_instruction {
            Some(prefix) if !prefix.is_empty() => {
                std::borrow::Cow::Owned(format!("{prefix}{query}"))
            }
            _ => std::borrow::Cow::Borrowed(query),
        }
    }

    /// Alias for a role, falling back to `model`.
    pub fn alias_for(&self, role: &str) -> &str {
        self.roles
            .as_ref()
            .and_then(|m| m.get(role))
            .map(String::as_str)
            .unwrap_or(&self.model)
    }

    /// Rejects unknown roles, empty aliases, and a query/document split
    /// (their vectors must live in the same space).
    pub fn validate_roles(&self) -> Result<(), String> {
        let Some(roles) = &self.roles else {
            return Ok(());
        };
        for (role, alias) in roles {
            if !matches!(role.as_str(), "document" | "query" | "route") {
                return Err(format!(
                    "unknown embeddings role '{role}' (expected document, query, route)"
                ));
            }
            if alias.trim().is_empty() {
                return Err(format!("embeddings role '{role}' has an empty alias"));
            }
        }
        if self.alias_for("query") != self.alias_for("document") {
            return Err(format!(
                "query alias '{}' must match document alias '{}': their vectors are compared",
                self.alias_for("query"),
                self.alias_for("document")
            ));
        }
        Ok(())
    }

    /// Return all endpoint URLs for load balancing.
    /// If `endpoints` is set, returns those; otherwise returns a single-element
    /// vec containing `endpoint`.
    pub fn endpoints(&self) -> Vec<String> {
        if let Some(eps) = &self.endpoints
            && !eps.is_empty()
        {
            return eps.clone();
        }
        vec![self.endpoint.clone()]
    }
}

/// Load the embedding configuration from the default config path.
pub fn load_embedding_config() -> crate::Result<EmbeddingConfig> {
    let config_path = dirs::config_dir()
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("vibe-eye")
        .join("crawl.toml");

    let config = if config_path.exists() {
        super::crawl::CrawlConfig::load(Some(&config_path))?
    } else {
        super::crawl::CrawlConfig::default()
    };

    config.global.embeddings.ok_or_else(|| {
        crate::Error::Config(
            "no [embeddings] section found in config. Add one to ~/.config/vibe-eye/crawl.toml"
                .to_string(),
        )
    })
}

/// Replace `${VAR}` and `$VAR` with environment variable values.
pub fn interpolate_env_vars(value: &str) -> String {
    replace_plain_vars(&replace_braced_vars(value))
}

fn replace_braced_vars(value: &str) -> String {
    let mut result = value.to_string();
    loop {
        if let Some(start) = result.find("${")
            && let Some(end) = result[start..].find('}')
        {
            let var_name = &result[start + 2..start + end];
            let full = &result[start..start + end + 1];
            let replacement = std::env::var(var_name).unwrap_or_default();
            result = result.replacen(full, &replacement, 1);
            continue;
        }
        break;
    }
    result
}

fn replace_plain_vars(value: &str) -> String {
    let mut output = String::new();
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '$' {
            let mut var_name = String::new();
            while let Some(&next) = chars.peek() {
                if next.is_alphanumeric() || next == '_' {
                    var_name.push(next);
                    chars.next();
                } else {
                    break;
                }
            }
            if var_name.is_empty() {
                output.push('$');
            } else {
                output.push_str(&std::env::var(&var_name).unwrap_or_default());
            }
        } else {
            output.push(ch);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_interpolate_env_vars_brace() {
        unsafe {
            std::env::set_var("TEST_KEY", "secret123");
        }
        assert_eq!(
            interpolate_env_vars("Bearer ${TEST_KEY}"),
            "Bearer secret123"
        );
    }

    #[test]
    fn test_interpolate_env_vars_plain() {
        unsafe {
            std::env::set_var("API_HOST", "localhost");
        }
        assert_eq!(
            interpolate_env_vars("http://$API_HOST:11434"),
            "http://localhost:11434"
        );
    }

    #[test]
    fn test_interpolate_missing_var() {
        unsafe {
            std::env::remove_var("DEFINITELY_NOT_SET_VAR_42");
        }
        assert_eq!(
            interpolate_env_vars("key=${DEFINITELY_NOT_SET_VAR_42}"),
            "key="
        );
    }
    #[test]
    fn roles_resolve_and_validate() {
        let mut c = EmbeddingConfig {
            model: "decision".into(),
            ..Default::default()
        };
        assert_eq!(c.alias_for("query"), "decision");
        assert!(c.validate_roles().is_ok());

        c.roles = Some(
            [
                ("document".to_string(), "research".to_string()),
                ("query".to_string(), "research".to_string()),
                ("route".to_string(), "decision".to_string()),
            ]
            .into(),
        );
        assert!(c.validate_roles().is_ok());
        assert_eq!(c.alias_for("route"), "decision");
        assert_eq!(c.alias_for("document"), "research");

        // query/document must share a space
        c.roles
            .as_mut()
            .unwrap()
            .insert("query".into(), "decision".into());
        assert!(c.validate_roles().unwrap_err().contains("must match"));

        // unknown role
        c.roles = Some([("bogus".to_string(), "x".to_string())].into());
        assert!(c.validate_roles().unwrap_err().contains("unknown"));
    }

    #[test]
    fn query_instruction_is_query_only() {
        let mut c = EmbeddingConfig {
            model: "decision".into(),
            ..Default::default()
        };
        assert_eq!(c.query_text("hello"), "hello");
        c.query_instruction = Some("Instruct: retrieve\nQuery: ".into());
        assert_eq!(c.query_text("hello"), "Instruct: retrieve\nQuery: hello");
        // documents are embedded through the plain text path, never query_text
    }
}
