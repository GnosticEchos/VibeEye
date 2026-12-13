//! Section-complete context expansion for search hits (split from search.rs).
//!
//! Agents reading a hit get its whole heading section — not a fragment they
//! must guess the remainder of. Reads are bounded: a light skeleton
//! (index + heading path) per page, then ONE batched direct-key fetch for
//! just the selected window texts.

use anyhow::Result;
use surrealdb::types::SurrealValue;

use crate::db::DbClient;

impl DbClient {
    /// Build section-complete context windows for the top hits.
    ///
    /// The hit's heading path identifies its enclosing section; all sibling
    /// chunks under that heading are included, so an agent reading
    /// `expanded_text` gets the whole procedure/section instead of a fragment
    /// it must guess the rest of.
    ///
    /// Fallbacks (bounded, never unbounded text reads):
    /// - empty heading path → ±1 chunk window
    /// - section larger than MAX_SECTION_CHUNKS → ±2 chunk window
    /// - total expansion capped at MAX_EXPANSION_CHARS
    #[allow(clippy::mutable_key_type)]
    pub(super) async fn expand_chunks(
        &self,
        keys: &[(Option<surrealdb::types::RecordId>, i32)],
    ) -> Result<std::collections::HashMap<(surrealdb::types::RecordId, i32), String>> {
        /// Sections up to this many chunks are expanded whole (~8k tokens).
        const MAX_SECTION_CHUNKS: i64 = 20;
        /// Hard cap per expanded window (chars).
        const MAX_EXPANSION_CHARS: usize = 24_000;

        let mut result = std::collections::HashMap::new();
        if keys.is_empty() {
            return Ok(result);
        }

        // Unique pages: one skeleton range read each (no chunk_text — huge
        // pages stay cheap; text is fetched only for selected windows).
        let mut pages: Vec<&surrealdb::types::RecordId> = Vec::new();
        for (pid, _) in keys {
            if let Some(pid) = pid
                && !pages.contains(&pid)
            {
                pages.push(pid);
            }
        }

        // page_id -> ordered (chunk_index, heading_path) skeleton.
        type Skeleton = (i64, Vec<String>);
        // RecordId keys are never mutated (same precedent as queries.rs).
        #[allow(clippy::mutable_key_type)]
        let mut by_page: std::collections::HashMap<
            surrealdb::types::RecordId,
            Vec<Skeleton>,
        > = std::collections::HashMap::new();
        for pid in pages {
            let mut resp = self
                .query(
                    "SELECT chunk_index, heading_path \
                     FROM chunk:[$pid, 0]..=[$pid, $max]",
                )
                .bind(("pid", pid.clone()))
                .bind(("max", i64::MAX))
                .await?;
            let raw: Vec<serde_json::Value> = resp.take(0)?;
            let mut rows: Vec<Skeleton> = raw
                .iter()
                .filter_map(|v| {
                    Some((
                        v["chunk_index"].as_i64()?,
                        serde_json::from_value(v["heading_path"].clone()).unwrap_or_default(),
                    ))
                })
                .collect();
            rows.sort_by_key(|(idx, _)| *idx);
            by_page.insert(pid.clone(), rows);
        }

        // Select each hit's window; collect the chunk IDs to fetch.
        // key position -> ordered window chunk indices.
        let mut windows: Vec<Vec<i64>> = Vec::with_capacity(keys.len());
        let mut wanted: Vec<surrealdb::types::RecordId> = Vec::new();
        for (pid, idx) in keys {
            let mut window: Vec<i64> = Vec::new();
            if let Some(pid) = pid
                && let Some(rows) = by_page.get(pid)
                && let Some(pos) = rows.iter().position(|(i, _)| *i == *idx as i64)
            {
                let hit_path = &rows[pos].1;

                // Contiguous run of chunks sharing the hit's exact heading path.
                let (lo, hi) = if hit_path.is_empty() {
                    (pos, pos)
                } else {
                    let mut lo = pos;
                    while lo > 0 && rows[lo - 1].1 == *hit_path {
                        lo -= 1;
                    }
                    let mut hi = pos;
                    while hi + 1 < rows.len() && rows[hi + 1].1 == *hit_path {
                        hi += 1;
                    }
                    (lo, hi)
                };

                // Whole section when bounded; ±1 heading-less; ±2 oversized.
                let span = (hi - lo + 1) as i64;
                let (start, end) = if hit_path.is_empty() {
                    (pos.saturating_sub(1), (pos + 1).min(rows.len() - 1))
                } else if span > MAX_SECTION_CHUNKS {
                    (pos.saturating_sub(2), (pos + 2).min(rows.len() - 1))
                } else {
                    (lo, hi)
                };
                for (chunk_idx, _) in &rows[start..=end] {
                    let cid = super::ids::chunk_id(pid, *chunk_idx);
                    if !wanted.contains(&cid) {
                        wanted.push(cid);
                    }
                    window.push(*chunk_idx);
                }
            }
            windows.push(window);
        }

        if wanted.is_empty() {
            return Ok(result);
        }

        // ONE bounded direct-key fetch for every selected window chunk.
        // Typed take keeps RecordIds native (no string-format comparisons).
        #[derive(SurrealValue)]
        #[surreal(crate = "surrealdb::types")]
        struct WindowChunk {
            page: surrealdb::types::RecordId,
            chunk_index: i64,
            chunk_text: String,
        }
        let mut resp = self
            .query("SELECT page, chunk_index, chunk_text FROM $ids")
            .bind(("ids", wanted))
            .await?;
        let raw: Vec<WindowChunk> = resp.take(0)?;
        // chunk_id -> text (native RecordId keys, never mutated).
        #[allow(clippy::mutable_key_type)]
        let mut texts: std::collections::HashMap<surrealdb::types::RecordId, String> =
            std::collections::HashMap::new();
        for row in raw {
            let cid = super::ids::chunk_id(&row.page, row.chunk_index);
            texts.insert(cid, row.chunk_text);
        }

        for ((pid, idx), window) in keys.iter().zip(&windows) {
            let Some(pid) = pid else {
                continue;
            };
            let mut text = String::new();
            for chunk_idx in window {
                let Some(chunk_text) = texts.get(&super::ids::chunk_id(pid, *chunk_idx)) else {
                    continue;
                };
                // Chunks overlap by design (embedding context). Joining them
                // raw duplicates the shared text — strip the overlap.
                let addition = overlap_trimmed(&text, chunk_text);
                if text.len() + addition.len() + 2 > MAX_EXPANSION_CHARS {
                    break;
                }
                if !text.is_empty() {
                    // Overlap stripped → continuous text, no break injected;
                    // otherwise a genuine chunk boundary gets a paragraph gap.
                    if addition.len() == chunk_text.len() {
                        text.push_str("\n\n");
                    }
                }
                text.push_str(addition);
            }
            if !text.is_empty() {
                result.insert((pid.clone(), *idx), text);
            }
        }
        Ok(result)
    }
}

/// The part of `next` that is not already a suffix of `acc`.
///
/// The chunker overlaps adjacent chunks so embeddings keep context; when
/// those chunks are concatenated for display the shared region must not be
/// repeated. Finds the longest suffix of `acc` that is a prefix of `next`
/// (char-boundary safe, bounded) and returns only the new remainder.
fn overlap_trimmed<'a>(acc: &str, next: &'a str) -> &'a str {
    /// Overlap is ~overlap_tokens (tens of tokens); 4 KiB covers any realistic
    /// shared region without unbounded scanning.
    const MAX_OVERLAP_BYTES: usize = 4096;
    let max = acc.len().min(next.len()).min(MAX_OVERLAP_BYTES);
    let mut k = max;
    while k > 0 {
        if acc.is_char_boundary(acc.len() - k)
            && next.is_char_boundary(k)
            && acc[acc.len() - k..] == next[..k]
        {
            return &next[k..];
        }
        k -= 1;
    }
    next
}

#[cfg(test)]
mod tests {
    use super::overlap_trimmed;

    #[test]
    fn overlap_is_stripped() {
        let acc = "fn main() {\n    let x = 1;\n    foo(x);";
        let next = "    foo(x);\n    bar(x);\n}";
        assert_eq!(overlap_trimmed(acc, next), "\n    bar(x);\n}");
    }

    #[test]
    fn no_overlap_returns_whole() {
        assert_eq!(overlap_trimmed("alpha", "beta"), "beta");
        assert_eq!(overlap_trimmed("", "beta"), "beta");
    }

    #[test]
    fn full_containment_returns_empty() {
        assert_eq!(overlap_trimmed("abc def", "def"), "");
    }

    #[test]
    fn multibyte_overlap_is_char_safe() {
        let acc = "text 🦀🦀";
        let next = "🦀🦀 more";
        assert_eq!(overlap_trimmed(acc, next), " more");
    }
}
