//! Database commands: query/search, import/export, reset.

#[cfg(any(feature = "surrealdb", feature = "embeddings"))]
use anyhow::Result;
#[cfg(feature = "embeddings")]
use std::path::PathBuf;

#[cfg(feature = "surrealdb")]
use crate::cli::{DbCommands, OutputFormat};
#[cfg(feature = "surrealdb")]
use crate::format::format_value;

#[cfg(feature = "embeddings")]
pub(super) async fn import_command(source: PathBuf, group: String) -> Result<()> {
    use vibeeye_app::db::DbClient;

    let client = DbClient::connect_default().await?;

    let source = if source.extension().and_then(|e| e.to_str()) == Some("surql") {
        vibeeye_app::db::import::ImportSource::SurqlFile(&source)
    } else if source.join("manifest.json").exists() {
        vibeeye_app::db::import::ImportSource::OutputDirectory(&source)
    } else {
        vibeeye_app::db::import::ImportSource::TextDirectory(&source)
    };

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
        DbCommands::ResetAll => db_reset_all(&client).await,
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
async fn db_reset_all(client: &vibeeye_app::db::DbClient) -> Result<()> {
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
    async fn test_db_reset_all_empty() -> Result<()> {
        let client = setup_db().await?;
        db_reset_all(&client).await?;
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
