//! Content extraction tool for VibeEye

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::discovery::TypedTool;
use vibeeye_core::ContentFormat;

/// Input for the extract tool
#[derive(Debug, Clone, Deserialize, Serialize, JsonSchema)]
pub struct ExtractInput {
    /// URL to extract content from
    pub url: String,
    /// Output format: markdown, html, or text
    #[serde(default = "default_format")]
    pub format: String,
}

fn default_format() -> String {
    "markdown".to_string()
}

/// Output from the extract tool
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ExtractOutput {
    /// Source URL
    pub url: String,
    /// Extracted content
    pub content: String,
    /// Format of extracted content
    pub format: String,
    /// Page title
    pub title: Option<String>,
}

/// Extract content from a page (Markdown, HTML, or plain text)
#[derive(Debug, Default)]
pub struct ExtractTool;

#[async_trait]
impl TypedTool for ExtractTool {
    type Input = ExtractInput;
    type Output = ExtractOutput;

    fn name() -> &'static str {
        "browser_extract"
    }

    fn description() -> &'static str {
        "Extract page content as Markdown, HTML, or plain text"
    }

    fn input_schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(ExtractInput)).unwrap()
    }

    fn output_schema() -> serde_json::Value {
        serde_json::to_value(schemars::schema_for!(ExtractOutput)).unwrap()
    }

    async fn execute(&self, input: Self::Input) -> Result<Self::Output> {
        let capture = crate::tools::common::navigate_and_capture(&input.url).await?;
        let format = parse_format(&input.format);

        // Text-family responses (Markdown/JSON/CSV/…) are complete documents:
        // return them verbatim with a truthful format label instead of
        // HTML-distilling them.
        let verbatim = capture.content_type.as_deref().is_some_and(|ct| {
            crate::tools::content_type::classify(Some(ct), &capture.html)
                == crate::tools::content_type::BodyKind::Verbatim
        });
        if verbatim {
            let label =
                crate::tools::content_type::verbatim_format(capture.content_type.as_deref());
            return Ok(ExtractOutput {
                url: capture.url,
                content: crate::extraction::extract_verbatim(&capture.html, format),
                format: if format == ContentFormat::Text {
                    "text".to_string()
                } else {
                    label.to_string()
                },
                title: capture.title,
            });
        }

        let content = crate::extraction::extract(&capture.html, format)?;

        Ok(ExtractOutput {
            url: capture.url,
            content,
            format: input.format,
            title: capture.title,
        })
    }
}

/// Parse format string to ContentFormat (unknown values fall back to Markdown).
fn parse_format(format: &str) -> ContentFormat {
    format.parse().unwrap_or(ContentFormat::Markdown)
}
