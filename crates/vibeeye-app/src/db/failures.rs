pub(crate) fn category(error: &str) -> String {
    let lower = error.to_lowercase();
    if lower.contains("language policy") {
        "language-policy".to_string()
    } else if lower.contains("bot challenge") {
        "bot-challenge".to_string()
    } else if lower.contains("http 404") {
        "http-404".to_string()
    } else if lower.contains("http 5") {
        "http-5xx".to_string()
    } else if lower.contains("navigation") {
        "navigation".to_string()
    } else if lower.contains("extract") {
        "extraction".to_string()
    } else {
        "other".to_string()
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
