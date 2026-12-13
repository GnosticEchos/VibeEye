use super::{build, valid_rule};
use crate::db::audit::{
    AuditAttempt, AuditChunk, AuditEdge, AuditInput, AuditKind, AuditOptions, AuditPage,
};

fn input() -> AuditInput {
    AuditInput {
        pages: vec![
            AuditPage {
                url: "https://example.com/ko/guide/".to_string(),
                title: "Guide".to_string(),
                format: "markdown".to_string(),
                content_chars: 2_000,
                preview: "한국어 translated by the community".to_string(),
            },
            AuditPage {
                url: "https://example.com/blog/2024-01-01/post-1/".to_string(),
                title: "Post".to_string(),
                format: "markdown".to_string(),
                content_chars: 1_000,
                preview: "normal".to_string(),
            },
            AuditPage {
                url: "https://example.com/blog/2024-01-02/post-2/".to_string(),
                title: "Post".to_string(),
                format: "markdown".to_string(),
                content_chars: 1_000,
                preview: "normal".to_string(),
            },
            AuditPage {
                url: "https://example.com/error".to_string(),
                title: "Error loading page".to_string(),
                format: "markdown".to_string(),
                content_chars: 61,
                preview: "Could not load the requested page".to_string(),
            },
            AuditPage {
                url: "https://example.com/files/manual.pdf".to_string(),
                title: "Manual".to_string(),
                format: "markdown".to_string(),
                content_chars: 200_000,
                preview: "manual".to_string(),
            },
        ],
        chunks: vec![
            AuditChunk {
                url: "https://example.com/ko/guide/".to_string(),
                count: 2,
                chars: 1_000,
            },
            AuditChunk {
                url: "https://example.com/blog/2024-01-01/post-1/".to_string(),
                count: 2,
                chars: 1_000,
            },
            AuditChunk {
                url: "https://example.com/blog/2024-01-02/post-2/".to_string(),
                count: 2,
                chars: 1_000,
            },
            AuditChunk {
                url: "https://example.com/error".to_string(),
                count: 1,
                chars: 61,
            },
            AuditChunk {
                url: "https://example.com/files/manual.pdf".to_string(),
                count: 20,
                chars: 200_000,
            },
        ],
        attempts: vec![AuditAttempt {
            url: "https://example.com/ko/guide/".to_string(),
            error: None,
            filter_reason: None,
            failure_category: None,
            status: "indexed".to_string(),
        }],
        edges: vec![AuditEdge {
            from_url: "https://example.com/ko/guide/".to_string(),
            to_url: "https://example.com/blog/2024-01-01/post-1/".to_string(),
        }],
        total_chunks: 27,
        pages_without_chunks: 0,
        orphan_chunk_count: 0,
    }
}

fn failed_input() -> AuditInput {
    AuditInput {
        pages: Vec::new(),
        chunks: Vec::new(),
        attempts: vec![
            AuditAttempt {
                url: "https://example.com/de/guide/".to_string(),
                error: Some("language policy rejected page".to_string()),
                filter_reason: Some("language-policy".to_string()),
                failure_category: None,
                status: "filtered".to_string(),
            },
            AuditAttempt {
                url: "https://example.com/v1/guide/".to_string(),
                error: Some("bot challenge detected".to_string()),
                filter_reason: None,
                failure_category: Some("bot-challenge".to_string()),
                status: "failed".to_string(),
            },
        ],
        edges: Vec::new(),
        total_chunks: 0,
        pages_without_chunks: 0,
        orphan_chunk_count: 0,
    }
}

#[test]
fn build_ranks_actionable_findings_first() {
    let sections = build(&input(), &AuditOptions::default());
    assert!(!sections.actionable.is_empty());
    assert_eq!(sections.actionable[0].kind, AuditKind::ErrorPage);
    assert!(
        sections
            .actionable
            .iter()
            .any(|finding| finding.kind == AuditKind::Locale)
    );
    assert!(
        sections
            .actionable
            .iter()
            .any(|finding| finding.kind == AuditKind::Template)
    );
    assert!(
        sections
            .actionable
            .iter()
            .any(|finding| finding.kind == AuditKind::Asset)
    );
    assert!(
        sections
            .actionable
            .iter()
            .all(|finding| { finding.suggested_rules.iter().all(|rule| valid_rule(rule)) })
    );
}

#[test]
fn locale_finding_exposes_stored_and_rejected_counts() {
    let sections = build(&input(), &AuditOptions::default());
    let finding = sections
        .actionable
        .iter()
        .find(|finding| finding.kind == AuditKind::Locale)
        .expect("locale finding");
    assert_eq!(finding.stored_page_count, 1);
    assert_eq!(finding.rejected_url_count, 0);
    assert!(finding.recommended_action.contains("language policy"));
    assert_eq!(finding.suggested_rules, vec!["/ko/".to_string()]);
}

#[test]
fn handled_and_diagnostic_failures_are_separate() {
    let sections = build(&failed_input(), &AuditOptions::default());
    assert!(sections.actionable.is_empty());
    assert_eq!(sections.filtered.len(), 1);
    assert_eq!(sections.filtered[0].category, "language-policy");
    assert!(sections.filtered[0].urls.is_empty());
    assert_eq!(sections.diagnostics.len(), 1);
    assert_eq!(sections.diagnostics[0].category, "bot-challenge");
    assert!(sections.diagnostics[0].urls.is_empty());
}

#[test]
fn failure_urls_are_opt_in_and_filterable() {
    let options = AuditOptions {
        include_failure_urls: true,
        failure_category: Some("bot-challenge".to_string()),
        ..AuditOptions::default()
    };
    let sections = build(&failed_input(), &options);
    assert!(sections.filtered.is_empty());
    assert_eq!(sections.diagnostics.len(), 1);
    assert_eq!(
        sections.diagnostics[0].urls,
        vec!["https://example.com/v1/guide/".to_string()]
    );
}

#[test]
fn integrity_finding_reports_missing_chunks() {
    let mut value = input();
    value.pages_without_chunks = 1;
    value.orphan_chunk_count = 2;
    let sections = build(&value, &AuditOptions::default());
    assert_eq!(sections.actionable[0].kind, AuditKind::Integrity);
    assert!(
        sections.actionable[0]
            .signals
            .contains(&"pages-without-chunks".to_string())
    );
    assert!(
        sections.actionable[0]
            .signals
            .contains(&"orphan-chunks".to_string())
    );
}
