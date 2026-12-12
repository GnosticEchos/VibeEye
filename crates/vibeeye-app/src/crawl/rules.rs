//! URL exclusion rules.
//!
//! Patterns are plain strings with an optional kind prefix, so the same value
//! works on the CLI, in `crawl.toml`, and (later) in persisted rule sets:
//!
//! | Form       | Matched against | Semantics |
//! |------------|-----------------|-----------|
//! | `foo`      | path + query    | literal substring |
//! | `glob:foo` | path + query    | globset full match (`*` stops at `/`, `**` crosses) |
//! | `re:foo`   | path + query    | regex search (anchor with `^` / `$` yourself) |
//! | `host:foo` | host            | exact host, or any subdomain of it |
//!
//! A bare pattern containing a colon (`?a=b:c`, `https://…`) stays literal —
//! the prefix only applies when the text before the first colon is exactly
//! `glob`, `re`/`regex`, or `host`.
//!
//! Non-host rules only ever see **path + query**, never the scheme or host, so
//! a full-URL pattern such as `https://cdn.example.com/` can never match — use
//! `host:cdn.example.com` for host-level exclusions.
//!
//! Matching is queue-time and pre-fetch: an excluded URL costs no request.

use globset::{Glob, GlobMatcher};
use regex::Regex;
use url::Url;

/// Which matcher a pattern compiles to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RuleKind {
    Literal,
    Glob,
    Regex,
    Host,
}

#[derive(Debug, Clone)]
enum Matcher {
    Substring(String),
    Glob(GlobMatcher),
    Regex(Regex),
    Host(String),
}

#[derive(Debug, Clone)]
struct Rule {
    /// The pattern as written, echoed in logs and skip reasons.
    source: String,
    matcher: Matcher,
}

impl Rule {
    fn matches(&self, target: &str, host: &str) -> bool {
        match &self.matcher {
            Matcher::Substring(s) => target.contains(s.as_str()),
            Matcher::Glob(g) => g.is_match(target),
            Matcher::Regex(r) => r.is_match(target),
            // Dot-boundary suffix so `host:tauri.app` covers v2.tauri.app but
            // never eviltauri.app or tauri.app.evil.com.
            Matcher::Host(h) => host == h || host.ends_with(&format!(".{h}")),
        }
    }
}

/// Compiled exclusion rules. `Default` (and an empty pattern list) excludes
/// nothing and short-circuits matching entirely.
#[derive(Debug, Clone, Default)]
pub struct UrlRules {
    rules: Vec<Rule>,
}

impl UrlRules {
    /// Compile patterns, de-duplicating identical sources.
    ///
    /// Returns `Err` with the offending pattern on empty input or a bad
    /// glob/regex so a crawl fails fast instead of silently over- or
    /// under-filtering.
    pub fn new<I, S>(patterns: I) -> Result<Self, String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut rules: Vec<Rule> = Vec::new();
        for pattern in patterns {
            let pattern = pattern.as_ref().trim();
            if pattern.is_empty() {
                return Err("empty exclusion pattern".to_string());
            }
            if rules.iter().any(|r| r.source == pattern) {
                continue;
            }
            rules.push(compile(pattern)?);
        }
        Ok(Self { rules })
    }

    /// True when no rules are configured (matching becomes a no-op).
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Number of compiled rules.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// The pattern that excludes `url`, or `None` when it may be crawled.
    ///
    /// Unparseable URLs are never excluded (fail open — other gates decide).
    pub fn exclusion(&self, url: &str) -> Option<&str> {
        if self.rules.is_empty() {
            return None;
        }
        let parsed = Url::parse(url).ok()?;
        let host = parsed.host_str()?.to_ascii_lowercase();
        let target = match parsed.query() {
            Some(query) => format!("{}?{}", parsed.path(), query),
            None => parsed.path().to_string(),
        };
        self.rules
            .iter()
            .find(|rule| rule.matches(&target, &host))
            .map(|rule| rule.source.as_str())
    }

    /// The configured patterns, for logging and reporting.
    pub fn patterns(&self) -> impl Iterator<Item = &str> {
        self.rules.iter().map(|r| r.source.as_str())
    }
}

/// Split a pattern into its kind and body. Unknown prefixes stay literal.
fn split_kind(pattern: &str) -> (RuleKind, &str) {
    if let Some((head, body)) = pattern.split_once(':') {
        match head.to_ascii_lowercase().as_str() {
            "glob" => return (RuleKind::Glob, body),
            "re" | "regex" => return (RuleKind::Regex, body),
            "host" => return (RuleKind::Host, body),
            _ => {}
        }
    }
    (RuleKind::Literal, pattern)
}

fn compile(pattern: &str) -> Result<Rule, String> {
    let (kind, body) = split_kind(pattern);
    if body.is_empty() {
        return Err(format!("exclusion pattern '{pattern}' has no value"));
    }
    let matcher = match kind {
        RuleKind::Literal => Matcher::Substring(body.to_string()),
        RuleKind::Glob => Matcher::Glob(
            Glob::new(body)
                .map_err(|e| format!("invalid glob in '{pattern}': {e}"))?
                .compile_matcher(),
        ),
        RuleKind::Regex => Matcher::Regex(
            Regex::new(body).map_err(|e| format!("invalid regex in '{pattern}': {e}"))?,
        ),
        RuleKind::Host => Matcher::Host(body.trim_start_matches('.').to_ascii_lowercase()),
    };
    Ok(Rule {
        source: pattern.to_string(),
        matcher,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(patterns: &[&str]) -> UrlRules {
        UrlRules::new(patterns).expect("patterns compile")
    }

    #[test]
    fn empty_rules_exclude_nothing() {
        let r = UrlRules::default();
        assert!(r.is_empty());
        assert_eq!(r.exclusion("https://tauri.app/release/x"), None);
        assert!(UrlRules::new(Vec::<String>::new()).unwrap().is_empty());
    }

    #[test]
    fn literal_matches_path_and_query_only() {
        let r = rules(&["/release/"]);
        assert_eq!(
            r.exclusion("https://tauri.app/release/log/v2.2.2/"),
            Some("/release/")
        );
        assert_eq!(r.exclusion("https://tauri.app/docs/start/"), None);
        // Query strings are part of the target (pagination traps).
        assert_eq!(r.exclusion("https://x.dev/list?page=2"), None);
        let q = rules(&["page="]);
        assert_eq!(q.exclusion("https://x.dev/list?page=2"), Some("page="));
        // A host containing the literal is not a path match.
        assert_eq!(r.exclusion("https://release.example.com/docs"), None);
    }

    #[test]
    fn glob_is_a_full_path_match() {
        let r = rules(&["glob:/release/**"]);
        assert!(r.exclusion("https://tauri.app/release/x").is_some());
        assert!(r.exclusion("https://tauri.app/release/x/y").is_some());
        // Anchored: not a nested path, not the bare segment.
        assert_eq!(r.exclusion("https://tauri.app/foo/release/x"), None);
        assert_eq!(r.exclusion("https://tauri.app/release"), None);
        // `**/` prefix matches at any depth.
        let deep = rules(&["glob:**/release/**"]);
        assert!(deep.exclusion("https://tauri.app/foo/release/x").is_some());
    }

    #[test]
    fn regex_searches_the_path() {
        let r = rules(&["re:^/v[0-9]+\\.[0-9]+/"]);
        assert!(r.exclusion("https://x.dev/v1.2/api").is_some());
        assert_eq!(r.exclusion("https://x.dev/v1/api"), None);
        // Unanchored by default.
        let loose = rules(&["re:changelog"]);
        assert!(loose.exclusion("https://x.dev/docs/changelog").is_some());
    }

    #[test]
    fn host_rule_covers_subdomains_but_not_lookalikes() {
        let r = rules(&["host:tauri.app"]);
        assert!(r.exclusion("https://tauri.app/x").is_some());
        assert!(r.exclusion("https://v2.tauri.app/x").is_some());
        assert_eq!(r.exclusion("https://eviltauri.app/x"), None);
        assert_eq!(r.exclusion("https://tauri.app.evil.com/x"), None);
        // Host rules never match on the path.
        assert_eq!(r.exclusion("https://other.dev/tauri.app/x"), None);
    }

    #[test]
    fn unknown_prefixes_stay_literal() {
        // A colon alone does not select a kind: `?a=b:c` is a literal query
        // pattern, not a rule with an unknown scheme.
        let r = rules(&["?a=b:c"]);
        assert_eq!(r.exclusion("https://site.dev/x?a=b:c"), Some("?a=b:c"));
        assert_eq!(r.exclusion("https://site.dev/docs"), None);
        // Bare literals only ever see path+query, so a full-URL pattern can
        // never match — host-level exclusions must use `host:`.
        let url_literal = rules(&["https://cdn.example.com/"]);
        assert_eq!(
            url_literal.exclusion("https://cdn.example.com/asset.js"),
            None
        );
        assert!(
            rules(&["host:cdn.example.com"])
                .exclusion("https://cdn.example.com/asset.js")
                .is_some()
        );
        // Prefixes are case-insensitive.
        assert!(
            rules(&["GLOB:/docs/**"])
                .exclusion("https://x.dev/docs/a")
                .is_some()
        );
    }

    #[test]
    fn invalid_patterns_fail_fast() {
        assert!(UrlRules::new([""]).is_err());
        assert!(UrlRules::new(["glob:"]).is_err());
        let err = UrlRules::new(["re:[unclosed"]).unwrap_err();
        assert!(err.contains("re:[unclosed"), "{err}");
        let err = UrlRules::new(["glob:/[a-"]).unwrap_err();
        assert!(err.contains("invalid glob"), "{err}");
    }

    #[test]
    fn duplicates_compile_once_and_unparseable_urls_fail_open() {
        let r = rules(&["/release/", "/release/", " /docs/ "]);
        assert_eq!(r.len(), 2);
        assert_eq!(
            r.patterns().collect::<Vec<_>>(),
            vec!["/release/", "/docs/"]
        );
        assert_eq!(r.exclusion("not a url"), None);
        // Whitespace is trimmed before compiling.
        assert!(r.exclusion("https://x.dev/docs/a").is_some());
    }
}
