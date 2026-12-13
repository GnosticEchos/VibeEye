pub(crate) const LOCALE_SEGMENTS: &[&str] = &[
    "ar", "bg", "bn", "ca", "cs", "da", "de", "de-de", "el", "en", "en-gb", "en-us", "es", "es-mx",
    "et", "fa", "fi", "fr", "fr-fr", "he", "hi", "hr", "hu", "id", "it", "ja", "ko", "lt", "lv",
    "ms", "nl", "no", "pl", "pt", "pt-br", "pt-pt", "ro", "ru", "sk", "sl", "sr", "sv", "th", "tr",
    "uk", "vi", "zh", "zh-cn", "zh-hans", "zh-hant", "zh-tw", "cn", "tw", "hk", "dk", "jp", "kr",
    "br", "gr", "il", "us", "gb",
];

pub(crate) fn is_locale_segment(segment: &str) -> bool {
    LOCALE_SEGMENTS
        .iter()
        .any(|candidate| candidate.eq_ignore_ascii_case(segment))
}
