use super::*;
use vibeeye_app::config::CrawlProfile;
use vibeeye_core::ContentFormat;

#[test]
fn test_unknown_format_errors() {
    assert!(resolve_content_format(Some("xml"), None).is_err());
    assert!(resolve_content_format(Some("markdown"), None).is_ok());
    assert!(resolve_content_format(None, Some("pdf")).is_err());
    assert!(resolve_content_format(None, None).is_ok());
}

fn call_build_outputs(
    format: ContentFormat,
    output: Option<PathBuf>,
    profile: &CrawlProfile,
) -> Vec<std::sync::Arc<dyn vibeeye_app::crawl::output::CrawlOutput>> {
    #[cfg(feature = "surrealdb")]
    return build_outputs(format, output, None, profile, None, false);
    #[cfg(not(feature = "surrealdb"))]
    return build_outputs(format, output, None, profile);
}

#[test]
fn test_build_outputs_stdout_fallback() {
    let outputs = call_build_outputs(ContentFormat::Markdown, None, &CrawlProfile::default());
    assert_eq!(outputs.len(), 1);
}

#[test]
fn test_build_outputs_directory() {
    let outputs = call_build_outputs(
        ContentFormat::Html,
        Some(PathBuf::from("/tmp/out")),
        &CrawlProfile::default(),
    );
    assert_eq!(outputs.len(), 1);
}

#[test]
fn test_build_outputs_profile_dir_fallback() {
    let profile = CrawlProfile {
        output: Some("/tmp/profile_out".to_string()),
        ..Default::default()
    };
    let outputs = call_build_outputs(ContentFormat::Text, None, &profile);
    assert_eq!(outputs.len(), 1);
}

#[cfg(feature = "surrealdb")]
#[test]
fn retry_options_disable_discovery() {
    let mut opts = CrawlOptions {
        url: "https://example.com/".to_string(),
        seed_urls: Vec::new(),
        max_depth: None,
        max_pages: None,
        max_discovered_urls: None,
        format: ContentFormat::Markdown,
        respect_robots: false,
        requests_per_second: 2.0,
        same_origin: true,
        timeout_secs: 15,
        use_sitemap: true,
        settle_ms: 2_000,
        language_policy: crawl::LanguagePolicy::new(None, None),
        url_rules: crawl::UrlRules::default(),
        outputs: Vec::new(),
    };
    let urls = vec!["https://example.com/a".to_string()];
    apply_retry_options(&mut opts, &urls);
    assert_eq!(opts.url, urls[0]);
    assert_eq!(opts.seed_urls, urls);
    assert_eq!(opts.max_depth, Some(0));
    assert_eq!(opts.max_pages, Some(1));
    assert_eq!(opts.max_discovered_urls, Some(0));
    assert!(!opts.use_sitemap);
}
