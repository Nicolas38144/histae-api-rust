use super::{ConfigError, EnvironmentSource, types::*, validation::*};
use std::path::PathBuf;

// Budget for three APIs, one outbox and one maintenance process on the
// bundled server. Dedicated advisory-lock sessions are counted separately.
const MAIN_POOL_LIMIT: u32 = 12;

pub(super) fn load(
    source: &EnvironmentSource,
    environment: Environment,
) -> Result<PostgresConfig, ConfigError> {
    // Keep accepting legacy values (API 30, workers 20) without exceeding
    // the budget on deployments that still supply those environment variables.
    let max_connections = match source.value("POSTGRES_POOL_MAX")?.as_deref() {
        None | Some("") => MAIN_POOL_LIMIT,
        Some(value) => (integer(value, "POSTGRES_POOL_MAX", 1, 200)? as u32).min(MAIN_POOL_LIMIT),
    };
    let postgres = PostgresConfig {
        host: source.required("POSTGRES_HOST")?,
        port: integer(
            &source.or("POSTGRES_PORT", "5432")?,
            "POSTGRES_PORT",
            1,
            65_535,
        )? as u16,
        user: source.required("POSTGRES_USER")?,
        password: SecretString::new(source.required("POSTGRES_PASSWORD")?),
        database: source.required("POSTGRES_DB")?,
        tls: match source.or("POSTGRES_SSLMODE", "disable")?.as_str() {
            "disable" => false,
            "require" | "verify-ca" | "verify-full" => true,
            _ => return Err(ConfigError::invalid("POSTGRES_SSLMODE")),
        },
        max_connections,
        connect_timeout: duration(
            &source.or("POSTGRES_CONNECT_TIMEOUT", "5s")?,
            "POSTGRES_CONNECT_TIMEOUT",
        )?,
        idle_timeout: duration(
            &source.or("POSTGRES_IDLE_TIMEOUT", "30s")?,
            "POSTGRES_IDLE_TIMEOUT",
        )?,
        statement_timeout: duration(
            &source.or("POSTGRES_STATEMENT_TIMEOUT", "15s")?,
            "POSTGRES_STATEMENT_TIMEOUT",
        )?,
        idle_transaction_timeout: duration(
            &source.or("POSTGRES_IDLE_TRANSACTION_TIMEOUT", "30s")?,
            "POSTGRES_IDLE_TRANSACTION_TIMEOUT",
        )?,
        application_name: "histae-api",
        root_certificate: source
            .value("NODE_EXTRA_CA_CERTS")?
            .filter(|value| !value.is_empty())
            .map(PathBuf::from),
    };
    if environment == Environment::Production && !postgres.tls {
        return Err(ConfigError::invalid("POSTGRES_SSLMODE"));
    }

    // PostgreSQL represents these GUCs as signed 32-bit milliseconds.
    for (name, value) in [
        ("POSTGRES_STATEMENT_TIMEOUT", postgres.statement_timeout),
        (
            "POSTGRES_IDLE_TRANSACTION_TIMEOUT",
            postgres.idle_transaction_timeout,
        ),
    ] {
        if i32::try_from(value.as_millis()).is_err() {
            return Err(ConfigError::invalid(name));
        }
    }
    Ok(postgres)
}
