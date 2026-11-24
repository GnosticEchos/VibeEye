//! Vector and hybrid (BM25 + vector) search over chunks.

#[cfg(feature = "embeddings")]
use anyhow::Result;

#[cfg(feature = "embeddings")]
use crate::db::DbClient;
#[cfg(feature = "embeddings")]
use crate::db::queries::PageHit;

/// Parse a SurrealDB datetime JSON value (RFC3339 string) into UTC.
#[cfg(feature = "embeddings")]
pub(super) fn parse_crawled_at(v: &serde_json::Value) -> Option<chrono::DateTime<chrono::Utc>> {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&chrono::Utc))
}

/// Reconstruct the native compound page ID from a row's group + URL.
///
/// NEVER `RecordId::parse_simple` on a serialized compound ID: it treats
/// `['group','url']` as a backtick STRING key — a different record than the
/// native array key, silently matching nothing.
#[cfg(feature = "embeddings")]
fn page_id_from_row(v: &serde_json::Value) -> Option<surrealdb::types::RecordId> {
    let group = v["page_group"].as_str()?;
    let url = v["page_url"].as_str()?;
    Some(crate::db::ids::page_id(group, url))
}

/// Strip markdown inline-link syntax from heading text for display.
///
/// mdBook/anchor headings arrive as `# [17. Embeddings](#17-embeddings)`;
/// agents want `# 17. Embeddings`. Presentation-only: stored heading_path is
/// unchanged, so section matching (which compares stored values) is unaffected.
#[cfg(feature = "embeddings")]
pub(super) fn clean_heading_path(path: Vec<String>) -> Vec<String> {
    path.into_iter().map(|h| strip_inline_links(&h)).collect()
}

#[cfg(feature = "embeddings")]
fn strip_inline_links(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '['
            && let Some(close) = chars[i + 1..].iter().position(|&c| c == ']')
        {
            let label_end = i + 1 + close;
            if chars.get(label_end + 1) == Some(&'(')
                && let Some(paren) = chars[label_end + 2..].iter().position(|&c| c == ')')
            {
                out.extend(&chars[i + 1..label_end]);
                i = label_end + 2 + paren + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

#[cfg(feature = "embeddings")]
impl DbClient {
    /// Vector similarity search over chunks using HNSW index.
    /// Uses SurrealDB 4.0's KNN operator for fast approximate nearest neighbor search.
    pub async fn knn_search(
        &self,
        group: Option<&str>,
        query_embedding: &[f32],
        limit: usize,
    ) -> Result<Vec<crate::db::models::VectorResult>> {
        let raw = self
            .vector_chunk_query(group, query_embedding, limit, None)
            .await?;

        let results: Vec<crate::db::models::VectorResult> = raw
            .into_iter()
            .filter_map(|v| serde_json::from_value::<crate::db::models::VectorResult>(v).ok())
            .map(|mut r| {
                r.heading_path = clean_heading_path(r.heading_path);
                r
            })
            .collect();

        Ok(results)
    }

    /// Hybrid search (cascade): BM25 pre-filter on pages, then KNN on their
    /// chunks. BM25 gating means vector recall cannot recover pages BM25
    /// missed — use `rrf_search` for independent retrieval + rank fusion.
    pub async fn hybrid_search(
        &self,
        group: Option<&str>,
        text_query: &str,
        query_embedding: &[f32],
        bm25_limit: usize,
        knn_limit: usize,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        tracing::info!(
            mode = "cascade",
            group,
            bm25_limit,
            knn_limit,
            "hybrid search"
        );
        let hits = self.bm25_candidates(group, text_query, bm25_limit).await?;
        tracing::debug!(candidates = hits.len(), "bm25 candidates");

        if hits.is_empty() {
            return Ok(Vec::new());
        }

        let bm25_scores: std::collections::HashMap<String, f64> =
            hits.iter().map(|h| (h.url.clone(), h.score)).collect();
        let page_ids: Vec<surrealdb::types::RecordId> = hits.iter().map(|h| h.id.clone()).collect();
        // Adaptive (7.3): small candidate pools rank exactly (no HNSW walk);
        // large pools use the index. Threshold from benchmarks, not guesses.
        const EXACT_RERANK_THRESHOLD: usize = 100;
        let raw = if page_ids.len() < EXACT_RERANK_THRESHOLD {
            self.exact_cosine_chunks(group, query_embedding, Some(page_ids), knn_limit)
                .await?
        } else {
            self.vector_chunk_query(group, query_embedding, knn_limit, Some(page_ids))
                .await?
        };

        self.assemble_hybrid_results(raw, &bm25_scores).await
    }

    /// Hybrid search (RRF): independent BM25 and vector retrieval, fused by
    /// reciprocal rank over page IDs. Vector candidates are aggregated to
    /// pages (best chunk per page) before fusion so chunk-heavy pages cannot
    /// crowd the fused list.
    pub async fn rrf_search(
        &self,
        group: Option<&str>,
        text_query: &str,
        query_embedding: &[f32],
        bm25_limit: usize,
        knn_limit: usize,
        limit: usize,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        const RRF_K: f64 = 60.0;
        tracing::info!(
            mode = "rrf",
            group,
            bm25_limit,
            knn_limit,
            limit,
            "hybrid search"
        );

        // Independent path 1: BM25 page ranking.
        let bm25_hits = self.bm25_candidates(group, text_query, bm25_limit).await?;
        tracing::debug!(bm25_candidates = bm25_hits.len(), "bm25 path done");
        let bm25_scores: std::collections::HashMap<String, f64> =
            bm25_hits.iter().map(|h| (h.url.clone(), h.score)).collect();

        // Independent path 2: vector chunks over the whole group, aggregated
        // to one best chunk per page.
        let vec_raw = self
            .vector_chunk_query(
                group,
                query_embedding,
                knn_limit.max(bm25_limit).max(20),
                None,
            )
            .await?;
        let mut best_per_page: std::collections::HashMap<String, (f64, serde_json::Value)> =
            std::collections::HashMap::new();
        for v in &vec_raw {
            let Some(url) = v["page_url"].as_str() else {
                continue;
            };
            let dist = v["vector_distance"].as_f64().unwrap_or(f64::MAX);
            match best_per_page.get(url) {
                Some((d, _)) if *d <= dist => {}
                _ => {
                    best_per_page.insert(url.to_string(), (dist, v.clone()));
                }
            }
        }
        tracing::debug!(vector_pages = best_per_page.len(), "vector path done");
        let mut vec_ranked: Vec<(&String, f64)> = best_per_page
            .iter()
            .map(|(url, (d, _))| (url, *d))
            .collect();
        vec_ranked.sort_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal));

        // RRF fusion over page URLs (stable across ID string formats).
        let mut fused: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
        for (rank, hit) in bm25_hits.iter().enumerate() {
            *fused.entry(hit.url.clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
        for (rank, (url, _)) in vec_ranked.iter().enumerate() {
            *fused.entry((*url).clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        }
        let bm25_by_url: std::collections::HashMap<String, &PageHit> =
            bm25_hits.iter().map(|h| (h.url.clone(), h)).collect();
        let mut ranked: Vec<(String, f64)> = fused.into_iter().collect();
        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        ranked.truncate(limit);

        // Hydrate: best vector chunk when available; otherwise the page's
        // first chunk (BM25-only hits).
        let mut results = Vec::new();
        let mut expand_keys: Vec<(String, i32, surrealdb::types::RecordId)> = Vec::new();
        for (url, _rrf) in ranked {
            let (url, title, chunk_text, heading_path, chunk_index, vdist, page_id, crawled_at) =
                if let Some((dist, v)) = best_per_page.get(&url) {
                    let Some(pid) = page_id_from_row(v) else {
                        continue;
                    };
                    (
                        v["page_url"].as_str().unwrap_or("").to_string(),
                        v["page_title"].as_str().map(|t| t.to_string()),
                        v["chunk_text"].as_str().unwrap_or("").to_string(),
                        clean_heading_path(
                            serde_json::from_value(v["heading_path"].clone()).unwrap_or_default(),
                        ),
                        v["chunk_index"].as_i64().unwrap_or(0) as i32,
                        Some(*dist),
                        pid,
                        parse_crawled_at(&v["crawled_at"]),
                    )
                } else if let Some(hit) = bm25_by_url.get(&url) {
                    // BM25-only page: hydrate its first chunk by direct key.
                    let (first, headings, crawled) =
                        self.first_chunk_text(&hit.id).await.unwrap_or_default();
                    (
                        hit.url.clone(),
                        hit.title.clone(),
                        first,
                        clean_heading_path(headings),
                        0,
                        None,
                        hit.id.clone(),
                        crawled,
                    )
                } else {
                    continue;
                };
            expand_keys.push((url.clone(), chunk_index, page_id));
            results.push(crate::db::models::HybridResult {
                page_url: url.clone(),
                page_title: title,
                chunk_text,
                heading_path,
                chunk_index,
                bm25_score: bm25_scores.get(&url).copied(),
                vector_distance: vdist,
                expanded_text: String::new(),
                crawled_at,
            });
        }
        tracing::debug!(fused = results.len(), "rrf fusion done");
        self.apply_expansions(results, &expand_keys).await
    }

    /// First chunk (text + heading path) of a page and the page's crawl
    /// freshness — direct key fetches of chunk:[page_id, 0] and the page.
    async fn first_chunk_text(
        &self,
        page_id: &surrealdb::types::RecordId,
    ) -> Result<(String, Vec<String>, Option<chrono::DateTime<chrono::Utc>>)> {
        let cid = super::ids::chunk_id(page_id, 0);
        let mut resp = self
            .query("SELECT chunk_text, heading_path FROM $id; SELECT crawled_at FROM ONLY $pid;")
            .bind(("id", cid))
            .bind(("pid", page_id.clone()))
            .await?;
        let raw: Vec<serde_json::Value> = resp.take(0)?;
        let page: Option<serde_json::Value> = resp.take(1)?;
        let crawled = page
            .as_ref()
            .and_then(|p| parse_crawled_at(&p["crawled_at"]));
        let Some(v) = raw.first() else {
            return Ok((String::new(), Vec::new(), crawled));
        };
        Ok((
            v["chunk_text"].as_str().unwrap_or_default().to_string(),
            serde_json::from_value(v["heading_path"].clone()).unwrap_or_default(),
            crawled,
        ))
    }

    async fn assemble_hybrid_results(
        &self,
        raw: Vec<serde_json::Value>,
        bm25_scores: &std::collections::HashMap<String, f64>,
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        let (results, keys) = Self::extract_hybrid_rows(&raw, bm25_scores);
        self.apply_expansions(results, &keys).await
    }

    fn extract_hybrid_rows(
        raw: &[serde_json::Value],
        bm25_scores: &std::collections::HashMap<String, f64>,
    ) -> (
        Vec<crate::db::models::HybridResult>,
        Vec<(String, i32, surrealdb::types::RecordId)>,
    ) {
        let mut results = Vec::new();
        let mut keys = Vec::new();
        for v in raw {
            let mut hr: crate::db::models::HybridResult = match serde_json::from_value(v.clone()) {
                Ok(r) => r,
                Err(_) => continue,
            };
            hr.heading_path = clean_heading_path(hr.heading_path);
            hr.bm25_score = bm25_scores.get(&hr.page_url).copied();
            hr.vector_distance = Some(hr.vector_distance.unwrap_or(0.0));
            if let Some(pid) = page_id_from_row(v) {
                keys.push((hr.page_url.clone(), hr.chunk_index, pid));
            }
            results.push(hr);
        }
        (results, keys)
    }

    async fn apply_expansions(
        &self,
        mut results: Vec<crate::db::models::HybridResult>,
        keys: &[(String, i32, surrealdb::types::RecordId)],
    ) -> Result<Vec<crate::db::models::HybridResult>> {
        if keys.is_empty() {
            return Ok(results);
        }
        let expanded = self.expand_chunks(keys).await?;
        for hr in results.iter_mut() {
            hr.expanded_text = expanded
                .get(&(hr.page_url.clone(), hr.chunk_index))
                .cloned()
                .unwrap_or_else(|| hr.chunk_text.clone());
        }
        Ok(results)
    }

    /// Build KNN SQL query using HNSW index.
    /// Uses SurrealDB 4.0's `<|K, EF|>` operator for approximate nearest neighbor search.
    fn knn_chunk_sql(
        limit: usize,
        ef: usize,
        alias: &str,
        additional_conditions: &[&str],
    ) -> String {
        let conditions = if additional_conditions.is_empty() {
            String::new()
        } else {
            format!(" AND {}", additional_conditions.join(" AND "))
        };
        format!(
            "SELECT page.url AS page_url, page.title AS page_title,
             page.`group` AS page_group, page.crawled_at AS crawled_at,
             chunk_text, heading_path, chunk_index,
             vector::distance::knn() AS {alias}
             FROM chunk WHERE embedding <|{limit}, {ef}|> $embedding{conditions}"
        )
    }

    /// Build and execute a KNN vector similarity query over chunks using HNSW index.
    /// If `page_ids` is Some, restricts to chunks from those pages. Page
    /// record IDs are carried end-to-end (never URLs as join keys).
    async fn vector_chunk_query(
        &self,
        group: Option<&str>,
        embedding: &[f32],
        limit: usize,
        page_ids: Option<Vec<surrealdb::types::RecordId>>,
    ) -> Result<Vec<serde_json::Value>> {
        // EF (search effort) - higher = more accurate but slower
        // 40 is a good default; 17 is fast but may miss results
        let ef = 40;

        let mut conditions = Vec::new();
        // page:[group, url] IDs already scope to the group; adding
        // `group = $group` forces a redundant group-index bitmap scan.
        if page_ids.is_some() {
            conditions.push("page IN $page_ids");
        } else if group.is_some() {
            conditions.push("`group` = $group");
        }

        let sql = Self::knn_chunk_sql(limit, ef, "vector_distance", &conditions);
        // Always carry the page record ID for ID-keyed assembly.
        let sql = sql.replace(
            "SELECT page.url AS page_url,",
            "SELECT page AS page_id, page.url AS page_url,",
        );

        let mut q = self.query(&sql).bind(("embedding", embedding.to_vec()));
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        if let Some(ids) = page_ids {
            q = q.bind(("page_ids", ids));
        }
        let mut response = q.await?;
        let raw: Vec<serde_json::Value> = response.take(0)?;
        Ok(raw)
    }

    /// Exact cosine distance over a bounded candidate set (no HNSW) — the
    /// adaptive alternative when the BM25 pool is small.
    async fn exact_cosine_chunks(
        &self,
        group: Option<&str>,
        embedding: &[f32],
        page_ids: Option<Vec<surrealdb::types::RecordId>>,
        limit: usize,
    ) -> Result<Vec<serde_json::Value>> {
        let mut conditions = Vec::new();
        if page_ids.is_some() {
            conditions.push("page IN $page_ids");
        } else if group.is_some() {
            conditions.push("`group` = $group");
        }
        let cond = if conditions.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", conditions.join(" AND "))
        };
        // Cosine computed in Rust: SurrealDB's vector::distance::cosine costs
        // ~1ms/row in ORDER BY (1s for ~770 candidate chunks); fetching the
        // bounded candidate set and ranking locally is ~10x faster.
        let sql = format!(
            "SELECT page AS page_id, page.url AS page_url, page.title AS page_title, \
             page.`group` AS page_group, page.crawled_at AS crawled_at, \
             chunk_text, heading_path, chunk_index, embedding \
             FROM chunk{cond}"
        );
        let mut q = self.query(&sql);
        if let Some(g) = group {
            q = q.bind(("group", g.to_string()));
        }
        if let Some(ids) = page_ids {
            q = q.bind(("page_ids", ids));
        }
        let mut response = q.await?;
        let mut raw: Vec<serde_json::Value> = response.take(0)?;

        let qnorm = f64::from(embedding.iter().map(|x| x * x).sum::<f32>().sqrt());
        for row in &mut raw {
            let dist = row["embedding"]
                .as_array()
                .map(|emb| {
                    let mut dot = 0f64;
                    let mut norm = 0f64;
                    for (i, v) in emb.iter().enumerate() {
                        let x = v.as_f64().unwrap_or(0.0);
                        let q = f64::from(embedding.get(i).copied().unwrap_or(0.0));
                        dot += x * q;
                        norm += x * x;
                    }
                    if norm == 0.0 || qnorm == 0.0 {
                        f64::MAX
                    } else {
                        1.0 - dot / (norm.sqrt() * qnorm)
                    }
                })
                .unwrap_or(f64::MAX);
            let obj = row.as_object_mut().expect("row object");
            obj.insert("vector_distance".to_string(), serde_json::json!(dist));
            obj.remove("embedding");
        }
        raw.sort_by(|a, b| {
            a["vector_distance"]
                .as_f64()
                .unwrap_or(f64::MAX)
                .partial_cmp(&b["vector_distance"].as_f64().unwrap_or(f64::MAX))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        raw.truncate(limit);
        Ok(raw)
    }
}
