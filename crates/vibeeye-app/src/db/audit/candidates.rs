use std::collections::{BTreeMap, BTreeSet};

use super::facts::{Family, LARGE_CONTENT_CHARS, UrlFacts, add_family, collect_facts};
use super::normalize::{extension_rule, is_asset_extension, locale_rule, template_rule};
use super::{
    AuditFinding, AuditGroup, AuditInput, AuditKind, AuditOptions, AuditRuleDisposition,
    AuditSegment,
};
use crate::db::failures::{filter_note, note};

const MIN_SEGMENT_URLS: usize = 3;
const MIN_TEMPLATE_URLS: usize = 2;

pub(crate) struct AuditSections {
    pub(crate) actionable: Vec<AuditFinding>,
    pub(crate) filtered: Vec<AuditGroup>,
    pub(crate) diagnostics: Vec<AuditGroup>,
}

#[derive(Debug, Default)]
struct FailureAccumulator {
    urls: BTreeSet<String>,
    stored_pages: usize,
    segments: BTreeMap<String, BTreeSet<String>>,
}

pub(crate) fn build(input: &AuditInput, options: &AuditOptions) -> AuditSections {
    let facts = collect_facts(input);
    let mut actionable = Vec::new();
    add_integrity_finding(input, &mut actionable);
    add_error_findings(&facts, &mut actionable);
    add_locale_findings(&facts, &mut actionable);
    add_thin_findings(&facts, &mut actionable);
    add_asset_findings(&facts, &mut actionable);
    add_template_findings(&facts, &mut actionable);
    add_segment_findings(&facts, &mut actionable);
    actionable.sort_by(|left, right| {
        right
            .score
            .cmp(&left.score)
            .then_with(|| right.confidence.total_cmp(&left.confidence))
            .then_with(|| left.kind.kind_name().cmp(right.kind.kind_name()))
            .then_with(|| left.label.cmp(&right.label))
    });
    let (filtered, diagnostics) = build_failure_groups(&facts, options);
    AuditSections {
        actionable,
        filtered,
        diagnostics,
    }
}

fn add_integrity_finding(input: &AuditInput, findings: &mut Vec<AuditFinding>) {
    if input.pages_without_chunks == 0 && input.orphan_chunk_count == 0 {
        return;
    }
    let mut signals = Vec::new();
    if input.pages_without_chunks > 0 {
        signals.push("pages-without-chunks".to_string());
    }
    if input.orphan_chunk_count > 0 {
        signals.push("orphan-chunks".to_string());
    }
    findings.push(AuditFinding {
        kind: AuditKind::Integrity,
        label: "chunk coverage".to_string(),
        score: 100,
        confidence: 1.0,
        url_count: input.pages.len(),
        stored_page_count: input.pages.len(),
        stored_chunk_count: input.total_chunks as usize,
        rejected_url_count: 0,
        attempted_url_count: input.attempts.len(),
        edge_count: input.edges.len(),
        failure_rate: 0.0,
        hosts: Vec::new(),
        examples: Vec::new(),
        signals,
        rationale: format!(
            "{} pages have no chunks and {} chunks have no page link",
            input.pages_without_chunks, input.orphan_chunk_count
        ),
        recommended_action: "repair page/chunk coverage before trusting corpus statistics"
            .to_string(),
        rule_disposition: AuditRuleDisposition::None,
        suggested_rules: Vec::new(),
    });
}

fn add_error_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    for (url, fact) in facts {
        if !fact.error_page {
            continue;
        }
        let mut families = BTreeMap::new();
        add_family(
            &mut families,
            format!("error|{url}"),
            url.clone(),
            None,
            url,
            fact,
        );
        if let Some(family) = families.into_values().next() {
            findings.push(make_finding(AuditKind::ErrorPage, family));
        }
    }
}

fn add_locale_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    let mut families = BTreeMap::new();
    for (url, fact) in facts {
        let Some(locale) = fact.locale.as_deref() else {
            continue;
        };
        add_family(
            &mut families,
            locale.to_string(),
            format!("/{locale}/"),
            Some(locale_rule(locale)),
            url,
            fact,
        );
    }
    for family in families.into_values() {
        if family.pages == 0 {
            continue;
        }
        findings.push(make_finding(AuditKind::Locale, family));
    }
}

fn add_thin_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    let mut grouped = BTreeMap::new();
    for (url, fact) in facts {
        if !fact.thin || fact.error_page {
            continue;
        }
        let (key, label) = fact.shape.as_ref().map_or_else(
            || (format!("thin|{url}"), url.clone()),
            |shape| {
                (
                    format!("thin|{}", shape.segment_key()),
                    format!("{}{}", shape.host, shape.segment_label()),
                )
            },
        );
        add_family(&mut grouped, key, label, None, url, fact);
    }
    for family in grouped.into_values() {
        findings.push(make_finding(AuditKind::ThinContent, family));
    }
}

fn add_asset_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    let mut families = BTreeMap::new();
    for (url, fact) in facts {
        let key = if let Some(extension) = fact.extension.as_deref() {
            if !is_asset_extension(extension) {
                continue;
            }
            extension.to_string()
        } else if let Some(format) = fact.format.as_deref() {
            if format.eq_ignore_ascii_case("markdown") {
                continue;
            }
            format!("format:{format}")
        } else {
            continue;
        };
        let label = fact.extension.as_deref().map_or_else(
            || format!("format:{}", key.trim_start_matches("format:")),
            |extension| format!("*.{extension}"),
        );
        let rule_hint = fact.extension.as_deref().map(extension_rule);
        add_family(&mut families, key, label, rule_hint, url, fact);
    }
    for family in families.into_values() {
        if family.pages == 0 {
            continue;
        }
        findings.push(make_finding(AuditKind::Asset, family));
    }
}

fn add_template_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    let mut families = BTreeMap::new();
    for (url, fact) in facts {
        let Some(shape) = fact.shape.as_ref() else {
            continue;
        };
        if !shape.template_has_placeholder {
            continue;
        }
        add_family(
            &mut families,
            shape.template_key(),
            format!("{}{}", shape.host, shape.template),
            template_rule(&shape.template),
            url,
            fact,
        );
    }
    for family in families.into_values() {
        if family.urls.len() < MIN_TEMPLATE_URLS || family.pages == 0 {
            continue;
        }
        findings.push(make_finding(AuditKind::Template, family));
    }
}

fn add_segment_findings(facts: &BTreeMap<String, UrlFacts>, findings: &mut Vec<AuditFinding>) {
    let mut families = BTreeMap::new();
    for (url, fact) in facts {
        let Some(shape) = fact.shape.as_ref() else {
            continue;
        };
        add_family(
            &mut families,
            shape.segment_key(),
            format!("{}{}", shape.host, shape.segment_label()),
            Some(shape.segment_label()),
            url,
            fact,
        );
    }
    for family in families.into_values() {
        if family.urls.len() < MIN_SEGMENT_URLS
            || family.pages == 0
            || family.signals.contains("locale-segment")
        {
            continue;
        }
        findings.push(make_finding(AuditKind::Segment, family));
    }
}

fn make_finding(kind: AuditKind, family: Family) -> AuditFinding {
    let mut rules = family.rule_hint.clone().into_iter().collect::<Vec<_>>();
    rules.retain(|rule| valid_rule(rule));
    rules.sort();
    rules.dedup();
    let failure_rate = if family.attempts == 0 {
        0.0
    } else {
        family.failures as f64 / family.attempts as f64
    };
    let thin_ratio = if family.pages == 0 {
        0.0
    } else {
        family.thin_pages as f64 / family.pages as f64
    };
    let score = score(kind, &family, failure_rate, thin_ratio);
    let confidence = confidence(kind, family.signals.len());
    let signals: Vec<String> = family
        .signals
        .into_iter()
        .filter(|signal| keep_signal(kind, signal))
        .collect();
    let url_count = family.urls.len();
    let stored_page_count = family.pages;
    let stored_chunk_count = family.chunks as usize;
    let rejected_url_count = family.failures as usize;
    let attempted_url_count = family.attempts as usize;
    let edge_count = family.edges as usize;
    let hosts: Vec<String> = family.hosts.iter().cloned().collect();
    let rationale = format!(
        "{} stored pages, {} stored chunks, {} rejected URLs, {} known URLs",
        stored_page_count, stored_chunk_count, rejected_url_count, url_count
    );
    AuditFinding {
        kind,
        label: family.label,
        score,
        confidence,
        url_count,
        stored_page_count,
        stored_chunk_count,
        rejected_url_count,
        attempted_url_count,
        edge_count,
        failure_rate: round(failure_rate),
        hosts,
        examples: family.examples.into_iter().take(3).collect(),
        signals,
        rationale,
        recommended_action: recommended_action(kind).to_string(),
        rule_disposition: rule_disposition(kind),
        suggested_rules: rules,
    }
}

fn build_failure_groups(
    facts: &BTreeMap<String, UrlFacts>,
    options: &AuditOptions,
) -> (Vec<AuditGroup>, Vec<AuditGroup>) {
    let filter = options
        .failure_category
        .as_ref()
        .map(|category| category.to_ascii_lowercase());
    let mut filtered_accumulators: BTreeMap<String, FailureAccumulator> = BTreeMap::new();
    let mut diagnostic_accumulators: BTreeMap<String, FailureAccumulator> = BTreeMap::new();
    for (url, fact) in facts {
        for category in &fact.filter_categories {
            if filter.as_deref().is_some_and(|value| value != category) {
                continue;
            }
            add_failure_url(&mut filtered_accumulators, category, url, fact);
        }
        for category in &fact.error_categories {
            if filter.as_deref().is_some_and(|value| value != category) {
                continue;
            }
            add_failure_url(&mut diagnostic_accumulators, category, url, fact);
        }
    }
    let filtered = build_groups(filtered_accumulators, options, true);
    let diagnostics = build_groups(diagnostic_accumulators, options, false);
    (filtered, diagnostics)
}

fn add_failure_url(
    accumulators: &mut BTreeMap<String, FailureAccumulator>,
    category: &str,
    url: &str,
    fact: &UrlFacts,
) {
    let accumulator = accumulators.entry(category.to_string()).or_default();
    accumulator.urls.insert(url.to_string());
    accumulator.stored_pages += usize::from(fact.page);
    let label = fact.shape.as_ref().map_or_else(
        || "/".to_string(),
        |shape| format!("{}{}", shape.host, shape.segment_label()),
    );
    accumulator
        .segments
        .entry(label)
        .or_default()
        .insert(url.to_string());
}

fn build_groups(
    accumulators: BTreeMap<String, FailureAccumulator>,
    options: &AuditOptions,
    filtered: bool,
) -> Vec<AuditGroup> {
    let mut groups = Vec::new();
    for (category, accumulator) in accumulators {
        let urls = if options.include_failure_urls {
            accumulator.urls.iter().cloned().collect()
        } else {
            Vec::new()
        };
        let segments = accumulator
            .segments
            .into_iter()
            .map(|(label, urls)| AuditSegment {
                label,
                url_count: urls.len(),
                examples: urls.into_iter().take(2).collect(),
            })
            .collect();
        groups.push(AuditGroup {
            category: category.clone(),
            url_count: accumulator.urls.len(),
            stored_page_count: accumulator.stored_pages,
            segments,
            examples: accumulator.urls.iter().take(3).cloned().collect(),
            urls,
            note: if filtered {
                filter_note(&category).to_string()
            } else {
                note(&category).to_string()
            },
        });
    }
    groups.sort_by_key(|group| std::cmp::Reverse(group.url_count));
    groups
}

fn score(kind: AuditKind, family: &Family, failure_rate: f64, thin_ratio: f64) -> u32 {
    let mut score = match kind {
        AuditKind::Integrity => 100,
        AuditKind::ErrorPage => 90,
        AuditKind::Locale => 70,
        AuditKind::ThinContent => 55,
        AuditKind::Asset => 45,
        AuditKind::Template => 45,
        AuditKind::Segment => 25,
    };
    score += (family.urls.len() as u32).min(20) / 2;
    score += (failure_rate * 40.0).round().min(20.0) as u32;
    score += (thin_ratio * 30.0).round().min(15.0) as u32;
    if family.max_content_chars > LARGE_CONTENT_CHARS {
        score += 10;
    }
    if family.edges > 1_000 {
        score += 5;
    }
    score.min(100)
}

fn confidence(kind: AuditKind, signal_count: usize) -> f64 {
    let base = match kind {
        AuditKind::Integrity => 1.0,
        AuditKind::ErrorPage => 0.95,
        AuditKind::Locale => 0.8,
        AuditKind::ThinContent => 0.7,
        AuditKind::Asset => 0.7,
        AuditKind::Template => 0.65,
        AuditKind::Segment => 0.5,
    };
    let cap = if kind == AuditKind::Integrity {
        1.0
    } else {
        0.99
    };
    round((base + signal_count.min(5) as f64 * 0.03).min(cap))
}

fn keep_signal(kind: AuditKind, signal: &str) -> bool {
    if !matches!(kind, AuditKind::Locale | AuditKind::ErrorPage) {
        return true;
    }
    !matches!(
        signal,
        "numeric-token"
            | "version-token"
            | "date-token"
            | "uuid-token"
            | "hash-token"
            | "pagination-query"
    )
}

fn rule_disposition(kind: AuditKind) -> AuditRuleDisposition {
    match kind {
        AuditKind::Locale => AuditRuleDisposition::Fallback,
        AuditKind::Asset | AuditKind::Template | AuditKind::Segment => AuditRuleDisposition::Review,
        AuditKind::Integrity | AuditKind::ErrorPage | AuditKind::ThinContent => {
            AuditRuleDisposition::None
        }
    }
}

fn recommended_action(kind: AuditKind) -> &'static str {
    match kind {
        AuditKind::Integrity => "repair page/chunk coverage before trusting corpus statistics",
        AuditKind::ErrorPage => "fix validator or capture handling; do not add a URL exclusion",
        AuditKind::Locale => {
            "add locale-path detection to the language policy; use a rule only as fallback"
        }
        AuditKind::ThinContent => {
            "inspect thin pages; exclude only if the family is confirmed noise"
        }
        AuditKind::Asset => "decide whether this asset class belongs in the corpus",
        AuditKind::Template => {
            "review the generated family; exclude only if it is repetitive noise"
        }
        AuditKind::Segment => {
            "review the high-fanout segment; volume alone is not a reason to exclude"
        }
    }
}

fn valid_rule(rule: &str) -> bool {
    if rule.is_empty() {
        return false;
    }
    rule.strip_prefix("re:")
        .is_none_or(|expression| regex::Regex::new(expression).is_ok())
}

fn round(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

#[cfg(test)]
#[path = "candidates_tests.rs"]
mod tests;
