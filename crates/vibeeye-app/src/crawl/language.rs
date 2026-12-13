//! Crawl-time language policy: which languages may enter the corpus.
//!
//! Localized sites publish the same content under many locale prefixes
//! (`/ja/`, `/es/`, `/zh-cn/` …). Without a filter every locale becomes its own
//! page set, so the corpus grows ~N× and BM25/vector ranking competes with
//! near-duplicate translations.
//!
//! Signals, in authority order:
//! 1. `Content-Language` response header (RFC 9110).
//! 2. `<html lang="…">` in the body.
//! 3. No signal → the page is treated as `default_language`.
//!
//! Matching is on the **base language** (`en-US` → `en`, `zh-Hans` → `zh`), so
//! `allowed_languages = "en"` keeps every English variant. Region-specific
//! whitelists are intentionally not distinguished (`zh-cn` also allows `zh-tw`).
//!
//! Pages with no language signal are only rejected when `default_language` is
//! itself outside `allowed_languages`; that incoherent combination is warned
//! about at construction so a crawl cannot silently drop every page.

use std::collections::BTreeSet;

use crate::language_codes::is_locale_segment;
use url::Url;

/// Country codes people reach for that are not ISO 639-1 language codes.
/// Only unambiguous ones are mapped — `uk` stays Ukrainian per ISO 639-1.
const ALIASES: &[(&str, &str)] = &[
    ("cn", "zh"),
    ("tw", "zh"),
    ("hk", "zh"),
    ("dk", "da"),
    ("jp", "ja"),
    ("kr", "ko"),
    ("br", "pt"),
    ("gr", "el"),
    ("il", "he"),
    ("us", "en"),
    ("gb", "en"),
];

/// Normalize a tag to its base language: `en-US` → `en`, `CN` → `zh`.
/// Returns `None` for wildcard/unparseable tags (`*`, `x-default`, `english`).
pub(crate) fn base_language(tag: &str) -> Option<String> {
    let tag = tag.trim().to_ascii_lowercase().replace('_', "-");
    let base = tag.split('-').next().unwrap_or("");
    if !(2..=3).contains(&base.len()) || !base.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(
        ALIASES
            .iter()
            .find(|(alias, _)| *alias == base)
            .map_or_else(|| base.to_string(), |(_, lang)| (*lang).to_string()),
    )
}

/// First language of a `Content-Language` header (`en, fr;q=0.8` → `en`).
fn content_language(header: &str) -> Option<String> {
    header
        .split(',')
        .next()
        .map(|first| first.split(';').next().unwrap_or("").trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Value of an attribute inside a start tag's byte range. Requires a
/// whitespace boundary before the name so `xml:lang` / `data-lang` do not
/// match, and reads quoted or bare values.
fn attr_value(tag: &[u8], name: &[u8]) -> Option<String> {
    let mut i = 0;
    while i + name.len() <= tag.len() {
        let at_boundary = i == 0 || tag[i - 1].is_ascii_whitespace();
        if at_boundary && tag[i..i + name.len()].eq_ignore_ascii_case(name) {
            let mut j = i + name.len();
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= tag.len() || tag[j] != b'=' {
                return None;
            }
            j += 1;
            while j < tag.len() && tag[j].is_ascii_whitespace() {
                j += 1;
            }
            if j >= tag.len() {
                return None;
            }
            let value = if tag[j] == b'"' || tag[j] == b'\'' {
                let quote = tag[j];
                let start = j + 1;
                let end = tag[start..]
                    .iter()
                    .position(|&b| b == quote)
                    .map_or(tag.len(), |p| start + p);
                &tag[start..end]
            } else {
                let end = tag[j..]
                    .iter()
                    .position(|b| b.is_ascii_whitespace() || *b == b'/')
                    .map_or(tag.len(), |p| j + p);
                &tag[j..end]
            };
            return (!value.is_empty()).then(|| String::from_utf8_lossy(value).into_owned());
        }
        i += 1;
    }
    None
}

/// `lang` attribute of the document's `<html>` tag. Scans only the first
/// 8 KiB — the tag is always at the top, and a full DOM parse per probed page
/// would be wasteful.
fn html_lang(html: &str) -> Option<String> {
    let bytes = html.as_bytes();
    let limit = bytes.len().min(8192);
    let mut i = 0;
    while i + 5 <= limit {
        if bytes[i] == b'<' && bytes[i + 1..i + 5].eq_ignore_ascii_case(b"html") {
            let after = bytes.get(i + 5).copied();
            if matches!(after, Some(b'>' | b'/' | b' ' | b'\t' | b'\n' | b'\r')) {
                let end = bytes[i..limit]
                    .iter()
                    .position(|&b| b == b'>')
                    .map_or(limit, |p| i + p);
                return attr_value(&bytes[i + 5..end], b"lang");
            }
        }
        i += 1;
    }
    None
}

/// Resolved language policy for one crawl. `Default` (and `new(None, None)`)
/// is disabled: every page passes and no detection work happens.
#[derive(Debug, Clone, Default)]
pub struct LanguagePolicy {
    default_language: String,
    /// `None` = "all": filtering disabled.
    allowed: Option<BTreeSet<String>>,
}

impl LanguagePolicy {
    /// Build from config values. `allowed_languages` accepts `"all"`, an empty
    /// string, or a comma-delimited list (`"en, es, dk, cn, fr"`).
    pub fn new(default_language: Option<&str>, allowed_languages: Option<&str>) -> Self {
        let default_language = default_language
            .and_then(base_language)
            .unwrap_or_else(|| "en".to_string());

        let Some(spec) = allowed_languages.map(str::trim).filter(|s| !s.is_empty()) else {
            return Self::default();
        };
        if spec.eq_ignore_ascii_case("all") {
            return Self::default();
        }

        let mut allowed = BTreeSet::new();
        for token in spec.split(',').map(str::trim).filter(|t| !t.is_empty()) {
            match base_language(token) {
                Some(lang) => {
                    allowed.insert(lang);
                }
                None => {
                    tracing::warn!(token, "allowed_languages: unparseable language tag ignored")
                }
            }
        }
        if allowed.is_empty() {
            tracing::warn!(spec, "allowed_languages: no valid tags; filtering disabled");
            return Self::default();
        }
        if !allowed.contains(&default_language) {
            tracing::warn!(
                default_language = %default_language,
                allowed = %spec,
                "default_language is outside allowed_languages: pages that declare no \
                 language will be skipped"
            );
        }
        Self {
            default_language,
            allowed: Some(allowed),
        }
    }

    /// True when a language filter is active.
    pub fn is_enabled(&self) -> bool {
        self.allowed.is_some()
    }

    pub fn path_rejection(&self, url: &str) -> Option<String> {
        let allowed = self.allowed.as_ref()?;
        let parsed = Url::parse(url).ok()?;
        let locale = parsed.path_segments().and_then(|segments| {
            segments
                .filter(|segment| !segment.is_empty())
                .take(3)
                .find_map(|segment| {
                    let lower = segment.to_ascii_lowercase();
                    is_locale_segment(&lower).then_some(lower)
                })
        })?;
        let language = base_language(&locale)?;
        if allowed.contains(&language) {
            return None;
        }
        Some(format!(
            "language policy: path locale '{locale}' outside allowed set ({})",
            allowed.iter().cloned().collect::<Vec<_>>().join(", ")
        ))
    }

    /// `Some(reason)` when the page must be skipped, `None` when it may be
    /// stored. `header` is the `Content-Language` value, `body` the fetched
    /// document (any text; only the `<html>` tag is inspected).
    pub fn rejection(&self, header: Option<&str>, body: Option<&str>) -> Option<String> {
        let allowed = self.allowed.as_ref()?;
        let declared = header
            .and_then(content_language)
            .or_else(|| body.and_then(html_lang))
            .and_then(|tag| base_language(&tag));
        let source = if declared.is_some() {
            "declared"
        } else {
            "assumed"
        };
        let lang = declared.unwrap_or_else(|| self.default_language.clone());
        if allowed.contains(&lang) {
            return None;
        }
        Some(format!(
            "language policy: {source} language '{lang}' outside allowed set ({})",
            allowed.iter().cloned().collect::<Vec<_>>().join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_language_normalizes_and_aliases() {
        assert_eq!(base_language("en-US").as_deref(), Some("en"));
        assert_eq!(base_language("EN_us").as_deref(), Some("en"));
        assert_eq!(base_language("zh-Hans").as_deref(), Some("zh"));
        assert_eq!(base_language("pt-BR").as_deref(), Some("pt"));
        // Country-code aliases: cn → zh, dk → da.
        assert_eq!(base_language("cn").as_deref(), Some("zh"));
        assert_eq!(base_language("dk").as_deref(), Some("da"));
        // uk is a real ISO 639-1 code (Ukrainian) and must not alias to en.
        assert_eq!(base_language("uk").as_deref(), Some("uk"));
        // Wildcards and prose are not languages.
        assert_eq!(base_language("*"), None);
        assert_eq!(base_language("x-default"), None);
        assert_eq!(base_language("english"), None);
        assert_eq!(base_language(""), None);
    }

    #[test]
    fn content_language_takes_first_entry() {
        assert_eq!(content_language("en, fr;q=0.8").as_deref(), Some("en"));
        assert_eq!(content_language("ja").as_deref(), Some("ja"));
        assert_eq!(content_language("de;q=0.9").as_deref(), Some("de"));
        assert_eq!(content_language(""), None);
    }

    #[test]
    fn html_lang_reads_the_html_tag_only() {
        assert_eq!(
            html_lang("<html lang=\"ja\"><body>x</body></html>").as_deref(),
            Some("ja")
        );
        assert_eq!(html_lang("<HTML LANG='en-US'>").as_deref(), Some("en-US"));
        assert_eq!(
            html_lang("<html\n  class=\"x\"\n  lang=de\n>").as_deref(),
            Some("de")
        );
        // No lang attribute, no <html> tag, or lookalike attributes → None.
        assert_eq!(html_lang("<html><body>lang</body></html>"), None);
        assert_eq!(html_lang("# markdown, no html tag"), None);
        assert_eq!(html_lang("<html xml:lang=\"ja\" data-lang=\"fr\">"), None);
        // A lang attribute past the 8 KiB scan window is not seen.
        let padded = format!("<html {}lang=\"ja\">", " ".repeat(9000));
        assert_eq!(html_lang(&padded), None);
        // …but the same tag inside the window is.
        let near = format!("<html {}lang=\"ja\">", " ".repeat(64));
        assert_eq!(html_lang(&near).as_deref(), Some("ja"));
    }

    #[test]
    fn policy_is_disabled_by_default_and_for_all() {
        assert!(!LanguagePolicy::default().is_enabled());
        assert!(!LanguagePolicy::new(Some("en"), None).is_enabled());
        assert!(!LanguagePolicy::new(Some("en"), Some("")).is_enabled());
        assert!(!LanguagePolicy::new(Some("en"), Some("all")).is_enabled());
        assert!(!LanguagePolicy::new(Some("en"), Some("ALL")).is_enabled());
        // Disabled policy never rejects.
        let p = LanguagePolicy::new(Some("en"), Some("all"));
        assert_eq!(p.rejection(Some("ja"), Some("<html lang=\"ja\">")), None);
        // Unparseable list disables rather than over-filtering.
        assert!(!LanguagePolicy::new(Some("en"), Some("english")).is_enabled());
    }

    #[test]
    fn path_locale_is_filtered_before_fetch() {
        let policy = LanguagePolicy::new(Some("en"), Some("en, fr"));
        assert!(
            policy
                .path_rejection("https://example.com/de/guide")
                .is_some()
        );
        assert!(
            policy
                .path_rejection("https://example.com/zh-cn/guide")
                .is_some()
        );
        assert_eq!(policy.path_rejection("https://example.com/en/guide"), None);
        assert_eq!(policy.path_rejection("https://example.com/fr/guide"), None);
        assert_eq!(
            policy.path_rejection("https://example.com/docs/guide"),
            None
        );
    }

    #[test]
    fn path_locale_filter_is_disabled_with_policy() {
        let policy = LanguagePolicy::new(Some("en"), Some("all"));
        assert_eq!(policy.path_rejection("https://example.com/de/guide"), None);
    }

    #[test]
    fn declared_language_is_filtered_against_the_allowed_set() {
        let p = LanguagePolicy::new(Some("en"), Some("en, es, dk, cn, fr"));
        assert!(p.is_enabled());
        // Declared via header wins over body.
        assert_eq!(p.rejection(Some("en"), Some("<html lang=\"ja\">")), None);
        // Base-language matching keeps regional variants.
        assert_eq!(p.rejection(Some("en-GB"), None), None);
        assert_eq!(p.rejection(Some("zh-CN"), None), None);
        // Aliases in the config resolve to real base languages.
        assert_eq!(p.rejection(Some("da"), None), None);
        assert_eq!(p.rejection(Some("zh-Hant"), None), None);
        // Declared-but-not-allowed is rejected with the language named.
        let reason = p.rejection(Some("ja"), None).expect("ja must be rejected");
        assert!(reason.contains("'ja'"), "{reason}");
        assert!(reason.contains("declared"), "{reason}");
        // Header absent → body lang attribute decides.
        assert!(p.rejection(None, Some("<html lang=\"ko\">")).is_some());
        assert_eq!(p.rejection(None, Some("<html lang=\"es\">")), None);
    }

    #[test]
    fn undeclared_pages_use_the_default_language() {
        // Default inside the allowed set → undeclared pages pass.
        let p = LanguagePolicy::new(Some("en"), Some("en, fr"));
        assert_eq!(p.rejection(None, None), None);
        assert_eq!(
            p.rejection(None, Some("<html><body>no lang</body></html>")),
            None
        );

        // Default outside the allowed set → undeclared pages are skipped, and
        // the reason says the language was assumed, not declared.
        let p = LanguagePolicy::new(Some("en"), Some("es, fr"));
        let reason = p
            .rejection(None, None)
            .expect("undeclared must be rejected");
        assert!(reason.contains("assumed"), "{reason}");
        assert!(reason.contains("'en'"), "{reason}");
    }
}
