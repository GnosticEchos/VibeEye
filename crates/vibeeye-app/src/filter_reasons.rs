pub(crate) fn normalize(reason: &str) -> String {
    let lower = reason.to_lowercase();
    if lower.contains("language policy") || lower.contains("language-policy") {
        "language-policy".to_string()
    } else if lower.contains("robots noindex") {
        "robots-noindex".to_string()
    } else if lower.contains("robots") {
        "robots".to_string()
    } else if lower.contains("non-content") {
        "non-content".to_string()
    } else if lower.contains("document") {
        "unsupported-document".to_string()
    } else if lower.contains("excluded by rule") {
        "url-rule".to_string()
    } else {
        "other".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_policy_reasons() {
        assert_eq!(normalize("language policy: path locale"), "language-policy");
        assert_eq!(normalize("robots noindex"), "robots-noindex");
        assert_eq!(normalize("robots disallowed"), "robots");
        assert_eq!(
            normalize("skipped non-content type (image/png)"),
            "non-content"
        );
        assert_eq!(
            normalize("skipped document type (application/pdf)"),
            "unsupported-document"
        );
        assert_eq!(normalize("excluded by rule: /release/"), "url-rule");
        assert_eq!(normalize("unexpected"), "other");
    }
}
