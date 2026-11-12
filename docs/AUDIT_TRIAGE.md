# cargo audit triage

Baseline: 2026-11-12, `cargo audit` on workspace `Cargo.lock` (1,163 deps).
16 advisories, all **transitive** (none are direct dependencies). CI runs
`cargo audit` as a non-blocking job until these are resolved or explicitly accepted.

| Advisory | Crate | Via | Assessment |
|---|---|---|---|
| RUSTSEC-2026-0387 | crypto-bigint | rsa → sqlx/surrealdb chain | Timing variability; VibeEye performs no local crypto ops on secrets. Low reachability. Fix via upstream update. |
| RUSTSEC-2026-0258 | h2 | reqwest/surrealdb HTTP/2 | Unbounded empty DATA frames (DoS). VibeEye is an HTTP *client*; exposure requires a malicious server. Medium — upgrade hyper/h2 when patched release lands. |
| RUSTSEC-2026-0459 | libsqlite3-sys | sqlite backend (spider/surrealdb deps) | SQLite CVE; VibeEye does not query untrusted SQLite DBs. Low. |
| RUSTSEC-2026-0418 | libz-sys | compression chain | Build-script env leak; build-time only. Low. |
| RUSTSEC-2026-0185, -0338, -0339, -0340, -0342 | quinn-proto (×5) | QUIC via surrealdb/reqwest | VibeEye does not use QUIC endpoints (ws/http only). Low reachability; upgrade when surrealdb/reqwest bump quinn. |
| RUSTSEC-2023-0071 | rsa (×2) | RSA via surrealdb auth chain | Marvin timing attack; relevant only to RSA private-key ops. VibeEye holds no RSA keys. Low. |
| RUSTSEC-2026-0381 | webpki-roots | TLS roots | distrusted emSign intermediates bundled. Medium — affects TLS trust decisions; upgrade webpki-roots when available. |
| RUSTSEC-2026-0391 | zstd | compression | Cross-stream data leak on context reuse. VibeEye decompresses server responses; malicious server could receive leaked prior-stream data only if contexts are reused across trust boundaries — not our pattern. Low-medium. |
| RUSTSEC-2026-0398, -0403 | zstd-safe (×2) | compression | Memory-safety in seekable/legacy-frame decompression paths; not exercised by HTTP content-encoding. Low. |

## Policy

- CI audit job is `continue-on-error: true` until this list is empty or each entry
  is explicitly accepted here.
- Re-triage after any dependency upgrade; remove entries as upstream fixes land.
- Prefer upgrading the direct parent (surrealdb, reqwest) over patching transitive
  crates individually.
