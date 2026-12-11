use std::collections::BTreeSet;
use url::Url;

pub(crate) const LOCALE_SEGMENTS: &[&str] = &[
    "ar", "bg", "bn", "ca", "cs", "da", "de", "el", "en", "es", "et", "fa", "fi", "fr", "he", "hi",
    "hr", "hu", "id", "it", "ja", "ko", "lt", "lv", "ms", "nl", "no", "pl", "pt", "ro", "ru", "sk",
    "sl", "sr", "sv", "th", "tr", "uk", "vi", "zh", "zh-cn", "zh-tw", "pt-br", "en-us", "en-gb",
];

pub(crate) const ASSET_EXTENSIONS: &[&str] = &[
    "7z", "csv", "doc", "docx", "gz", "json", "md", "pdf", "ppt", "pptx", "rar", "rss", "tar",
    "txt", "xls", "xlsx", "xml", "zip",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UrlShape {
    pub host: String,
    pub path: String,
    pub query: Option<String>,
    pub segments: Vec<String>,
    pub first_segment: Option<String>,
    pub second_segment: Option<String>,
    pub locale: Option<String>,
    pub extension: Option<String>,
    pub template: String,
    pub template_has_placeholder: bool,
    pub token_signals: BTreeSet<&'static str>,
}

impl UrlShape {
    pub(crate) fn segment_key(&self) -> String {
        format!(
            "{}|{}",
            self.host,
            self.first_segment.as_deref().unwrap_or_default()
        )
    }

    pub(crate) fn segment_label(&self) -> String {
        self.first_segment
            .as_deref()
            .map_or_else(|| "/".to_string(), |segment| format!("/{segment}/"))
    }

    pub(crate) fn template_key(&self) -> String {
        format!("{}|{}", self.host, self.template)
    }
}

pub(crate) fn shape(url: &str) -> Option<UrlShape> {
    let parsed = Url::parse(url).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let path = parsed.path().to_string();
    let segments: Vec<String> = parsed
        .path_segments()
        .map(|parts| {
            parts
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let mut token_signals = BTreeSet::new();
    let normalized_segments: Vec<String> = segments
        .iter()
        .map(|segment| {
            let (normalized, signals) = normalize_segment(segment);
            token_signals.extend(signals);
            normalized
        })
        .collect();
    let query = parsed.query().map(str::to_owned);
    let normalized_query = query.as_deref().map(|raw| {
        let (normalized, signals) = normalize_query(raw);
        token_signals.extend(signals);
        normalized
    });
    let mut template = String::from("/");
    for (index, segment) in normalized_segments.iter().enumerate() {
        if index > 0 {
            template.push('/');
        }
        template.push_str(segment);
    }
    if path.ends_with('/') && !normalized_segments.is_empty() {
        template.push('/');
    }
    if let Some(query) = &normalized_query {
        template.push('?');
        template.push_str(query);
    }
    let locale = segments.iter().take(3).find_map(|segment| {
        let lower = segment.to_ascii_lowercase();
        LOCALE_SEGMENTS.contains(&lower.as_str()).then_some(lower)
    });
    let extension = segments.last().and_then(|segment| extension(segment));
    Some(UrlShape {
        host,
        path,
        query,
        first_segment: segments.first().cloned(),
        second_segment: segments.get(1).cloned(),
        locale,
        extension,
        template_has_placeholder: template.contains('{'),
        template,
        token_signals,
        segments,
    })
}

pub(crate) fn is_asset_extension(extension: &str) -> bool {
    ASSET_EXTENSIONS.contains(&extension)
}

pub(crate) fn error_marker(title: &str, preview: &str) -> bool {
    let title = title.to_lowercase();
    let preview = preview.to_lowercase();
    let title_markers = ["error loading page", "page not found", "404"];
    let preview_markers = [
        "could not load the requested page",
        "the requested page could not be found",
        "this page could not be found",
        "no such page",
        "error loading page",
    ];
    title_markers.iter().any(|marker| title.contains(marker))
        || preview_markers
            .iter()
            .any(|marker| preview.contains(marker))
}

pub(crate) fn has_non_latin_script(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            character as u32,
            0x0400..=0x04ff
                | 0x0600..=0x06ff
                | 0x3040..=0x30ff
                | 0x3400..=0x4dbf
                | 0x4e00..=0x9fff
                | 0xac00..=0xd7af
        )
    })
}

pub(crate) fn has_translation_marker(text: &str) -> bool {
    let lower = text.to_lowercase();
    [
        "translated by the community",
        "version of the site translated",
        "community translation",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

pub(crate) fn locale_rule(locale: &str) -> String {
    format!("/{locale}/")
}

pub(crate) fn extension_rule(extension: &str) -> String {
    format!("re:(?i)\\.{}(?:\\?.*)?$", regex::escape(extension))
}

pub(crate) fn template_rule(template: &str) -> Option<String> {
    let mut expression = String::from("^");
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let end = rest[start..].find('}')? + start;
        expression.push_str(&regex::escape(&rest[..start]));
        expression.push_str(placeholder_regex(&rest[start + 1..end])?);
        rest = &rest[end + 1..];
    }
    expression.push_str(&regex::escape(rest));
    expression.push('$');
    Some(format!("re:{expression}"))
}

fn placeholder_regex(token: &str) -> Option<&'static str> {
    Some(match token {
        "num" => "[0-9]+",
        "year" => "[0-9]{4}",
        "date" => "[0-9]{4}[-_][0-9]{1,2}(?:[-_][0-9]{1,2})?",
        "version" => "v?[0-9]+(?:\\.[0-9]+)*",
        "uuid" => "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        "hash" => "[0-9a-f]{8,}",
        _ => return None,
    })
}

fn normalize_query(raw: &str) -> (String, BTreeSet<&'static str>) {
    let mut signals = BTreeSet::new();
    let mut parts = Vec::new();
    for pair in raw.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (normalized, value_signals) = normalize_segment(value);
        signals.extend(value_signals);
        if is_pagination_key(key) {
            signals.insert("pagination-query");
        }
        parts.push(format!("{key}={normalized}"));
    }
    (parts.join("&"), signals)
}

fn is_pagination_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "page" | "p" | "offset" | "start" | "cursor" | "limit"
    )
}

fn normalize_segment(segment: &str) -> (String, BTreeSet<&'static str>) {
    let lower = segment.to_ascii_lowercase();
    let mut signals = BTreeSet::new();
    if is_uuid(&lower) {
        signals.insert("uuid-token");
        return ("{uuid}".to_string(), signals);
    }
    if is_date(&lower) {
        signals.insert("date-token");
        return ("{date}".to_string(), signals);
    }
    if is_year(&lower) {
        signals.insert("date-token");
        return ("{year}".to_string(), signals);
    }
    if is_version(&lower) {
        signals.insert("version-token");
        return ("{version}".to_string(), signals);
    }
    if is_hash(&lower) {
        signals.insert("hash-token");
        return ("{hash}".to_string(), signals);
    }
    let mut normalized = String::new();
    let mut digits = String::new();
    for character in lower.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            continue;
        }
        if !digits.is_empty() {
            normalized.push_str("{num}");
            digits.clear();
        }
        normalized.push(character);
    }
    if !digits.is_empty() {
        normalized.push_str("{num}");
    }
    if normalized.contains("{num}") {
        signals.insert("numeric-token");
    }
    (normalized, signals)
}

fn extension(segment: &str) -> Option<String> {
    let (_, extension) = segment.rsplit_once('.')?;
    if extension.is_empty()
        || extension.len() > 8
        || !extension
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return None;
    }
    Some(extension.to_ascii_lowercase())
}

fn is_uuid(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(parts.iter())
            .all(|(length, part)| part.len() == *length && is_hex(part))
}

fn is_date(value: &str) -> bool {
    let parts: Vec<&str> = value.split(['-', '_']).collect();
    if !(2..=3).contains(&parts.len()) || parts[0].len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        !part.is_empty()
            && part.len() <= 4
            && part.chars().all(|character| character.is_ascii_digit())
    })
}

fn is_year(value: &str) -> bool {
    value.len() == 4
        && value.chars().all(|character| character.is_ascii_digit())
        && value
            .parse::<u32>()
            .is_ok_and(|year| (1900..=2100).contains(&year))
}

fn is_version(value: &str) -> bool {
    let candidate = value.strip_prefix('v').unwrap_or(value);
    let parts: Vec<&str> = candidate.split('.').collect();
    let numeric = !parts.is_empty()
        && parts.iter().all(|part| {
            !part.is_empty() && part.chars().all(|character| character.is_ascii_digit())
        });
    numeric && (value.starts_with('v') || parts.len() > 1)
}

fn is_hash(value: &str) -> bool {
    value.len() >= 8 && is_hex(value)
}

fn is_hex(value: &str) -> bool {
    value.chars().all(|character| character.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_extracts_segments_locale_and_extension() {
        let value = shape("https://v2.example.com/ko/blog/post-1/").expect("valid URL");
        assert_eq!(value.host, "v2.example.com");
        assert_eq!(value.first_segment.as_deref(), Some("ko"));
        assert_eq!(value.second_segment.as_deref(), Some("blog"));
        assert_eq!(value.locale.as_deref(), Some("ko"));
        assert_eq!(value.extension, None);
        assert_eq!(value.segment_label(), "/ko/");
    }

    #[test]
    fn shape_normalizes_versions_dates_and_pagination() {
        let value =
            shape("https://example.com/v1/blog/2024-01-02/post-17?page=3").expect("valid URL");
        assert_eq!(
            value.template,
            "/{version}/blog/{date}/post-{num}?page={num}"
        );
        assert!(value.template_has_placeholder);
        assert!(value.token_signals.contains("version-token"));
        assert!(value.token_signals.contains("date-token"));
        assert!(value.token_signals.contains("numeric-token"));
        assert!(value.token_signals.contains("pagination-query"));
    }

    #[test]
    fn template_rule_compiles_to_a_path_regex() {
        let rule = template_rule("/{version}/blog/{num}/").expect("known placeholders");
        assert_eq!(
            rule,
            "re:^/{version}/blog/{num}/$"
                .replace("{version}", "v?[0-9]+(?:\\.[0-9]+)*")
                .replace("{num}", "[0-9]+")
        );
        assert!(regex::Regex::new(rule.trim_start_matches("re:")).is_ok());
    }

    #[test]
    fn asset_and_error_helpers_are_specific() {
        assert!(is_asset_extension("pdf"));
        assert!(!is_asset_extension("html"));
        assert!(error_marker("Error loading page", ""));
        assert!(error_marker("", "Could not load the requested page"));
        assert!(!error_marker("Tauri", "A normal page"));
        assert!(has_non_latin_script("한국어"));
        assert!(has_translation_marker("translated by the community"));
    }
}
