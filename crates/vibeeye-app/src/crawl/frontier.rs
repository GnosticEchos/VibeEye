//! Crawl frontier: queue construction, link discovery, robots and
//! per-host rate limiting (split from crawl/mod.rs).

use super::*;

/// Extract navigable links from a response body, choosing the extractor by
/// content type: Markdown link syntax for text-family bodies, HTML anchors
/// otherwise.
pub(super) fn extract_body_links(
    body: &str,
    base: &Url,
    content_type: Option<&str>,
) -> Vec<String> {
    if crate::tools::content_type::classify(content_type, body)
        == crate::tools::content_type::BodyKind::Verbatim
    {
        extract_markdown_links(body, base)
    } else {
        extract_links(body, base)
    }
}

pub(super) async fn build_queue(
    opts: &CrawlOptions,
    seed_url: &str,
) -> (VecDeque<(String, u32)>, HashSet<String>) {
    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();

    if opts.use_sitemap {
        // Fetch sitemap from the seed URL path (e.g., https://example.com/docs → https://example.com/docs/sitemap.xml)
        let base = Url::parse(&opts.url).ok();
        let mut cross_site = 0usize;
        let mut excluded = 0usize;
        let mut language_filtered = 0usize;
        for url in sitemap::fetch_sitemap(seed_url).await {
            // A sitemap is the site's own declaration of where its content
            // lives, so subdomains of the seed host are trusted branches
            // (tauri.app's index points at v2.tauri.app). Unrelated hosts are
            // still rejected under same_origin.
            if opts.same_origin && base.as_ref().is_some_and(|b| !is_same_site(&url, b)) {
                cross_site += 1;
                continue;
            }
            // Exclusions are queue-time and pre-fetch: an excluded sitemap
            // entry costs nothing beyond parsing it.
            if opts.url_rules.exclusion(&url).is_some() {
                excluded += 1;
                continue;
            }
            if opts.language_policy.path_rejection(&url).is_some() {
                language_filtered += 1;
                continue;
            }
            let normalized = normalize_url(&url);
            if !visited.contains(&normalized)
                && opts.max_pages.is_none_or(|max| visited.len() < max)
            {
                visited.insert(normalized.clone());
                queue.push_back((normalized, 0));
            }
        }
        if cross_site > 0 {
            tracing::info!(
                cross_site,
                "sitemap entries skipped: outside seed site (same_origin = true)"
            );
        }
        if excluded > 0 {
            tracing::info!(excluded, "sitemap entries skipped by exclusion rules");
        }
        if language_filtered > 0 {
            tracing::info!(
                language_filtered,
                "sitemap entries skipped by locale-path policy"
            );
        }
    }

    // Use curated seed URLs when provided, otherwise fall back to single url
    let seeds: Vec<String> = if opts.seed_urls.is_empty() {
        vec![opts.url.clone()]
    } else {
        opts.seed_urls.clone()
    };

    for url in &seeds {
        let seed = normalize_url(url);
        // Seeds are explicit user intent: never silently dropped, but warn so
        // an over-broad rule doesn't look like a broken crawl.
        if let Some(pattern) = opts.url_rules.exclusion(&seed) {
            tracing::warn!(
                %seed,
                pattern,
                "seed URL matches an exclusion rule; crawling it anyway"
            );
        }
        if !visited.contains(&seed) {
            visited.insert(seed.clone());
            queue.push_back((seed, 0));
        }
    }

    (queue, visited)
}

pub(super) async fn load_robots(opts: &CrawlOptions, origin: &str) -> robots::RobotsTxt {
    if opts.respect_robots {
        robots::RobotsTxt::fetch(origin).await
    } else {
        robots::RobotsTxt::default()
    }
}

/// Origin identity including non-default port: http://host[:port].
pub(crate) fn origin_key(url: &Url) -> String {
    let mut key = format!("{}://{}", url.scheme(), url.host_str().unwrap_or(""));
    if let Some(port) = url.port() {
        key.push_str(&format!(":{port}"));
    }
    key
}

pub(super) fn should_crawl_page(
    depth: u32,
    url: &str,
    robots: &robots::RobotsTxt,
    opts: &CrawlOptions,
) -> bool {
    if let Some(max_depth) = opts.max_depth
        && depth > max_depth
    {
        return false;
    }
    !robots_blocks(robots, url)
}

pub(super) fn robots_blocks(robots: &robots::RobotsTxt, url: &str) -> bool {
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let allowed = robots.is_allowed(parsed.path());
    if !allowed {
        tracing::debug!(%url, "blocked by robots.txt");
    }
    !allowed
}

pub(super) async fn apply_rate_limit(
    url: &str,
    opts: &CrawlOptions,
    host_last_request: &mut HashMap<String, Instant>,
) {
    let Ok(parsed) = Url::parse(url) else { return };
    let host = parsed.host_str().unwrap_or("").to_string();
    let min_interval = Duration::from_secs_f64(1.0 / opts.requests_per_second.max(0.01));
    if let Some(last) = host_last_request.get(&host) {
        let elapsed = last.elapsed();
        if elapsed < min_interval {
            tokio::time::sleep(min_interval - elapsed).await;
        }
    }
    host_last_request.insert(host, Instant::now());
}

#[cfg(test)]
pub(super) fn enqueue_discovered(
    html: &str,
    depth: u32,
    base_url: &Url,
    opts: &CrawlOptions,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, u32)>,
) {
    if let Some(max_depth) = opts.max_depth
        && depth >= max_depth
    {
        return;
    }
    let links = extract_links(html, base_url);
    enqueue_discovered_links(&links, depth, base_url, opts, visited, queue);
}

/// Metrics for understanding link discovery behavior.
#[derive(Debug, Default)]
pub(super) struct LinkDiscoveryMetrics {
    total_links: usize,
    same_origin_filtered: usize,
    rules_filtered: usize,
    language_filtered: usize,
    already_visited: usize,
    max_discovered_limited: usize,
    enqueued: usize,
}

impl LinkDiscoveryMetrics {
    fn log(&self, url: &str) {
        if self.total_links == 0 {
            return;
        }
        debug!(
            url,
            total = self.total_links,
            same_origin_filtered = self.same_origin_filtered,
            rules_filtered = self.rules_filtered,
            language_filtered = self.language_filtered,
            already_visited = self.already_visited,
            max_limited = self.max_discovered_limited,
            enqueued = self.enqueued,
            "link discovery metrics"
        );
    }
}

pub(super) fn enqueue_discovered_links(
    links: &[String],
    depth: u32,
    base_url: &Url,
    opts: &CrawlOptions,
    visited: &mut HashSet<String>,
    queue: &mut VecDeque<(String, u32)>,
) {
    if let Some(max_depth) = opts.max_depth
        && depth >= max_depth
    {
        return;
    }

    let mut metrics = LinkDiscoveryMetrics {
        total_links: links.len(),
        ..Default::default()
    };

    for link in links {
        if opts.same_origin && !is_same_origin(link, base_url) {
            metrics.same_origin_filtered += 1;
            continue;
        }
        let normalized = normalize_url(link);
        // Exclusion rules are evaluated before the visited/cap checks so an
        // excluded URL is never fetched, rendered, or counted as discovered.
        if opts.url_rules.exclusion(&normalized).is_some() {
            metrics.rules_filtered += 1;
            continue;
        }
        if opts.language_policy.path_rejection(&normalized).is_some() {
            metrics.language_filtered += 1;
            continue;
        }
        let can_enqueue = !visited.contains(&normalized)
            && opts
                .max_discovered_urls
                .is_none_or(|max| visited.len() < max);

        if !can_enqueue {
            if visited.contains(&normalized) {
                metrics.already_visited += 1;
            } else {
                metrics.max_discovered_limited += 1;
            }
            continue;
        }

        visited.insert(normalized.clone());
        queue.push_back((normalized, depth + 1));
        metrics.enqueued += 1;
    }

    metrics.log(base_url.as_str());
}
