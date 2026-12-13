use std::collections::{BTreeMap, BTreeSet};

use super::AuditInput;
use super::normalize::{
    UrlShape, error_marker, has_non_latin_script, has_translation_marker, is_asset_extension, shape,
};
use crate::db::failures::category;

pub(crate) const THIN_CONTENT_CHARS: u64 = 500;
pub(crate) const LARGE_CONTENT_CHARS: u64 = 100_000;

#[derive(Debug, Default)]
pub(crate) struct UrlFacts {
    pub(crate) shape: Option<UrlShape>,
    pub(crate) page: bool,
    pub(crate) format: Option<String>,
    pub(crate) content_chars: u64,
    pub(crate) chunk_count: u64,
    pub(crate) chunk_chars: u64,
    pub(crate) attempt_count: u64,
    pub(crate) failure_count: u64,
    pub(crate) edge_count: u64,
    pub(crate) thin: bool,
    pub(crate) error_page: bool,
    pub(crate) locale: Option<String>,
    pub(crate) extension: Option<String>,
    pub(crate) token_signals: BTreeSet<String>,
    pub(crate) error_categories: BTreeSet<String>,
    pub(crate) filter_categories: BTreeSet<String>,
}

#[derive(Debug, Default)]
pub(crate) struct Family {
    pub(crate) label: String,
    pub(crate) rule_hint: Option<String>,
    pub(crate) urls: BTreeSet<String>,
    pub(crate) pages: usize,
    pub(crate) chunks: u64,
    pub(crate) edges: u64,
    pub(crate) attempts: u64,
    pub(crate) failures: u64,
    pub(crate) thin_pages: usize,
    pub(crate) error_pages: usize,
    pub(crate) max_content_chars: u64,
    pub(crate) examples: BTreeSet<String>,
    pub(crate) hosts: BTreeSet<String>,
    pub(crate) signals: BTreeSet<String>,
}

pub(crate) fn collect_facts(input: &AuditInput) -> BTreeMap<String, UrlFacts> {
    let mut facts = BTreeMap::new();
    for page in &input.pages {
        let entry = facts
            .entry(page.url.clone())
            .or_insert_with(|| new_facts(&page.url));
        entry.page = true;
        entry.format = Some(page.format.clone());
        entry.content_chars = page.content_chars;
        entry.thin = page.content_chars < THIN_CONTENT_CHARS;
        entry.error_page = error_marker(&page.title, &page.preview);
        if let Some(shape) = &entry.shape {
            entry.locale = shape.locale.clone();
            entry.extension = shape.extension.clone();
            entry.token_signals = shape
                .token_signals
                .iter()
                .map(|signal| (*signal).to_string())
                .collect();
        }
        if has_non_latin_script(&page.preview) {
            entry.token_signals.insert("non-latin-content".to_string());
        }
        if has_translation_marker(&page.preview) {
            entry.token_signals.insert("translation-marker".to_string());
        }
    }
    for chunk in &input.chunks {
        let entry = facts
            .entry(chunk.url.clone())
            .or_insert_with(|| new_facts(&chunk.url));
        entry.chunk_count += chunk.count;
        entry.chunk_chars += chunk.chars;
    }
    for attempt in &input.attempts {
        let entry = facts
            .entry(attempt.url.clone())
            .or_insert_with(|| new_facts(&attempt.url));
        entry.attempt_count += 1;
        match attempt.status.as_str() {
            "filtered" => {
                entry
                    .filter_categories
                    .insert(attempt.filter_reason.clone().unwrap_or_else(|| {
                        category(attempt.error.as_deref().unwrap_or_default())
                            .as_str()
                            .to_string()
                    }));
            }
            "failed" => {
                entry.failure_count += 1;
                entry
                    .error_categories
                    .insert(attempt.failure_category.clone().unwrap_or_else(|| {
                        category(attempt.error.as_deref().unwrap_or_default())
                            .as_str()
                            .to_string()
                    }));
            }
            _ => {}
        }
    }
    for edge in &input.edges {
        let from = facts
            .entry(edge.from_url.clone())
            .or_insert_with(|| new_facts(&edge.from_url));
        from.edge_count += 1;
        if edge.from_url != edge.to_url {
            let to = facts
                .entry(edge.to_url.clone())
                .or_insert_with(|| new_facts(&edge.to_url));
            to.edge_count += 1;
        }
    }
    facts
}

fn new_facts(url: &str) -> UrlFacts {
    let parsed = shape(url);
    let (locale, extension, token_signals) = parsed.as_ref().map_or_else(
        || (None, None, BTreeSet::new()),
        |value| {
            (
                value.locale.clone(),
                value.extension.clone(),
                value
                    .token_signals
                    .iter()
                    .map(|signal| (*signal).to_string())
                    .collect(),
            )
        },
    );
    UrlFacts {
        shape: parsed,
        locale,
        extension,
        token_signals,
        ..UrlFacts::default()
    }
}

pub(crate) fn add_family(
    families: &mut BTreeMap<String, Family>,
    key: String,
    label: String,
    rule_hint: Option<String>,
    url: &str,
    facts: &UrlFacts,
) {
    let family = families.entry(key).or_insert_with(|| Family {
        label,
        rule_hint,
        ..Family::default()
    });
    family.urls.insert(url.to_string());
    if let Some(shape) = &facts.shape {
        family.hosts.insert(shape.host.clone());
    }
    if facts.page {
        family.pages += 1;
        family.max_content_chars = family.max_content_chars.max(facts.content_chars);
        family.thin_pages += usize::from(facts.thin);
        family.error_pages += usize::from(facts.error_page);
        family.examples.insert(url.to_string());
    }
    if facts.attempt_count > 0 {
        family.examples.insert(url.to_string());
    }
    family.chunks += facts.chunk_count;
    family.edges += facts.edge_count;
    family.attempts += facts.attempt_count;
    family.failures += facts.failure_count;
    if facts.error_page {
        family.signals.insert("error-page".to_string());
    }
    if facts.thin {
        family.signals.insert("thin-content".to_string());
    }
    if facts.locale.is_some() {
        family.signals.insert("locale-segment".to_string());
    }
    if facts.extension.as_deref().is_some_and(is_asset_extension) {
        family.signals.insert("asset-extension".to_string());
    }
    if facts.failure_count > 0 {
        family.signals.insert("failures".to_string());
    }
    if facts.page && facts.chunk_count == 0 {
        family.signals.insert("no-chunks".to_string());
    }
    if facts.content_chars > LARGE_CONTENT_CHARS {
        family.signals.insert("large-content".to_string());
    }
    family.signals.extend(facts.token_signals.iter().cloned());
}
