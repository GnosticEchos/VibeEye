//! Database commands: query/search, import/export, reset.

#[cfg(any(feature = "surrealdb", feature = "embeddings"))]
use anyhow::Result;
#[cfg(any(feature = "surrealdb", feature = "embeddings"))]
use std::path::PathBuf;

#[cfg(feature = "surrealdb")]
use crate::cli::{DbCommands, OutputFormat};
#[cfg(feature = "surrealdb")]
use crate::format::format_value;

#[cfg(feature = "embeddings")]
pub(super) async fn import_command(source: PathBuf, group: String) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect_default().await?;

    let source = vibeeye_app::db::import::ImportSource::detect(&source);

    vibeeye_app::db::import::import(&client, &group, source).await?;
    println!("Imported into group: {}", group);
    Ok(())
}

#[cfg(feature = "embeddings")]
pub(super) async fn export_command(target: PathBuf, group: Option<String>) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect_default().await?;

    let mut file = std::fs::File::create(&target)?;

    if let Some(group) = group {
        vibeeye_app::db::export::export_group(&client, &group, &mut file).await?;
    } else {
        let groups = client.list_groups().await?;
        for group in groups {
            vibeeye_app::db::export::export_group(&client, &group, &mut file).await?;
        }
    }
    println!("Exported to: {}", target.display());
    Ok(())
}

#[cfg(feature = "surrealdb")]
pub(super) async fn db_command(command: DbCommands) -> Result<()> {
    use vibeeye_app::db::DbClient;

    // connect_default bootstraps so `db` subcommands work against a
    // fresh/reset database (migrations create any missing tables).
    let client = DbClient::connect_default().await?;

    match command {
        DbCommands::List => db_list(&client).await,
        DbCommands::Status { group } => db_status(&client, &group).await,
        DbCommands::Audit {
            group,
            limit,
            format,
            failure_urls,
            failure_category,
            emit_config,
            domain,
            include_review_rules,
        } => {
            db_audit(
                &client,
                &group,
                AuditCommandOptions {
                    limit,
                    format,
                    failure_urls,
                    failure_category,
                    emit_config,
                    domain,
                    include_review_rules,
                },
            )
            .await
        }
        DbCommands::RetryUrls {
            group,
            category,
            limit,
            output,
        } => db_retry_urls(&client, &group, &category, limit, output).await,
        DbCommands::Reindex { group, url } => db_reindex(&client, &group, &url).await,
        DbCommands::PruneAttempts {
            group,
            older_than_days,
            yes,
        } => db_prune_attempts(&client, &group, older_than_days, yes).await,
        DbCommands::Query {
            query,
            group,
            limit,
            format,
        } => db_query(&client, query, group, limit, format).await,
        #[cfg(feature = "embeddings")]
        DbCommands::Vector {
            query,
            group,
            limit,
            format,
        } => db_vector(&client, query, group, limit, format).await,
        #[cfg(feature = "embeddings")]
        DbCommands::Hybrid {
            query,
            group,
            limit,
            bm25_limit,
            mode,
            format,
        } => db_hybrid(&client, query, group, limit, bm25_limit, mode, format).await,
        DbCommands::Reset { group } => db_reset(&client, &group).await,
        DbCommands::ResetAll { yes } => db_reset_all(&client, yes).await,
    }
}

#[cfg(feature = "surrealdb")]
async fn db_list(client: &vibeeye_app::db::DbClient) -> Result<()> {
    let groups = client.list_groups().await?;
    println!(
        "{}",
        format_value(&serde_json::to_value(&groups)?, OutputFormat::Json)
    );
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_status(client: &vibeeye_app::db::DbClient, group: &str) -> Result<()> {
    let stats = client.group_stats(group).await?;
    println!(
        "{}",
        format_value(&serde_json::to_value(&stats)?, OutputFormat::Json)
    );
    Ok(())
}

#[cfg(feature = "surrealdb")]
struct AuditCommandOptions {
    limit: usize,
    format: OutputFormat,
    failure_urls: bool,
    failure_category: Option<String>,
    emit_config: bool,
    domain: Option<String>,
    include_review_rules: bool,
}

#[cfg(feature = "surrealdb")]
async fn db_audit(
    client: &vibeeye_app::db::DbClient,
    group: &str,
    command: AuditCommandOptions,
) -> Result<()> {
    let options = vibeeye_app::db::audit::AuditOptions {
        limit: command.limit,
        include_failure_urls: command.failure_urls,
        failure_category: command.failure_category,
    };
    let report = vibeeye_app::db::audit::audit_group(client, group, &options).await?;
    if command.emit_config {
        print!(
            "{}",
            vibeeye_app::db::audit::config::config_snippet(
                &report,
                command.domain.as_deref(),
                command.include_review_rules,
            )
        );
        return Ok(());
    }
    println!("{}", format_audit(&report, command.format)?);
    Ok(())
}

#[cfg(feature = "surrealdb")]
fn format_audit(
    report: &vibeeye_app::db::audit::AuditReport,
    format: OutputFormat,
) -> Result<String> {
    match format {
        OutputFormat::Json => Ok(serde_json::to_string_pretty(report)?),
        OutputFormat::Table => Ok(format_audit_table(report)),
        OutputFormat::Markdown => Ok(format_audit_markdown(report)),
    }
}

#[cfg(feature = "surrealdb")]
fn format_audit_markdown(report: &vibeeye_app::db::audit::AuditReport) -> String {
    let mut output = format!(
        "# Audit: {}\n\n**Corpus:** {} pages · {} chunks · {} crawl URLs · {} discovered edges\n\n**Integrity:** {} pages without chunks · {} orphan chunks\n",
        report.group,
        report.page_count,
        report.chunk_count,
        report.crawl_url_count,
        report.discovered_count,
        report.pages_without_chunks,
        report.orphan_chunk_count
    );
    output.push_str(&format!(
        "\n## Actionable ({})\n\n",
        report.actionable_count
    ));
    if report.actionable.is_empty() {
        output.push_str("No actionable findings.\n");
    } else {
        output.push_str("| Priority | Family | Stored pages | Chunks | Rejected URLs | Action | Fallback rules |\n|---|---|---:|---:|---:|---|---|\n");
        for finding in &report.actionable {
            output.push_str(&format!(
                "| {} | `{}` | {} | {} | {} | {} | {} |\n",
                priority(finding.score),
                markdown_cell(&finding.label),
                finding.stored_page_count,
                finding.stored_chunk_count,
                finding.rejected_url_count,
                markdown_cell(&finding.recommended_action),
                markdown_cell(&rules_text(&finding.suggested_rules))
            ));
        }
        if report.actionable_count > report.actionable.len() {
            output.push_str(&format!(
                "\nShowing {} of {} actionable findings.\n",
                report.actionable.len(),
                report.actionable_count
            ));
        }
    }
    if !report.filtered.is_empty() {
        output.push_str("\n## Filtered\n\n| Category | URLs | Note |\n|---|---:|---|\n");
        for group in &report.filtered {
            output.push_str(&format!(
                "| {} | {} | {} |\n",
                markdown_cell(&group.category),
                group.url_count,
                markdown_cell(&group.note)
            ));
        }
    }
    if !report.diagnostics.is_empty() {
        output.push_str("\n## Diagnostics\n\n| Category | URLs | Stored pages | Segments | Note |\n|---|---:|---:|---|---|\n");
        for group in &report.diagnostics {
            output.push_str(&format!(
                "| {} | {} | {} | {} | {} |\n",
                markdown_cell(&group.category),
                group.url_count,
                group.stored_page_count,
                markdown_cell(&segment_summary(group)),
                markdown_cell(&group.note)
            ));
        }
    }
    for group in report.filtered.iter().chain(report.diagnostics.iter()) {
        if group.urls.is_empty() {
            continue;
        }
        output.push_str(&format!("\n### {} URLs\n\n", group.category));
        for url in &group.urls {
            output.push_str(&format!("- `{url}`\n"));
        }
    }
    output
}

#[cfg(feature = "surrealdb")]
fn format_audit_table(report: &vibeeye_app::db::audit::AuditReport) -> String {
    let mut table = comfy_table::Table::new();
    table.set_header(vec![
        "section", "name", "stored", "rejected", "chunks", "action", "rules",
    ]);
    for finding in &report.actionable {
        table.add_row(vec![
            "actionable".to_string(),
            finding.label.clone(),
            finding.stored_page_count.to_string(),
            finding.rejected_url_count.to_string(),
            finding.stored_chunk_count.to_string(),
            finding.recommended_action.clone(),
            rules_text(&finding.suggested_rules),
        ]);
    }
    for group in &report.filtered {
        table.add_row(vec![
            "filtered".to_string(),
            group.category.clone(),
            group.stored_page_count.to_string(),
            group.url_count.to_string(),
            "0".to_string(),
            group.note.clone(),
            String::new(),
        ]);
    }
    for group in &report.diagnostics {
        table.add_row(vec![
            "diagnostic".to_string(),
            group.category.clone(),
            group.stored_page_count.to_string(),
            group.url_count.to_string(),
            "0".to_string(),
            group.note.clone(),
            segment_summary(group),
        ]);
    }
    format!(
        "group={} pages={} chunks={} urls={} edges={} actionable={}\n{}",
        report.group,
        report.page_count,
        report.chunk_count,
        report.crawl_url_count,
        report.discovered_count,
        report.actionable_count,
        table
    )
}

#[cfg(feature = "surrealdb")]
fn priority(score: u32) -> &'static str {
    if score >= 80 {
        "high"
    } else if score >= 60 {
        "medium"
    } else {
        "low"
    }
}

#[cfg(feature = "surrealdb")]
fn rules_text(rules: &[String]) -> String {
    if rules.is_empty() {
        "—".to_string()
    } else {
        rules.join(", ")
    }
}

#[cfg(feature = "surrealdb")]
fn segment_summary(group: &vibeeye_app::db::audit::AuditGroup) -> String {
    let shown: Vec<String> = group
        .segments
        .iter()
        .take(3)
        .map(|segment| format!("{} ({})", segment.label, segment.url_count))
        .collect();
    let remainder = group.segments.len().saturating_sub(3);
    if remainder == 0 {
        shown.join("; ")
    } else {
        format!("{}; +{} more", shown.join("; "), remainder)
    }
}

#[cfg(feature = "surrealdb")]
fn markdown_cell(value: &str) -> String {
    value.replace('|', "\\|").replace('\n', " ")
}

#[cfg(feature = "surrealdb")]
async fn db_retry_urls(
    client: &vibeeye_app::db::DbClient,
    group: &str,
    category: &str,
    limit: usize,
    output: Option<PathBuf>,
) -> Result<()> {
    let rows = vibeeye_app::db::retry::retry_urls(client, group, category, limit).await?;
    let mut text = rows
        .iter()
        .map(|row| row.url.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    if let Some(path) = output {
        std::fs::write(&path, text)?;
    } else {
        print!("{text}");
    }
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_reindex(client: &vibeeye_app::db::DbClient, group: &str, url: &str) -> Result<()> {
    client.mark_page_for_reindex(group, url).await?;
    println!("Marked page for reindex: {url}");
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_prune_attempts(
    client: &vibeeye_app::db::DbClient,
    group: &str,
    older_than_days: i64,
    yes: bool,
) -> Result<()> {
    if !yes {
        return Err(anyhow::anyhow!(
            "pruning attempt history is destructive; pass --yes to confirm"
        ));
    }
    let removed = client.prune_crawl_attempts(group, older_than_days).await?;
    println!("Pruned {removed} crawl attempts from group: {group}");
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_query(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    format: OutputFormat,
) -> Result<()> {
    let results = client.bm25_search(group.as_deref(), &query, limit).await?;
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(all(feature = "surrealdb", feature = "embeddings"))]
async fn db_vector(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    format: OutputFormat,
) -> Result<()> {
    let results = client
        .vector_search_text(group.as_deref(), &query, limit)
        .await?;
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(all(feature = "surrealdb", feature = "embeddings"))]
async fn db_hybrid(
    client: &vibeeye_app::db::DbClient,
    query: String,
    group: Option<String>,
    limit: usize,
    bm25_limit: usize,
    mode: String,
    format: OutputFormat,
) -> Result<()> {
    let mode: vibeeye_app::db::HybridMode = mode.parse().map_err(|e: String| anyhow::anyhow!(e))?;
    let results = client
        .hybrid_search_text(group.as_deref(), &query, mode, bm25_limit, limit)
        .await?;
    println!("{}", format_value(&serde_json::to_value(&results)?, format));
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_reset(client: &vibeeye_app::db::DbClient, group: &str) -> Result<()> {
    client.reset_group(group).await?;
    println!("Reset group: {}", group);
    Ok(())
}

#[cfg(feature = "surrealdb")]
async fn db_reset_all(client: &vibeeye_app::db::DbClient, yes: bool) -> Result<()> {
    if !yes {
        return Err(anyhow::anyhow!(
            "db reset-all is destructive; pass --yes to confirm"
        ));
    }
    client.reset_all().await?;
    println!("Reset all groups");
    Ok(())
}

#[cfg(all(test, feature = "surrealdb"))]
mod db_tests {
    use super::*;
    use vibeeye_app::db::DbClient;

    async fn setup_db() -> Result<DbClient> {
        let db = DbClient::connect_mem().await?;
        db.use_ns_db("vibeeye", "crawl").await?;
        db.bootstrap().await?;
        Ok(db)
    }

    #[tokio::test]
    async fn test_db_list_empty() -> Result<()> {
        let client = setup_db().await?;
        db_list(&client).await?;
        Ok(())
    }

    #[tokio::test]
    async fn test_db_status_empty() -> Result<()> {
        let client = setup_db().await?;
        db_status(&client, "test-group").await?;
        Ok(())
    }

    #[tokio::test]
    async fn test_db_reset_nonexistent() -> Result<()> {
        let client = setup_db().await?;
        db_reset(&client, "nonexistent").await?;
        Ok(())
    }

    #[tokio::test]
    async fn test_db_reset_all_requires_confirmation() -> Result<()> {
        let client = setup_db().await?;
        let error = db_reset_all(&client, false)
            .await
            .expect_err("reset-all must require confirmation");
        assert!(error.to_string().contains("--yes"));
        Ok(())
    }

    #[tokio::test]
    async fn test_db_reset_all_empty() -> Result<()> {
        let client = setup_db().await?;
        db_reset_all(&client, true).await?;
        Ok(())
    }

    #[tokio::test]
    async fn test_export_command_single_group() -> Result<()> {
        let client = setup_db().await?;
        let mut buf = Vec::new();
        // Empty/unknown groups are an error, not a silent empty file.
        let err = vibeeye_app::db::export::export_group(&client, "test", &mut buf).await;
        assert!(err.is_err(), "exporting a group with no pages must fail");
        Ok(())
    }
}
