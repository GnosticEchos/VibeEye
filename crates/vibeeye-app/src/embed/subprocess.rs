//! Subprocess embedding provider: a supervised, long-lived child process
//! speaking JSONL over stdin/stdout (see `docs/SUBPROCESS_EMBEDDINGS.md`).
//!
//! One request is written, then one response is read, per child. The response
//! id must match; anything else kills and restarts the child. `std::process`
//! is not used: the whole path is tokio.

use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::config::embeddings::EmbeddingConfig;

/// Argv flags that would change the child's stdin/stdout framing.
const BANNED_ARGS: &[&str] = &["-f", "--file", "--format", "--binary"];

/// Healthy responses before the restart budget resets.
const HEALTHY_RESET: u32 = 16;

#[derive(Debug, Serialize)]
struct Request<'a> {
    id: u64,
    model: &'a str,
    texts: &'a [String],
}

#[derive(Debug, Deserialize)]
struct Response {
    id: u64,
    #[serde(default)]
    model: String,
    #[serde(default)]
    dim: usize,
    #[serde(default)]
    embeddings: Vec<Vec<f32>>,
    #[serde(default)]
    error: Option<String>,
}

struct ChildIo {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Drop for ChildIo {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

#[derive(Default)]
struct State {
    io: Option<ChildIo>,
    started: bool,
    failures: u32,
    healthy: u32,
}

/// Embeddings from a local subprocess (e.g. `embed-osmos`, `embed-vulkan`).
/// Cheap to clone: clones share the supervised child.
#[derive(Clone)]
pub struct SubprocessProvider {
    binary: String,
    args: Vec<String>,
    model: String,
    request_timeout: Duration,
    startup_timeout: Option<Duration>,
    max_restarts: u32,
    state: Arc<Mutex<State>>,
    next_id: Arc<AtomicU64>,
    current_id: Arc<AtomicU64>,
}

impl SubprocessProvider {
    pub fn new(config: &EmbeddingConfig) -> Result<Self> {
        let binary = config
            .binary()
            .context("provider \"subprocess\" requires `binary`")?
            .to_string();
        if config.protocol() != "jsonl" {
            bail!(
                "subprocess protocol '{}' is not supported yet (v1 is \"jsonl\")",
                config.protocol()
            );
        }
        for a in config.args() {
            let flag = a.split('=').next().unwrap_or(a);
            if BANNED_ARGS.contains(&flag) {
                bail!(
                    "subprocess `args` must not change stdin/stdout framing: {a} (banned: {BANNED_ARGS:?})"
                );
            }
        }
        Ok(Self {
            binary,
            args: config.args().to_vec(),
            model: config.model.clone(),
            request_timeout: config.request_timeout(),
            startup_timeout: config.startup_timeout(),
            max_restarts: config.max_restarts(),
            state: Arc::new(Mutex::new(State::default())),
            next_id: Arc::new(AtomicU64::new(1)),
            current_id: Arc::new(AtomicU64::new(0)),
        })
    }

    async fn spawn(&self) -> Result<ChildIo> {
        let mut cmd = Command::new(&self.binary);
        cmd.args(&self.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = cmd
            .spawn()
            .with_context(|| format!("spawn embedding child {}", self.binary))?;
        let stdin = child.stdin.take().context("child stdin")?;
        let stdout = child.stdout.take().context("child stdout")?;
        if let Some(stderr) = child.stderr.take() {
            let current = self.current_id.clone();
            tokio::spawn(async move {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::debug!(
                        request_id = current.load(Ordering::Relaxed),
                        "embed child: {line}"
                    );
                }
            });
        }
        Ok(ChildIo {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    /// Embeds a batch. Serialized per child: one write, one read.
    pub async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let mut st = self.state.lock().await;
        if st.io.is_none() {
            st.io = Some(self.spawn().await?);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.current_id.store(id, Ordering::Relaxed);
        let line = serde_json::to_string(&Request {
            id,
            model: &self.model,
            texts,
        })? + "\n";

        let started = st.started;
        let bounded = {
            let io = st.io.as_mut().expect("spawned above");
            let fut = async {
                io.stdin.write_all(line.as_bytes()).await?;
                io.stdin.flush().await?;
                let mut resp_line = String::new();
                let n = io.stdout.read_line(&mut resp_line).await?;
                if n == 0 {
                    bail!("embed child closed stdout");
                }
                let resp: Response = serde_json::from_str(resp_line.trim())
                    .with_context(|| format!("child response: {}", resp_line.trim()))?;
                Ok::<Response, anyhow::Error>(resp)
            };
            if !started {
                // The first request is the readiness proof: bound it by the
                // startup timeout, or the request timeout when unset.
                let d = self.startup_timeout.unwrap_or(self.request_timeout);
                tokio::time::timeout(d, fut).await
            } else {
                tokio::time::timeout(self.request_timeout, fut).await
            }
        };

        let resp = match bounded {
            Ok(Ok(resp)) => resp,
            Ok(Err(e)) => return self.fail(&mut st, e).await,
            Err(_) => {
                return self
                    .fail(&mut st, anyhow::anyhow!("embed child timed out"))
                    .await;
            }
        };

        if resp.id != id {
            return self
                .fail(
                    &mut st,
                    anyhow::anyhow!("response id {} != request id {id}", resp.id),
                )
                .await;
        }
        if let Some(e) = resp.error {
            // The child answered: it is healthy, the request is not.
            return Err(anyhow::anyhow!("embed child error: {e}"));
        }
        if resp.embeddings.len() != texts.len() {
            bail!(
                "child returned {} embeddings for {} texts",
                resp.embeddings.len(),
                texts.len()
            );
        }
        if resp.dim == 0 || resp.embeddings.iter().any(|v| v.len() != resp.dim) {
            bail!(
                "child embeddings do not match dim {} (widths {:?})",
                resp.dim,
                resp.embeddings.iter().map(Vec::len).collect::<Vec<_>>()
            );
        }
        let _ = resp.model;

        st.started = true;
        st.healthy += 1;
        if st.healthy >= HEALTHY_RESET {
            st.failures = 0;
            st.healthy = 0;
        }
        Ok(resp.embeddings)
    }

    async fn fail<T>(&self, st: &mut State, err: anyhow::Error) -> Result<T> {
        st.io = None; // Drop kills the child
        st.started = false;
        st.healthy = 0;
        st.failures += 1;
        if st.failures > self.max_restarts {
            bail!(
                "embed child failed ({err}); restart budget of {} exhausted",
                self.max_restarts
            );
        }
        Err(err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(args: &[&str]) -> EmbeddingConfig {
        EmbeddingConfig {
            provider: "subprocess".into(),
            binary: Some("sh".into()),
            args: Some(args.iter().map(|s| s.to_string()).collect()),
            model: "test".into(),
            context_window: 512,
            ..Default::default()
        }
    }

    const ECHO_ID: &str = r#"while IFS= read -r line; do id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p'); printf '{"id":%s,"model":"test","dim":2,"embeddings":[[1.0,2.0]]}\n' "$id"; done"#;

    #[tokio::test]
    async fn roundtrip_through_a_child() {
        let p = SubprocessProvider::new(&cfg(&["-c", ECHO_ID])).unwrap();
        let v = p.embed_batch(&["hello".to_string()]).await.unwrap();
        assert_eq!(v, vec![vec![1.0, 2.0]]);
        // second request reuses the child and keeps ids increasing
        let v = p.embed_batch(&["again".to_string()]).await.unwrap();
        assert_eq!(v, vec![vec![1.0, 2.0]]);
    }

    #[tokio::test]
    async fn out_of_order_response_is_rejected() {
        let script = r#"while IFS= read -r line; do printf '{"id":999,"dim":1,"embeddings":[[1.0]]}\n'; done"#;
        let p = SubprocessProvider::new(&cfg(&["-c", script])).unwrap();
        let err = p.embed_batch(&["x".to_string()]).await.unwrap_err();
        assert!(err.to_string().contains("response id 999"), "{err}");
    }

    #[tokio::test]
    async fn timeout_kills_the_child() {
        let mut c = cfg(&["-c", "sleep 30"]);
        c.request_timeout_ms = Some(100);
        let p = SubprocessProvider::new(&c).unwrap();
        let err = p.embed_batch(&["x".to_string()]).await.unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
    }

    #[test]
    fn framing_flags_are_refused() {
        for bad in ["--format", "-f", "--binary", "--file=x"] {
            let err = SubprocessProvider::new(&cfg(&[bad])).err().expect(bad);
            assert!(err.to_string().contains("framing"), "{bad}: {err}");
        }
    }

    #[test]
    fn binary_protocol_is_reserved() {
        let mut c = cfg(&[]);
        c.protocol = Some("binary".into());
        assert!(SubprocessProvider::new(&c).is_err());
    }
}
