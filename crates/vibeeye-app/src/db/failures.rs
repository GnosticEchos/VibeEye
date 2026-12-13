#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureCategory {
    LanguagePolicy,
    BotChallenge,
    Http404,
    Http5xx,
    Navigation,
    Extraction,
    Other,
}

impl FailureCategory {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::LanguagePolicy => "language-policy",
            Self::BotChallenge => "bot-challenge",
            Self::Http404 => "http-404",
            Self::Http5xx => "http-5xx",
            Self::Navigation => "navigation",
            Self::Extraction => "extraction",
            Self::Other => "other",
        }
    }
}

pub(crate) fn category(error: &str) -> FailureCategory {
    let lower = error.to_lowercase();
    if lower.contains("language policy") {
        FailureCategory::LanguagePolicy
    } else if lower.contains("bot challenge") {
        FailureCategory::BotChallenge
    } else if lower.contains("http 404") {
        FailureCategory::Http404
    } else if lower.contains("http 5") {
        FailureCategory::Http5xx
    } else if lower.contains("navigation") {
        FailureCategory::Navigation
    } else if lower.contains("extract") {
        FailureCategory::Extraction
    } else {
        FailureCategory::Other
    }
}

pub(crate) fn legacy_filter_reason(error: &str) -> Option<&'static str> {
    let lower = error.to_lowercase();
    if lower.contains("language policy") {
        Some("language-policy")
    } else if lower.contains("skipped non-content") {
        Some("non-content")
    } else if lower.contains("skipped document type") {
        Some("unsupported-document")
    } else if lower.contains("excluded by rule") {
        Some("url-rule")
    } else if lower.contains("robots noindex") {
        Some("robots-noindex")
    } else if lower.contains("robots") {
        Some("robots")
    } else {
        None
    }
}

pub(crate) fn filter_note(category: &str) -> &'static str {
    match category {
        "language-policy" => "filtered by the language policy; no exclusion rule needed",
        "non-content" => "filtered by content-type policy; no page or chunk was created",
        "unsupported-document" => "filtered because document extraction is unavailable",
        "url-rule" => "filtered by a URL exclusion rule before persistence",
        "robots" => "filtered by robots policy",
        "robots-noindex" => "filtered by page-level robots noindex policy",
        _ => "filtered by crawl policy",
    }
}

pub(crate) fn note(category: &str) -> &'static str {
    match category {
        "language-policy" => "already rejected by the language policy; no exclusion rule needed",
        "bot-challenge" => {
            "crawler/validator diagnostic; inspect or retry, do not exclude by default"
        }
        "http-404" => "broken or removed URL; inspect source links",
        "navigation" => "navigation failure; inspect crawl/runtime behavior",
        "extraction" => "extraction failure; inspect asset handling",
        _ => "crawler diagnostic; inspect errors before changing rules",
    }
}
