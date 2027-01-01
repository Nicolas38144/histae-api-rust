use sqlx::{Acquire, Executor};

use crate::config::PostgresConfig;

use super::postgres::{
    DatabaseError, connect_pool, map_sqlx_error, verify_schema_compatibility_on,
};

const MIGRATION_LOCK: i64 = 86_302_003;
const CURRENT_VERSION: i32 = 17;
const CONSOLIDATED_016: &str = "c8f1a6969423bd3f68445cc5d3f04d44382e5d93f71fd0bfe76ccdd85f28364d";

// Original SHA-256 values from the complete pre-consolidation ledger. Version 1
// included the seed, so there was never a separate row for version 2.
const LEGACY_HISTORY: &[(i32, &str)] = &[
    (
        1,
        "4a365e4664fb2a9c165a6c0910eb795051551274ece6d86c9a76740de6404220",
    ),
    (
        3,
        "ed6956958f07710a616abd146ed514863d6b9c033275434eda3761cc33605a20",
    ),
    (
        4,
        "daff16c0d54fa1848b7eb7ce1981c2be74d6f46975a6bd4f1aa72c69f3a4cc43",
    ),
    (
        5,
        "c5b1a5b2f364ce1c2dc183fd6052b92fdba334e45e987eed570ba9a77f024d09",
    ),
    (
        6,
        "78b054b6c9c7ecb06d39c2336a962b1669083da82cc8cfb2bc368d4045d311cd",
    ),
    (
        7,
        "a8070d8ca2d4d82f90faa6ed0081c5f4402d927db8e94fa8f57f49cbbdbf1cff",
    ),
    (
        8,
        "1c4632ab350091076784b82794611a427cb307af570b9e8322aa874a6c64bee9",
    ),
    (
        9,
        "1b77a337af32f9cd88c6b9f2e7e40ddecf7b154d0d6382d1d48d8d0559e86deb",
    ),
    (
        10,
        "dec7023165e4f457dffe1750e01b9c062bbef028a3ab91aa39815d1bd350b7dd",
    ),
    (
        11,
        "9d4992dfa2a92a67caa79485a86358d383c91835773de363f463ce490d50cc72",
    ),
    (
        12,
        "0ea1c479dd593c991a6a6fd92cdee384c9415909b68aabbeb6a53a7c7018de3f",
    ),
    (
        13,
        "86e17dc27dc9fcebb2bdedf74729dc5b41631838337879245f3be7e6427abe5a",
    ),
    (
        14,
        "ef330dd48f3680da74cd6b5697b22f6b1beff5fdb36df9996279ba92e9ee6ca2",
    ),
    (
        15,
        "3b1492717efa899a258e873300762b3c52078819972dc1755774ea579f3eb0ca",
    ),
    (
        16,
        "072879fb236ba80170f25272da3b41496e8b079225def86ea0fb7422b67e1f31",
    ),
];

struct Migration {
    install: String,
    upgrade: String,
}

static MIGRATION: std::sync::LazyLock<Option<Migration>> = std::sync::LazyLock::new(|| {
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
    // Share the changed trigger definitions with fresh installations.
    let (guards, _) = functions.split_once("-- @end-017")?;
    let (bindings, _) = triggers.split_once("-- @end-017")?;
    Some(Migration {
        install: [validators, tables, functions, views, triggers, &seed].join("\n"),
        upgrade: [include_str!("../../db/017_integrity.sql"), guards, bindings].join("\n"),
    })
});

fn is_version_16(rows: &[(i32, String)]) -> bool {
    matches!(rows, [(16, hash)] if hash == CONSOLIDATED_016)
        || rows
            .iter()
            .map(|(v, hash)| (*v, hash.as_str()))
            .eq(LEGACY_HISTORY.iter().copied())
}

impl Migration {
    // An existing database must have either a complete 016 prefix or a fresh
    // 017 installation. A truncated upgrade must never look like an install.
    fn pending(&self, rows: &[(i32, String)]) -> Result<Option<&str>, DatabaseError> {
        if is_version_16(rows) {
            return Ok(Some(&self.upgrade));
        }
        let sql = match rows {
            [(CURRENT_VERSION, _)] => &self.install,
            [prefix @ .., (CURRENT_VERSION, _)] if is_version_16(prefix) => &self.upgrade,
            _ => return Err(DatabaseError::SchemaObjectsMissing),
        };
        if rows
            .last()
            .is_some_and(|(_, hash)| *hash == super::crypto::sha256_hex(sql.as_bytes()))
        {
            Ok(None)
        } else {
            Err(DatabaseError::SchemaObjectsMissing)
        }
    }
}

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
    let migration = MIGRATION
        .as_ref()
        .ok_or(DatabaseError::SchemaObjectsMissing)?;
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

    let pending = if populated {
        verify_schema_compatibility_on(connection).await?;
        let history: bool =
            sqlx::query_scalar("SELECT to_regclass('public.histae_migration') IS NOT NULL")
                .fetch_one(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
        if !history {
            return Err(DatabaseError::SchemaObjectsMissing);
        }
        let applied = sqlx::query_as::<_, (i32, String)>(
            "SELECT version,checksum FROM public.histae_migration ORDER BY version",
        )
        .fetch_all(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
        let pending = migration.pending(&applied).inspect_err(|_| {
            tracing::error!(target: "histae", event_code = "migration_history_mismatch");
        })?;
        // Repair concurrent builds only after validating the complete ledger.
        super::query_indexes::apply(connection).await?;
        pending
    } else {
        Some(migration.install.as_str())
    };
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
    }
    if let Some(sql) = pending {
        tx.execute(sqlx::raw_sql(sql))
            .await
            .map_err(map_sqlx_error)?;
        if !populated {
            verify_baseline(&mut tx).await?;
        }
        sqlx::query("INSERT INTO public.histae_migration(version,checksum) VALUES($1,$2)")
            .bind(CURRENT_VERSION)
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
        "SELECT to_regclass('public.legal_publication') IS NOT NULL AND to_regclass('public.histae_migration') IS NOT NULL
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
       AND NOT has_table_privilege('histae_app','public.histae_migration','INSERT,UPDATE,DELETE,TRUNCATE')
       AND NOT has_table_privilege('histae_app','public.legal_publication','INSERT,UPDATE,DELETE,TRUNCATE')
       AND has_function_privilege('histae_app',to_regprocedure('public.fct_confirm_publication(text,text,boolean)'),'EXECUTE')")
        .fetch_one(connection).await.map_err(map_sqlx_error)?;
    if !ready {
        return Err(DatabaseError::SchemaObjectsMissing);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_ledgers_are_accepted() {
        let migration = MIGRATION.as_ref().expect("embedded SQL sections");
        let install = super::super::crypto::sha256_hex(migration.install.as_bytes());
        let upgrade = super::super::crypto::sha256_hex(migration.upgrade.as_bytes());
        let legacy: Vec<_> = LEGACY_HISTORY
            .iter()
            .map(|&(v, h)| (v, h.to_owned()))
            .collect();
        assert!(migration.pending(&[]).is_err());
        assert!(migration.pending(&legacy[..legacy.len() - 1]).is_err());
        assert!(
            migration
                .pending(&[(17, install.clone())])
                .unwrap()
                .is_none()
        );
        assert!(migration.pending(&[(17, upgrade.clone())]).is_err());
        for mut history in [legacy, vec![(16, CONSOLIDATED_016.to_owned())]] {
            assert_eq!(
                migration.pending(&history).unwrap(),
                Some(migration.upgrade.as_str())
            );
            history.push((17, install.clone()));
            assert!(migration.pending(&history).is_err());
            history.pop();
            history.push((17, upgrade.clone()));
            assert!(migration.pending(&history).unwrap().is_none());
            history.push((18, upgrade.clone()));
            assert!(migration.pending(&history).is_err());
            history.pop();
            history[0].1.clear();
            assert!(migration.pending(&history).is_err());
        }
    }
}
