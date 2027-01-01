use sqlx::{Acquire, Executor};

use crate::config::PostgresConfig;

use super::postgres::{
    DatabaseError, connect_pool, map_sqlx_error, verify_schema_compatibility_on,
};

const MIGRATION_LOCK: i64 = 86_302_003;

static INSTALL: std::sync::LazyLock<Option<String>> = std::sync::LazyLock::new(|| {
    // CHECK constraints need the immutable validators. SQL functions need the
    // tables, and two views and all triggers need the application functions.
    let (validators, functions) =
        include_str!("../../db/003_function_postgres.sql").split_once("-- @application")?;
    let (tables, views) =
        include_str!("../../db/001_schema_postgres.sql").split_once("-- @views")?;
    let triggers = include_str!("../../db/002_trigger_postgres.sql");
    let seed = include_str!("../../db/004_insert_postgres.sql").replace(
        "__LEGAL_SEED__",
        include_str!("../../db/005_legal_seed.json"),
    );
    Some([validators, tables, functions, views, triggers, &seed].join("\n"))
});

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
        // Never repair indexes on an unknown or incomplete schema.
        verify_schema_compatibility_on(connection).await?;
        verify_current_schema(connection).await?;
        super::query_indexes::apply(connection).await?;
    }
    let mut tx = connection.begin().await.map_err(map_sqlx_error)?;
    if !populated {
        tx.execute("SET LOCAL histae.seed_fake_users = 'off'")
            .await
            .map_err(map_sqlx_error)?;
        if let Some(data) = catalog {
            sqlx::query("SELECT set_config('histae.legal_import', $1, true)")
                .bind(data)
                .execute(&mut *tx)
                .await
                .map_err(map_sqlx_error)?;
        }
        let sql = INSTALL
            .as_deref()
            .ok_or(DatabaseError::SchemaObjectsMissing)?;
        tx.execute(sqlx::raw_sql(sql))
            .await
            .map_err(map_sqlx_error)?;
        verify_baseline(&mut tx).await?;
    } else {
        retire_legacy_history(&mut tx).await?;
    }
    verify_schema_compatibility_on(&mut tx).await?;
    verify_current_schema(&mut tx).await?;
    tx.commit().await.map_err(map_sqlx_error)?;
    Ok(u32::from(!populated))
}

// A database initialized by the previous release can have three distinct
// histories. Only retire that exact metadata after verifying the live schema.
async fn retire_legacy_history(connection: &mut sqlx::PgConnection) -> Result<(), DatabaseError> {
    let present: bool =
        sqlx::query_scalar("SELECT to_regclass('public.histae_migration') IS NOT NULL")
            .fetch_one(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
    if !present {
        return Ok(());
    }
    connection
        .execute("LOCK TABLE public.histae_migration IN ACCESS EXCLUSIVE MODE")
        .await
        .map_err(map_sqlx_error)?;
    // SHA-256 of ordered version:checksum pairs, for a fresh 017, consolidated
    // 016 + 017 and historical 001..016 + 017 respectively. Dates vary by install.
    let known: bool = sqlx::query_scalar(
        "SELECT (SELECT array_agg(attname::text ORDER BY attnum) FROM pg_attribute
                   WHERE attrelid='public.histae_migration'::regclass
                     AND attnum>0 AND NOT attisdropped) = ARRAY['version','checksum','applied_at']
           AND NOT EXISTS (SELECT FROM pg_inherits WHERE inhparent='public.histae_migration'::regclass)
           AND count(*)=count(checksum) AND count(*)=count(version)
           AND bool_and(checksum ~ '^[0-9a-f]{64}$')
           AND COALESCE(encode(sha256(convert_to(string_agg(version::text || ':' || checksum,
                         ',' ORDER BY version),'UTF8')),'hex') IN (
             '91ac18100f9edc918ea2c4ac65211a4eb2c9644eb0e4e7ebabbb5b70be656356',
             '8d0a958cd8a34e6b9571e5d6b256caf224be744f92b962a17c4a16b74bd9d570',
             '3e6b42d9f292a7ff28c8a72386e7932997e655684787c9a842fe4ea9663bbbb5'
           ),false) FROM public.histae_migration",
    ).fetch_one(&mut *connection).await.map_err(map_sqlx_error)?;
    if !known {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    connection
        .execute("DROP TABLE public.histae_migration")
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

async fn verify_baseline(connection: &mut sqlx::PgConnection) -> Result<(), DatabaseError> {
    const EXPECTED: &[(&str, &str)] = &[
        (
            "columns",
            "d930b275162b95f67d181018051107bbdca7e535872fcf1692444e402d9ffad3",
        ),
        (
            "constraints",
            "0c554aef0ddf0ccf4addc326c480404a6c8d46aebd2654a7e4509905ad91110e",
        ),
        (
            "functions",
            "c58e0a2ed8e5cf94396862b1871cf2893372465f875e3fc545dc104509993eb8",
        ),
        (
            "indexes",
            "ffa516ab664b88a0f3a32a4830374093ef086f488c365640816a693315124b79",
        ),
        (
            "triggers",
            "46c424261d3bf9a8ce26045466c25a1867712e5776e0a9e55c1f9f09eddc2777",
        ),
        (
            "views",
            "efca70a512dfd4fd8b3ea73cf983acd2bcabf150f6248cbd7eb297e471b9ec45",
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
        if !actual.iter().any(|(k, d)| k == kind && d == digest) {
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
        "SELECT to_regclass('public.legal_publication') IS NOT NULL
       AND NOT EXISTS (
         SELECT FROM (VALUES
           ('match_init','chk_match_initiator'),
           ('content_moderation_case','chk_moderation_bio_owner'),
           ('content_moderation_case','fk_moderation_photo_owner'),
           ('content_moderation_case','fk_moderation_answer_owner'),
           ('photo_upload_request','fk_upload_photo_owner'),
           ('billing_store_subscription','fk_subscription_owner'),
           ('user_presence','chk_presence_pair'), ('user_presence','chk_presence_fresh'),
           ('user_presence','chk_presence_latitude'), ('user_presence','chk_presence_longitude')
         ) required(tbl, name)
         WHERE NOT EXISTS (SELECT FROM pg_constraint c
           WHERE c.conrelid=to_regclass('public.' || required.tbl)
             AND c.conname=required.name AND c.convalidated))
       AND NOT EXISTS (
         SELECT FROM (VALUES
           ('match_init','trg_keep_match_pair','fct_keep_match_pair()'),
           ('match_state','trg_live_match_state','fct_require_live_match()'),
           ('chat_message','trg_live_message','fct_require_live_match()'),
           ('continuation_reservation','trg_live_continuation_reservation','fct_require_live_match()')
         ) required(tbl, name, func)
         WHERE NOT EXISTS (SELECT FROM pg_trigger t
           WHERE t.tgrelid=to_regclass('public.' || required.tbl) AND t.tgname=required.name
             AND t.tgenabled='O' AND t.tgfoid=to_regprocedure('public.' || required.func)))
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
       AND NOT has_table_privilege('histae_app','public.legal_publication','INSERT,UPDATE,DELETE,TRUNCATE')
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_confirm_publication(text,text,boolean)'),'EXECUTE')")
        .fetch_one(connection).await.map_err(map_sqlx_error)?;
    if !ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    Ok(())
}
