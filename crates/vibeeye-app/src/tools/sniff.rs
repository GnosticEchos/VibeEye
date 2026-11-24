//! Content sniffing via the system Magika CLI (Google's AI file-type detector).
//!
//! Used only when the HTTP Content-Type is absent or generic
//! (`application/octet-stream`) — specific headers are authoritative and
//! skip sniffing entirely. The CLI backend adds zero build dependencies
//! (no ONNX Runtime); the binary is detected once at runtime. Disable with
//! `VIBEYE_MAGIKA=off`.
//!
//! Cost: one process spawn per ambiguous response (~tens of ms) — rare on
//! well-configured sites, and far cheaper than a Servo render of garbage.

use std::process::Stdio;

use serde::Deserialize;
use tokio::io::AsyncWriteExt;

/// A Magika prediction for a response body.
#[derive(Debug, Clone)]
pub(crate) struct Sniffed {
    pub group: String,
    pub label: String,
    pub mime_type: String,
    pub score: f32,
}

#[derive(Deserialize)]
struct MagikaEntry {
    result: MagikaResult,
}

#[derive(Deserialize)]
struct MagikaResult {
    value: Option<MagikaValue>,
}

#[derive(Deserialize)]
struct MagikaValue {
    output: MagikaOutput,
    score: f32,
}

#[derive(Deserialize)]
struct MagikaOutput {
    group: String,
    label: String,
    mime_type: String,
}

/// Whether sniffing is enabled: binary present and not disabled by env.
/// Detected once per process.
pub(crate) fn enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ENABLED.get_or_init(|| {
        if std::env::var("VIBEYE_MAGIKA").is_ok_and(|v| v.eq_ignore_ascii_case("off")) {
            return false;
        }
        let found = std::process::Command::new("magika")
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if found {
            tracing::debug!("magika CLI detected; content sniffing enabled");
        }
        found
    })
}

/// Classify a response body with `magika --json -` (stdin). Returns None when
/// disabled, the binary fails, or the output is unparseable — callers fall
/// back to header-only routing.
pub(crate) async fn sniff(body: &[u8]) -> Option<Sniffed> {
    if !enabled() || body.is_empty() {
        return None;
    }
    let mut child = tokio::process::Command::new("magika")
        .args(["--json", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    child.stdin.as_mut()?.write_all(body).await.ok()?;
    drop(child.stdin.take());
    let output = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait_with_output())
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let entries: Vec<MagikaEntry> = serde_json::from_slice(&output.stdout).ok()?;
    let value = entries.into_iter().next()?.result.value?;
    Some(Sniffed {
        group: value.output.group,
        label: value.output.label,
        mime_type: value.output.mime_type,
        score: value.score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Requires the system magika CLI; skips silently when absent.
    #[tokio::test]
    async fn sniffs_markdown_and_binary() {
        if !enabled() {
            eprintln!("magika CLI not available; skipping");
            return;
        }
        let md = b"# Title\n\nSome real markdown content in a document.\n";
        let s = sniff(md).await.expect("markdown sniffed");
        assert_eq!(s.group, "text");
        assert_eq!(s.label, "markdown");
        assert!(s.score > 0.9, "score {}", s.score);

        // ELF header bytes: executable group, not content.
        let elf = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00";
        let s = sniff(elf).await.expect("elf sniffed");
        assert_ne!(s.group, "text");
        assert_ne!(s.group, "code");
    }
}
