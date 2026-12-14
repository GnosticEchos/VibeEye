//! Canonical filter-reason vocabulary.
//!
//! Single source for the reason strings emitted on [`crate::output::CrawlResult`],
//! the audit fallback for legacy error text, and the validator's page-level
//! filter classification. Callers never hand-match reason substrings.

/// A canonical reason a URL was filtered instead of fetched/extracted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterReason {
    LanguagePolicy,
    RobotsNoindex,
    Robots,
    NonContent,
    UnsupportedDocument,
    UrlRule,
    Other,
}

impl FilterReason {
    /// Every canonical value, including the [`Self::Other`] fallback.
    pub(crate) const ALL: [Self; 7] = [
        Self::LanguagePolicy,
        Self::RobotsNoindex,
        Self::Robots,
        Self::NonContent,
        Self::UnsupportedDocument,
        Self::UrlRule,
        Self::Other,
    ];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::LanguagePolicy => "language-policy",
            Self::RobotsNoindex => "robots-noindex",
            Self::Robots => "robots",
            Self::NonContent => "non-content",
            Self::UnsupportedDocument => "unsupported-document",
            Self::UrlRule => "url-rule",
            Self::Other => "other",
        }
    }

    /// Exact match on an already-canonical value (no heuristics).
    pub(crate) fn from_canonical(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value.trim())
    }

    /// Classify a free-form reason/error string.
    ///
    /// Canonical values match exactly before any substring heuristic runs, so
    /// [`Self::normalize`] is idempotent. Rules are ordered most-specific
    /// first: `robots noindex`/`robots-noindex` must win over `robots`.
    pub(crate) fn classify(raw: &str) -> Option<Self> {
        if let Some(canonical) = Self::from_canonical(raw) {
            return Some(canonical);
        }
        let lower = raw.to_lowercase();
        if lower.contains("language policy") || lower.contains("language-policy") {
            Some(Self::LanguagePolicy)
        } else if lower.contains("robots noindex") || lower.contains("robots-noindex") {
            Some(Self::RobotsNoindex)
        } else if lower.contains("robots") {
            Some(Self::Robots)
        } else if lower.contains("non-content") {
            Some(Self::NonContent)
        } else if lower.contains("document") {
            Some(Self::UnsupportedDocument)
        } else if lower.contains("excluded by rule") || lower.contains("url-rule") {
            Some(Self::UrlRule)
        } else {
            None
        }
    }

    /// Total normalization for persisted/emitted values.
    pub(crate) fn normalize(raw: &str) -> String {
        Self::classify(raw)
            .unwrap_or(Self::Other)
            .as_str()
            .to_string()
    }

    /// Best-effort reason for legacy rows that only stored error text.
    ///
    /// `None` when the text is not a filter reason at all, so callers can keep
    /// falling back to the failure category.
    pub(crate) fn legacy_filter_reason(error: &str) -> Option<&'static str> {
        Self::classify(error)
            .filter(|reason| *reason != Self::Other)
            .map(Self::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_policy_reasons() {
        assert_eq!(
            FilterReason::normalize("language policy: path locale"),
            "language-policy"
        );
        assert_eq!(FilterReason::normalize("robots noindex"), "robots-noindex");
        assert_eq!(FilterReason::normalize("robots disallowed"), "robots");
        assert_eq!(
            FilterReason::normalize("skipped non-content type (image/png)"),
            "non-content"
        );
        assert_eq!(
            FilterReason::normalize("skipped document type (application/pdf)"),
            "unsupported-document"
        );
        assert_eq!(
            FilterReason::normalize("excluded by rule: /release/"),
            "url-rule"
        );
        assert_eq!(FilterReason::normalize("unexpected"), "other");
    }

    #[test]
    fn canonical_values_are_preserved() {
        for reason in FilterReason::ALL {
            assert_eq!(
                FilterReason::normalize(reason.as_str()),
                reason.as_str(),
                "canonical value {:?} must survive normalization",
                reason.as_str()
            );
        }
    }

    #[test]
    fn normalize_is_idempotent() {
        for raw in [
            "robots noindex",
            "robots-noindex",
            "robots disallowed",
            "url-rule",
            "excluded by rule: /x/",
            "skipped document type (application/pdf)",
            "unexpected",
        ] {
            let once = FilterReason::normalize(raw);
            assert_eq!(
                FilterReason::normalize(&once),
                once,
                "not idempotent for {raw:?}"
            );
        }
    }

    #[test]
    fn legacy_filter_reason_ignores_unknown_errors() {
        assert_eq!(
            FilterReason::legacy_filter_reason("robots noindex"),
            Some("robots-noindex")
        );
        assert_eq!(
            FilterReason::legacy_filter_reason("robots-noindex"),
            Some("robots-noindex")
        );
        assert_eq!(
            FilterReason::legacy_filter_reason("excluded by rule: /x/"),
            Some("url-rule")
        );
        assert_eq!(
            FilterReason::legacy_filter_reason("connection reset by peer"),
            None
        );
    }

    /// The SurrealQL copy of the vocabulary (migration 022) must cover every
    /// canonical value, so the Rust and SQL tables cannot silently drift.
    #[test]
    fn migration_covers_every_canonical_reason() {
        let sql = include_str!("db/migrations/022_normalize_filter_reasons.surql");
        for reason in FilterReason::ALL {
            if reason == FilterReason::Other {
                continue; // the fallback is never matched from a stored value
            }
            assert!(
                sql.contains(reason.as_str()),
                "migration 022 is missing {:?}",
                reason.as_str()
            );
        }
    }
}
