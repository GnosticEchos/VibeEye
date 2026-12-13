//! Import crawl data from various formats.

use anyhow::Result;
use std::path::Path;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::DbClient;

const IMPORT_BATCH_STATEMENTS: usize = 100;
const IMPORT_BATCH_BYTES: usize = 4 * 1024 * 1024;

/// Supported import sources.
pub enum ImportSource<'a> {
    /// Data-only SurQL file (from export).
    SurqlFile(&'a Path),
    /// Output directory with manifest.json + *.md files.
    OutputDirectory(&'a Path),
    /// Flat directory of .md/.txt files.
    TextDirectory(&'a Path),
}

impl<'a> ImportSource<'a> {
    pub fn detect(path: &'a Path) -> Self {
        if path.extension().and_then(|extension| extension.to_str()) == Some("surql") {
            Self::SurqlFile(path)
        } else if path.join("manifest.json").exists() {
            Self::OutputDirectory(path)
        } else {
            Self::TextDirectory(path)
        }
    }
}

/// Import data into SurrealDB.
pub async fn import(db: &DbClient, group: &str, source: ImportSource<'_>) -> Result<()> {
    super::util::validate_group(group).map_err(|error| anyhow::anyhow!(error))?;
    match source {
        ImportSource::SurqlFile(path) => import_surql(db, group, path).await,
        ImportSource::OutputDirectory(path) => import_output_dir(db, group, path).await,
        ImportSource::TextDirectory(path) => import_text_dir(db, group, path).await,
    }
}

async fn import_surql(db: &DbClient, group: &str, path: &Path) -> Result<()> {
    let file = tokio::fs::File::open(path).await?;
    let mut reader = BufReader::new(file);
    let mut splitter = SurqlSplitter::default();
    let mut batch = Vec::new();
    let mut batch_bytes = 0usize;
    let mut line = String::new();
    let mut header_group = None;
    let mut saw_statement = false;

    loop {
        line.clear();
        if reader.read_line(&mut line).await? == 0 {
            break;
        }
        if !saw_statement && line.starts_with("-- group: ") {
            let exported = line.trim_start_matches("-- group: ").trim().to_string();
            if exported != group {
                return Err(anyhow::anyhow!(
                    "export belongs to group '{exported}', but --group '{group}' was requested"
                ));
            }
            header_group = Some(exported);
            continue;
        }
        if !saw_statement && line.starts_with("--") {
            continue;
        }
        saw_statement = true;
        for statement in splitter.push(&line) {
            batch_bytes += statement.len();
            batch.push(statement);
            if batch.len() >= IMPORT_BATCH_STATEMENTS || batch_bytes >= IMPORT_BATCH_BYTES {
                execute_import_batch(db, &batch).await?;
                batch.clear();
                batch_bytes = 0;
            }
        }
    }
    if let Some(statement) = splitter.finish() {
        batch.push(statement);
    }
    if !batch.is_empty() {
        execute_import_batch(db, &batch).await?;
    }
    if let Some(exported) = header_group
        && exported != group
    {
        return Err(anyhow::anyhow!(
            "export belongs to group '{exported}', but --group '{group}' was requested"
        ));
    }

    let response = db
        .query(
            "FOR $r IN (SELECT *, id AS old_id OMIT id FROM page) {
                 LET $expected = type::record('page', [$r.`group`, $r.url]);
                 IF $r.old_id != $expected {
                     UPSERT $expected MERGE object::remove($r, 'old_id');
                     DELETE $r.old_id;
                 };
             };",
        )
        .await?;
    response.check()?;
    Ok(())
}

async fn execute_import_batch(db: &DbClient, statements: &[String]) -> Result<()> {
    let sql = format!("BEGIN;\n{}\nCOMMIT;", statements.join("\n"));
    let response = db.query(&sql).await?;
    response.check()?;
    Ok(())
}

#[derive(Default)]
struct SurqlSplitter {
    buffer: String,
    scan: usize,
    quote: Option<char>,
    escaped: bool,
    line_comment: bool,
    block_comment: bool,
    brace_depth: usize,
}

impl SurqlSplitter {
    fn push(&mut self, text: &str) -> Vec<String> {
        self.buffer.push_str(text);
        let mut statements = Vec::new();
        let mut index = self.scan;
        while index < self.buffer.len() {
            let character = self.buffer[index..]
                .chars()
                .next()
                .expect("valid character");
            let next = self.buffer[index + character.len_utf8()..].chars().next();
            if self.block_comment {
                if character == '*' && next == Some('/') {
                    self.block_comment = false;
                    index += 1;
                }
            } else if self.line_comment {
                if character == '\n' {
                    self.line_comment = false;
                }
            } else if let Some(quote) = self.quote {
                if self.escaped {
                    self.escaped = false;
                } else if character == '\\' {
                    self.escaped = true;
                } else if character == quote {
                    self.quote = None;
                }
            } else if character == '-' && next == Some('-') {
                self.line_comment = true;
                index += 1;
            } else if character == '/' && next == Some('*') {
                self.block_comment = true;
                index += 1;
            } else if matches!(character, '\'' | '"' | '`') {
                self.quote = Some(character);
            } else if character == '{' {
                self.brace_depth += 1;
            } else if character == '}' {
                self.brace_depth = self.brace_depth.saturating_sub(1);
            } else if character == ';' && self.brace_depth == 0 {
                let end = index + character.len_utf8();
                let statement = self.buffer[..end].to_string();
                self.buffer.drain(..end);
                self.scan = 0;
                if !statement.trim().is_empty() {
                    statements.push(statement);
                }
                index = 0;
                continue;
            }
            index += character.len_utf8();
        }
        self.scan = self.buffer.len();
        statements
    }

    fn finish(&mut self) -> Option<String> {
        let statement = std::mem::take(&mut self.buffer);
        self.scan = 0;
        (!statement.trim().is_empty()).then_some(statement)
    }
}

fn detect_format(filename: &str) -> &'static str {
    if filename.ends_with(".md") {
        "markdown"
    } else {
        "text"
    }
}

fn build_page_record(
    group: &str,
    url: String,
    title: String,
    content: String,
    depth: i32,
    format: &str,
) -> crate::db::models::PageRecord {
    crate::db::models::PageRecord {
        id: None,
        group: group.to_string(),
        url,
        title,
        content,
        depth,
        format: format.to_string(),
        crawled_at: chrono::Utc::now(),
        meta: None,
        etag: None,
        last_modified: None,
        content_hash: None,
        pipeline_version: None,
    }
}

async fn process_manifest_entry(
    db: &DbClient,
    group: &str,
    base_path: &Path,
    entry: serde_json::Value,
) -> Result<()> {
    let filename = entry["file"].as_str().unwrap_or_default();
    let filepath = base_path.join(filename);
    if !filepath.exists() {
        return Ok(());
    }

    let content = tokio::fs::read_to_string(&filepath).await?;
    let url = entry["url"].as_str().unwrap_or(filename).to_string();
    let title = entry["title"].as_str().unwrap_or("").to_string();
    let depth = entry["depth"].as_i64().unwrap_or(0) as i32;
    let format = detect_format(filename);

    let record = build_page_record(group, url, title, content, depth, format);
    db.insert_page(&record).await?;
    Ok(())
}

async fn import_output_dir(db: &DbClient, group: &str, path: &Path) -> Result<()> {
    let manifest_path = path.join("manifest.json");
    if !manifest_path.exists() {
        return Err(anyhow::anyhow!(
            "manifest.json not found in {}",
            path.display()
        ));
    }

    let manifest_raw = tokio::fs::read_to_string(&manifest_path).await?;
    let manifest: Vec<serde_json::Value> = serde_json::from_str(&manifest_raw)?;

    for entry in manifest {
        process_manifest_entry(db, group, path, entry).await?;
    }

    Ok(())
}

async fn process_text_file(db: &DbClient, group: &str, path: &Path) -> Result<()> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
    if ext != "md" && ext != "txt" {
        return Ok(());
    }

    let content = tokio::fs::read_to_string(path).await?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("unnamed");
    let format = if ext == "md" { "markdown" } else { "text" };

    let record = build_page_record(
        group,
        format!("file://{}", path.display()),
        stem.to_string(),
        content,
        0,
        format,
    );
    db.insert_page(&record).await?;
    Ok(())
}

async fn import_text_dir(db: &DbClient, group: &str, path: &Path) -> Result<()> {
    let mut entries = tokio::fs::read_dir(path).await?;
    while let Some(entry) = entries.next_entry().await? {
        process_text_file(db, group, &entry.path()).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn splitter_keeps_semicolons_inside_strings_and_blocks() {
        let mut splitter = SurqlSplitter::default();
        let statements = splitter.push("IF true { CREATE page SET content = 'a; b'; };");
        assert_eq!(statements.len(), 1);
        assert!(statements[0].contains("'a; b'"));
        assert!(splitter.finish().is_none());
    }

    #[test]
    fn splitter_ignores_block_comments() {
        let mut splitter = SurqlSplitter::default();
        let statements = splitter.push("/* comment; */ CREATE page SET content = 'x';");
        assert_eq!(statements.len(), 1);
        assert!(statements[0].contains("CREATE page"));
    }

    #[tokio::test]
    async fn test_import_surql_single_page() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let mut file = tempfile::NamedTempFile::with_suffix(".surql")?;
        writeln!(
            file,
            "CREATE page SET `group` = 'test_group', url = 'https://example.com/', \
             title = 'Test', content = 'Hello world', depth = 0, format = 'text', \
             crawled_at = d'2026-05-30T00:00:00Z';"
        )?;
        file.flush()?;

        import_surql(&db, "test_group", file.path()).await?;

        let stats = db.group_stats("test_group").await?;
        assert_eq!(stats.page_count, 1, "imported page should exist");
        Ok(())
    }

    #[tokio::test]
    async fn test_import_surql_rejects_invalid_syntax() -> Result<()> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("test", &crate::db::unique_test_db()).await?;
        db.bootstrap().await?;

        let mut file = tempfile::NamedTempFile::with_suffix(".surql")?;
        writeln!(file, "INVALID_STATEMENT foo;")?;
        file.flush()?;

        let result = import_surql(&db, "test_group", file.path()).await;
        assert!(result.is_err(), "invalid SurQL should be rejected");
        Ok(())
    }
}
