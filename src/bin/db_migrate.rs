use std::{io::Read, process::ExitCode};

use histae_api_rust::config::MigrationConfig;
use histae_api_rust::infra::migrations;
use histae_api_rust::operations::logging::{self, SafeLogValue};

fn main() -> ExitCode {
    histae_api_rust::app::run_binary(start())
}

async fn start() -> ExitCode {
    if logging::init().is_err() {
        return ExitCode::FAILURE;
    }
    let mut config = match MigrationConfig::from_env() {
        Ok(config) => config,
        Err(error) => {
            let _ = logging::error("postgres_migration_failed", Some(error.safe_code()));
            return ExitCode::FAILURE;
        }
    };
    // The DDL pool closes before the sequential key binding phase.
    config.postgres.max_connections = 1;
    let catalog = match std::env::args_os().skip(1).collect::<Vec<_>>().as_slice() {
        [] => None,
        [flag] if flag == "--legal-import" => {
            let mut input = String::new();
            if std::io::stdin()
                .take(16385)
                .read_to_string(&mut input)
                .is_err()
                || input.len() > 16384
                || input.trim().is_empty()
            {
                histae_api_rust::app::diagnostic("Missing or invalid legal snapshot");
                return ExitCode::FAILURE;
            }
            Some(input)
        }
        _ => {
            histae_api_rust::app::diagnostic("Usage: db-migrate [--legal-import < catalog.json]");
            return ExitCode::FAILURE;
        }
    };
    match migrations::apply_with_catalog(&config.postgres, catalog.as_deref()).await {
        Ok(count) => {
            let database =
                match histae_api_rust::infra::postgres::Database::connect(&config.postgres).await {
                    Ok(database) => database,
                    Err(error) => {
                        let _ =
                            logging::error("postgres_migration_failed", Some(error.safe_code()));
                        return ExitCode::FAILURE;
                    }
                };
            let binding = histae_api_rust::identity::mobile::phone_blocklist::pg::initialize_key(
                &database,
                &config.phone_hash_key,
            )
            .await;
            database.close().await;
            if let Err(error) = binding {
                let _ = logging::error("postgres_migration_failed", Some(error.safe_code()));
                return ExitCode::FAILURE;
            }

            let _ = logging::info(
                "postgres_migration_completed",
                &[("processed_count", SafeLogValue::Integer(i64::from(count)))],
            );
            ExitCode::SUCCESS
        }
        Err(error) => {
            let _ = logging::error("postgres_migration_failed", Some(error.safe_code()));
            ExitCode::FAILURE
        }
    }
}
