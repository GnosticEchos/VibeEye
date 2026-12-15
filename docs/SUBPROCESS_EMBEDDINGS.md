# Subprocess embeddings provider (contract)

Status: v1 contract. Companion to `embed/mod.rs` (`EmbeddingProvider`).

## Motivation

`osmos-embed` ships two binaries (`embed-osmos`, `embed-vulkan`) that expose a
zero-HTTP, long-lived `stdin`/`stdout` interface. VibeEye already has a
provider facade with HTTP and in-process fastembed backends. This adds a third
backend so VibeEye can use local GPU embeddings without an embedding server,
without Python, and without changing any call site.

## Configuration

Extend `[embeddings]` in `~/.config/vibe-eye/crawl.toml`:

```toml
[embeddings]
provider = "subprocess"        # aliases: "osmos", "embed"
binary = "embed-osmos"         # required; a path or a PATH lookup
model = "decision"             # alias sent in every request
args = [                       # extra argv, e.g. the model/tokenizer wiring
  "--tokenizer", "/home/me/Projects/models/qwen3-embedding-0.6b/tokenizer.json",
  "--model", "decision=/home/me/Projects/models/qwen3-embedding-0.6b/Qwen3-Embedding-0.6B-Q8_0.gguf",
]
# protocol = "jsonl"           # v1; "binary" reserved
context_window = 32768
dimensions = 1024              # optional; cross-checked against the response dim
chunk_size = 512
chunk_overlap = 50
embed_concurrency = 4
startup_timeout_ms = 10000      # default
request_timeout_ms = 60000      # default
max_restarts = 3               # default
```

Existing fields keep their meaning: `context_window`, `dimensions`,
`chunk_size`, `chunk_overlap`, `embed_concurrency`, `model`.
`endpoint`/`endpoints`/`api_key` are ignored for this provider.
The binary and its arguments are opaque to VibeEye: it never learns whether
the child is ROCm, Vulkan, or a test stub.

## Process lifecycle

- One child per `SubprocessProvider`, spawned lazily on the first embed (or
  eagerly at construction when `startup_timeout_ms > 0`).
- `stdin`/`stdout` are piped; the child's `stderr` is forwarded to VibeEye's
  tracing at `info` so engine diagnostics stay visible.
- Requests are serialized per child (`Mutex`). `embed_concurrency` continues to
  batch at the chunking layer above the provider.
- On child exit: in-flight request fails, then the child is restarted with
  exponential backoff, at most `max_restarts` times per provider lifetime.
- On `Drop`: close `stdin`, wait up to 1 s, then kill and reap.
- A request that exceeds `request_timeout_ms` kills and restarts the child.

## Wire format (v1 JSONL)

Request, one line on the child's `stdin`:

```json
{"id":1,"model":"decision","texts":["first chunk","second chunk"]}
```

Response, one line on `stdout`:

```json
{"id":1,"model":"decision","dim":1024,"embeddings":[[0.01,-0.02]]}
```

On failure the child answers with an error object rather than staying silent:

```json
{"id":1,"model":"decision","dim":0,"embeddings":[],"error":"..."}
```

Rules:

- `id` is monotonic per provider process; the response must echo it.
- UTF-8, one message per line, no embedded newlines (JSON escapes them).
- `embeddings.len()` must equal `texts.len()`, and every vector must have
  length `dim`.
- Unknown fields are ignored for forward compatibility.

## Dimension probing

`probe_dimension` uses the first response's `dim`. When `dimensions` is set in
config, a mismatch is an error rather than a silent truncation.

## Binary mode (reserved)

`protocol = "binary"` maps to `embed-core`'s length-prefixed frames
(`[u32 id][u8 model_id][u32 batch][...]`). Not in v1; the field exists so the
config does not change when it lands.

## Testing

- Unit: a stub child (small Rust/shell echo binary) for framing, restart,
  timeout, and malformed-response handling.
- Integration: the real `embed-osmos` / `embed-vulkan` with a Qwen3 GGUF,
  gated like the cosine test because it needs local models.

## Out of scope

- Running the binaries in an HTTP server mode.
- Cross-child model routing beyond the `model` alias field.
- Managing GGUF downloads or tokenizer artifacts.
