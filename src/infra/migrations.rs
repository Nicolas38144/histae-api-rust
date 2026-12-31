use sqlx::{Acquire, Executor};

use crate::config::PostgresConfig;

use super::postgres::{
    DatabaseError, connect_pool, map_sqlx_error, verify_schema_compatibility_on,
};

const MIGRATION_LOCK: i64 = 86_302_003;
const SCHEMA: &str = include_str!("../../db/001_schema_postgres.sql");
const SEED: &str = include_str!("../../db/002_insert_postgres.sql");

pub async fn apply(config: &PostgresConfig) -> Result<u32, DatabaseError> {
    apply_with_catalog(config, None).await
}

pub async fn apply_with_catalog(
    config: &PostgresConfig,
    catalog: Option<&str>,
) -> Result<u32, DatabaseError> {
    let pool = connect_pool(config, 1, "histae-migrate").await?;
    let mut connection = pool.acquire().await.map_err(map_sqlx_error)?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    let result = apply_locked(&mut connection, catalog).await;
    let unlock = sqlx::query("SELECT pg_advisory_unlock($1)")
        .bind(MIGRATION_LOCK)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error);
    drop(connection);
    pool.close().await;
    match result {
        Ok(count) => unlock.map(|_| count),
        Err(error) => Err(error),
    }
}

async fn apply_locked(
    connection: &mut sqlx::PgConnection,
    catalog: Option<&str>,
) -> Result<u32, DatabaseError> {
    connection
        .execute("SET search_path=public,pg_catalog")
        .await
        .map_err(map_sqlx_error)?;
    let populated: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname = current_schema()
         AND c.relkind IN ('r', 'p', 'v', 'm', 'S', 'f')
         AND NOT EXISTS (SELECT 1 FROM pg_depend dependency
           WHERE dependency.classid = 'pg_class'::regclass AND dependency.objid = c.oid
             AND dependency.deptype = 'e'))",
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;

    if populated {
        verify_schema_compatibility_on(connection).await?;
    }
    let history: bool =
        sqlx::query_scalar("SELECT to_regclass('public.histae_migration') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
    // Keep the exact bytes used for migration checksums, including the baseline newline.
    static BASELINE: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| format!("{SCHEMA}\n{SEED}"));
    static LEGAL_CONTENT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        include_str!("../../db/012_legal_content.sql").replace(
            "__LEGAL_SEED__",
            include_str!("../../db/012_legal_seed.json"),
        )
    });
    let versions = [
        (1_i32, BASELINE.as_str()),
        (3, include_str!("../../db/003_consent_proof.sql")),
        (4, include_str!("../../db/004_realtime.sql")),
        (5, include_str!("../../db/005_consistency.sql")),
        (6, include_str!("../../db/006_legal_versions.sql")),
        (7, include_str!("../../db/007_legal_catalog.sql")),
        (8, include_str!("../../db/008_legal_review_reference.sql")),
        (9, include_str!("../../db/009_authorization.sql")),
        (10, include_str!("../../db/010_profile_lock.sql")),
        (11, include_str!("../../db/011_legal_archive.sql")),
        (12, LEGAL_CONTENT.as_str()),
        (13, include_str!("../../db/013_legal_dashboard.sql")),
        (14, include_str!("../../db/014_maintenance.sql")),
        (15, include_str!("../../db/015_retention_and_uploads.sql")),
        (16, include_str!("../../db/016_retention_locks.sql")),
    ];
    let applied = if history {
        sqlx::query_as::<_, (i32, String)>(
            "SELECT version,checksum FROM public.histae_migration ORDER BY version",
        )
        .fetch_all(&mut *connection)
        .await
        .map_err(map_sqlx_error)?
    } else {
        Vec::new()
    };
    if (history && applied.is_empty())
        || applied.len() > versions.len()
        || applied
            .iter()
            .zip(&versions)
            .any(|((version, digest), (expected, sql))| {
                version != expected || digest != &super::crypto::sha256_hex(sql.as_bytes())
            })
    {
        tracing::error!(target: "histae", event_code = "migration_history_mismatch");
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    if populated && !history {
        // Reject unknown base objects before making non-transactional index
        // repairs. Preview the supported retention upgrade without persisting it.
        let mut preview = connection.begin().await.map_err(map_sqlx_error)?;
        prepare_legacy_retention(&mut preview).await?;
        verify_baseline(&mut preview, false).await?;
        preview.rollback().await.map_err(map_sqlx_error)?;
    }
    if populated {
        // Repair concurrent builds independently of the transactional ledger.
        super::query_indexes::apply(connection).await?;
    }
    let mut tx = connection.begin().await.map_err(map_sqlx_error)?;
    if !populated {
        tx.execute("SET LOCAL histae.seed_fake_users = 'off'")
            .await
            .map_err(map_sqlx_error)?;
        tx.execute(sqlx::raw_sql(SCHEMA))
            .await
            .map_err(map_sqlx_error)?;
        tx.execute(sqlx::raw_sql(SEED))
            .await
            .map_err(map_sqlx_error)?;
    } else if !history {
        prepare_legacy_retention(&mut tx).await?;
    }
    if !history {
        verify_baseline(&mut tx, true).await?;
        tx.execute(sqlx::raw_sql(
            "CREATE TABLE public.histae_migration (
          version integer PRIMARY KEY, checksum text NOT NULL,
          applied_at timestamptz NOT NULL DEFAULT clock_timestamp());
          REVOKE ALL ON public.histae_migration FROM PUBLIC, histae_app, histae_outbox,
              histae_maintenance,histae_phone_sync;",
        ))
        .await
        .map_err(map_sqlx_error)?;
    }
    for (version, sql) in versions.iter().skip(applied.len()) {
        if *version == 7
            && let Some(data) = catalog
        {
            sqlx::query("SELECT set_config('histae.legal_import', $1, true)")
                .bind(data)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        if *version != 1 {
            tx.execute(sqlx::raw_sql(*sql))
                .await
                .map_err(map_sqlx_error)?;
        }
        sqlx::query("INSERT INTO public.histae_migration(version,checksum) VALUES($1,$2)")
            .bind(version)
            .bind(super::crypto::sha256_hex(sql.as_bytes()))
            .execute(&mut *tx)
            .await
            .map_err(map_sqlx_error)?;
    }
    verify_schema_compatibility_on(&mut tx).await?;
    verify_current_schema(&mut tx).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(u32::from(!populated))
}

async fn prepare_legacy_retention(
    connection: &mut sqlx::PgConnection,
) -> Result<(), DatabaseError> {
    let installed: bool = sqlx::query_scalar("SELECT to_regprocedure('public.fct_run_privacy_retention(timestamptz,bigint,integer,integer)') IS NOT NULL")
            .fetch_one(&mut *connection).await.map_err(map_sqlx_error)?;
    if !installed {
        connection
            .execute(sqlx::raw_sql(include_str!(
                "../../db/legacy_location_retention.sql"
            )))
            .await
            .map_err(map_sqlx_error)?;
    }
    Ok(())
}

async fn verify_baseline(
    connection: &mut sqlx::PgConnection,
    include_indexes: bool,
) -> Result<(), DatabaseError> {
    const EXPECTED: &[(&str, &str)] = &[
        (
            "columns",
            "05799c1a1fe5a7245a8958fbe836f47be8abae8615a5e110a2b6b96cf21cb09f",
        ),
        (
            "constraints",
            "240779581b2c1798b1df648b7151c0a1e649a61f68eb504f226da738e291f5a5",
        ),
        (
            "functions",
            "fc6f645594ca0d162360353c9d34f8d0e2cf69b379d25329c33b1f76618021c4",
        ),
        (
            "indexes",
            "a728f3d80137a66841fa617ffc417bdeb2903d7209181b7271d3f1645a6c259d",
        ),
        (
            "triggers",
            "49b88673726ab051060b3798e7784e9755729c886c03af4cee09081fd16bda1e",
        ),
        (
            "views",
            "1d0722f42a464d12b78bd13b4384a7f14f403a635458004e7fd2bccc3e6e144c",
        ),
    ];
    connection
        .execute("SET LOCAL search_path=public,pg_catalog")
        .await
        .map_err(map_sqlx_error)?;
    let actual =
        sqlx::query_as::<_, (String, String)>(include_str!("../../db/baseline_catalog.sql"))
            .fetch_all(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
    for &(kind, digest) in EXPECTED {
        if kind == "indexes" && !include_indexes {
            continue;
        }
        // PostgreSQL 18 flattens the leading BETWEEN into two AND terms
        // during pg_dump/pg_restore. Only accept the two verified whole-group
        // fingerprints, never a partial match or a rewritten SQL expression.
        let restored = match kind {
            // admin_webauthn_credential credential_id length check.
            "constraints" => "55816a6a7db59e926e4fbaabee4640b7ef0d4a4b926c5f605288d8cf38487848",
            // idx_user_presence_discovery_geography latitude predicate.
            "indexes" => "7aedd95c6f35d15046106f2956e31a8a2a81163348a5e9c02fca7d5d4ac3d2de",
            _ => digest,
        };
        if !actual
            .iter()
            .any(|(k, d)| k == kind && (d == digest || d == restored))
        {
            tracing::error!(target: "histae", event_code = "migration_baseline_mismatch", category = kind);
            return Err(DatabaseError::SchemaObjectsMissing);
        }
    }
    let valid: bool = sqlx::query_scalar(
        "SELECT
        (SELECT count(*)=4 FROM pg_extension WHERE extname IN ('pgcrypto','uuid-ossp','pg_trgm','postgis'))
        AND (SELECT count(*)=2 FROM subscription_plan WHERE code IN ('free','premium'))
        AND (SELECT count(*)=8 FROM subscription_plan_feature WHERE plan_code IN ('free','premium'))
        AND (SELECT count(*)=4 FROM pg_roles WHERE rolname IN
          ('histae_app','histae_outbox','histae_maintenance','histae_phone_sync')
          AND NOT (rolsuper OR rolcreaterole OR rolcreatedb OR rolbypassrls OR rolreplication))
        AND (current_user <> 'histae_migrate' OR
          (has_table_privilege('histae_app','public.user_account','SELECT')
          AND NOT has_schema_privilege('histae_app','public','CREATE')
          AND NOT has_table_privilege('histae_outbox','public.user_account','DELETE')))")
        .fetch_one(connection).await.map_err(map_sqlx_error)?;
    if !valid {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    Ok(())
}

pub(super) async fn verify_current_schema(
    connection: &mut sqlx::PgConnection,
) -> Result<(), DatabaseError> {
    let ready: bool = sqlx::query_scalar(
        "SELECT to_regclass('public.legal_publication') IS NOT NULL AND to_regclass('public.histae_migration') IS NOT NULL
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.user_consent'::regclass
           AND attname='document_confirmed' AND attnotnull AND NOT attisdropped)
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.legal_publication'::regclass
           AND attname='require_explicit' AND attnotnull AND NOT attisdropped)
       AND (SELECT count(*)=3 FROM pg_trigger WHERE tgenabled='O'
          AND tgfoid=to_regprocedure('public.fct_invalidate_subscription()'))
       AND EXISTS(SELECT FROM pg_trigger WHERE tgenabled='O'
          AND tgrelid='public.outbox_event'::regclass AND tgfoid=to_regprocedure('public.fct_mark_realtime_loss()'))
       AND has_table_privilege('histae_app','public.realtime_loss','SELECT')
       AND NOT has_table_privilege('histae_app','public.realtime_loss','INSERT,UPDATE,DELETE,TRUNCATE')
       AND EXISTS(SELECT FROM pg_trigger WHERE tgenabled='O'
          AND tgrelid='public.user_profile'::regclass AND tgfoid=to_regprocedure('public.fct_keep_sex_lock()'))
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.user_profile'::regclass
          AND attname='identity_revision' AND attnotnull AND NOT attisdropped)
       AND EXISTS(SELECT FROM pg_constraint WHERE conrelid='public.photo_upload_request'::regclass
          AND conname='photo_upload_request_status_check' AND pg_get_constraintdef(oid) LIKE '%retryable%')
       AND to_regprocedure('public.fct_schedule_store_reconciliation(boolean,boolean)') IS NOT NULL
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.maintenance_job_status'::regclass
          AND attname='failed_count' AND attnotnull AND NOT attisdropped)
       AND to_regclass('public.legal_current') IS NOT NULL
       AND to_regclass('public.legal_draft') IS NOT NULL
       AND to_regclass('public.legal_edition') IS NOT NULL
       AND NOT has_table_privilege('histae_app','public.legal_draft','SELECT,INSERT,UPDATE,DELETE,TRUNCATE')
       AND NOT has_table_privilege('histae_app','public.legal_edition','INSERT,UPDATE,DELETE,TRUNCATE')
       AND to_regclass('public.legal_translation') IS NOT NULL
       AND EXISTS(SELECT FROM pg_trigger WHERE tgenabled='O'
          AND tgrelid=to_regclass('public.legal_translation') AND tgfoid=to_regprocedure('public.fct_protect_translation()'))
       AND has_table_privilege('histae_app','public.legal_translation','SELECT')
       AND NOT has_table_privilege('histae_app','public.legal_translation','INSERT,UPDATE,DELETE,TRUNCATE')
       AND to_regclass('public.discovery_mandatory_consent') IS NOT NULL
       AND to_regclass('public.legal_mode_history') IS NOT NULL
       AND NOT has_table_privilege('histae_app','public.legal_mode_history','SELECT,INSERT,UPDATE,DELETE,TRUNCATE')
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_admin_guard(uuid,uuid,uuid,text,bigint)'),'EXECUTE')
       AND coalesce(has_function_privilege('histae_app',to_regprocedure('public.fct_legal_overview(uuid,uuid,uuid)'),'EXECUTE'),false)
       AND coalesce(has_function_privilege('histae_app',to_regprocedure('public.fct_legal_document_history(uuid,uuid,uuid,text,text,text,integer)'),'EXECUTE'),false)
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_legal_history(uuid,uuid,uuid,boolean,text,integer)'),'EXECUTE')
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_change_legal_mode(uuid,uuid,uuid,bigint,text,text,boolean,boolean,text,boolean)'),'EXECUTE')
       AND to_regclass('public.legal_review_reference_history') IS NOT NULL
       AND NOT has_table_privilege('histae_app','public.legal_review_reference_history','SELECT,INSERT,UPDATE,DELETE,TRUNCATE')
       AND has_function_privilege('histae_app',to_regprocedure(
          'public.fct_update_legal_review_reference(uuid,uuid,uuid,bigint,text,text,text,text)'),'EXECUTE')
       AND to_regclass('public.legal_publication_history') IS NOT NULL
       AND NOT has_table_privilege('histae_app','public.legal_publication_history','SELECT,INSERT,UPDATE,DELETE,TRUNCATE')
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.legal_publication'::regclass
           AND attname='review_reference' AND atttypid='text'::regtype AND NOT attisdropped)
       AND EXISTS(SELECT FROM pg_attribute WHERE attrelid='public.legal_publication'::regclass
           AND attname='document_date' AND atttypid='date'::regtype AND NOT attisdropped)
       AND to_regprocedure('public.fct_legal_version(text)') IS NOT NULL
       AND to_regprocedure('public.fct_published_onboarding_current(uuid)') IS NOT NULL
       AND to_regprocedure('public.fct_lock_publications()') IS NOT NULL
       AND has_function_privilege('histae_app',to_regprocedure(
          'public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,date,text)'),'EXECUTE')
       AND to_regprocedure('public.fct_confirm_publication(text,text,boolean)') IS NOT NULL
       AND (SELECT count(*)=5 FROM pg_trigger WHERE tgenabled='O'
          AND tgfoid=to_regprocedure('public.fct_invalidate_conversations()'))
       AND to_regprocedure('public.fct_run_privacy_retention(timestamptz,bigint,integer,integer)') IS NOT NULL
       AND NOT has_table_privilege('histae_app','public.histae_migration','INSERT,UPDATE,DELETE,TRUNCATE')
       AND NOT has_table_privilege('histae_app','public.legal_publication','INSERT,UPDATE,DELETE,TRUNCATE')
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_confirm_publication(text,text,boolean)'),'EXECUTE')")
        .fetch_one(connection).await.map_err(map_sqlx_error)?;
    if !ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    Ok(())
}
