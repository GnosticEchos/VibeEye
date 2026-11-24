//! Deterministic compound record IDs.
//!
//! Pages, crawl URLs, and chunks use array-keyed record IDs so identity is
//! derived from the data itself (`page:['group', 'url']`) instead of random
//! keys plus unique indexes. This makes UPSERT-by-key race-free, group scans
//! prefix ranges, and export/import idempotent.

use surrealdb::types::{Array, RecordId, RecordIdKey, Value};

fn array_key(parts: Vec<Value>) -> RecordIdKey {
    RecordIdKey::Array(Array::from(parts))
}

pub fn page_id(group: &str, url: &str) -> RecordId {
    RecordId::new(
        "page",
        array_key(vec![
            Value::from_t(group.to_string()),
            Value::from_t(url.to_string()),
        ]),
    )
}

pub fn crawl_url_id(group: &str, url: &str) -> RecordId {
    RecordId::new(
        "crawl_url",
        array_key(vec![
            Value::from_t(group.to_string()),
            Value::from_t(url.to_string()),
        ]),
    )
}

pub fn chunk_id(page: &RecordId, chunk_index: i64) -> RecordId {
    RecordId::new(
        "chunk",
        array_key(vec![
            Value::RecordId(page.clone()),
            Value::from_t(chunk_index),
        ]),
    )
}

pub fn metadata_id(key: &str) -> RecordId {
    RecordId::new("db_metadata", RecordIdKey::from(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use surrealdb::types::ToSql;

    #[test]
    fn parse_simple_must_not_be_used_for_compound_ids() {
        // parse_simple treats everything after ':' as a STRING key. For
        // compound array keys that produces a DIFFERENT record (backtick
        // string key vs native array key) which silently matches nothing.
        // Compound IDs must be constructed natively (page_id/chunk_id).
        let id = page_id("g", "https://x/a?b=c&d='e'");
        let misparsed = RecordId::parse_simple(&id.to_sql()).expect("parse");
        assert_ne!(misparsed, id, "string-key parse is NOT the compound id");
        // Native reconstruction is the correct round-trip.
        assert_eq!(page_id("g", "https://x/a?b=c&d='e'"), id);
    }

    #[test]
    fn chunk_id_nests_page_key() {
        let page = page_id("g", "https://x/a");
        let s = chunk_id(&page, 3).to_sql();
        assert!(s.starts_with("chunk:["));
        assert!(s.contains("page:"));
        assert!(s.trim_end_matches('`').ends_with("3]"));
    }

    #[test]
    fn metadata_id_is_string_keyed() {
        assert_eq!(
            metadata_id("schema_version").to_sql(),
            "db_metadata:schema_version"
        );
    }
}
