use super::{StoreAccount, StoreError, StoreJob, StoreProvider, StoreSnapshot};
use crate::config::SecretString;
use crate::infra::{
    crypto::{open_secret, seal_secret, sha256_hex},
    postgres::{Database, map_sqlx_error},
};
use sqlx::Row;
use time::OffsetDateTime;
use uuid::Uuid;

const OBSERVED_AT_SQL: &str = r#"
SELECT clock_timestamp()
"#;

const UPSERT_ACCOUNT_SQL: &str = r#"
INSERT INTO billing_store_account(id, user_id, google_account_id) SELECT $1, user_id, $3
FROM user_account WHERE user_id=$2 AND deleted_at IS NULL AND NOT is_banned ON
CONFLICT(user_id) DO UPDATE SET user_id=EXCLUDED.user_id RETURNING id, google_account_id
"#;

const PURCHASE_BUSY_SQL: &str = r#"
SELECT EXISTS(SELECT 1 FROM effective_user_subscription WHERE user_id=$1 AND
access_granted) OR EXISTS(SELECT 1 FROM billing_store_subscription WHERE user_id=$1 AND
status IN ('pending', 'active', 'grace_period', 'past_due', 'on_hold', 'paused'))
"#;

const OWNER_SQL: &str = r#"
SELECT user_id FROM billing_store_account WHERE CASE WHEN $1='app_store' THEN id::text=$2
ELSE google_account_id=$2 END
"#;

const LOCK_OWNER_SQL: &str = r#"
SELECT * FROM fct_lock_live_account($1, true)
"#;

const LOCK_ACCOUNT_SQL: &str = r#"
SELECT * FROM fct_lock_billing_store_account($1)
"#;

const LINKED_OWNER_CONFLICT_SQL: &str = r#"
SELECT EXISTS(SELECT 1 FROM billing_store_subscription WHERE provider='google_play' AND
environment=$1 AND original_id=$2 AND account_id<>$3)
"#;

const APPLY_SUBSCRIPTION_SQL: &str = r#"
INSERT INTO billing_store_subscription(user_id, account_id, provider, original_id,
reference_encrypted, environment, product_id, base_plan_id, transaction_id,
billing_period, status, starts_at, expires_at, auto_renew, acknowledged, verified_at,
next_check_at) VALUES($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15,
$16, $16+interval '6 hours') ON CONFLICT(provider, environment, original_id) DO UPDATE SET
reference_encrypted=EXCLUDED.reference_encrypted, product_id=EXCLUDED.product_id,
base_plan_id=EXCLUDED.base_plan_id, transaction_id=EXCLUDED.transaction_id,
billing_period=EXCLUDED.billing_period, status=EXCLUDED.status,
starts_at=EXCLUDED.starts_at, expires_at=EXCLUDED.expires_at,
auto_renew=EXCLUDED.auto_renew, acknowledged=billing_store_subscription.acknowledged OR
EXCLUDED.acknowledged, verified_at=EXCLUDED.verified_at,
next_check_at=EXCLUDED.next_check_at WHERE
billing_store_subscription.user_id=EXCLUDED.user_id AND
billing_store_subscription.account_id=EXCLUDED.account_id AND
billing_store_subscription.verified_at<=EXCLUDED.verified_at AND NOT
billing_store_subscription.superseded RETURNING id
"#;

const PREVIOUS_OWNER_SQL: &str = r#"
SELECT user_id FROM billing_store_subscription WHERE provider=$1 AND environment=$2 AND original_id=$3
"#;

const SUPERSEDE_LINKED_SQL: &str = r#"
UPDATE billing_store_subscription SET status='expired', auto_renew=false, superseded=true,
verified_at=$4 WHERE provider='google_play' AND original_id=$1 AND environment=$2 AND
original_id<>$3 AND verified_at<=$4 AND user_id=$5 AND account_id=$6
"#;

const RECEIVE_NOTIFICATION_SQL: &str = r#"
INSERT INTO billing_store_notification(provider, provider_event_id, reference_encrypted,
processed_at) VALUES($1, $2, $3, CASE WHEN $3 IS NULL THEN clock_timestamp() END) ON
CONFLICT(provider, provider_event_id) DO NOTHING RETURNING id
"#;

const NOTIFICATION_REFERENCE_SQL: &str = r#"
SELECT provider, reference_encrypted, NULL::uuid AS user_id FROM
billing_store_notification WHERE id=$1 AND processed_at IS NULL
"#;

// A replacement can commit between scheduling and dispatch. Only a
// reconciliation becomes obsolete. A queued acknowledgement still runs.
const RECONCILIATION_REFERENCE_SQL: &str = r#"
SELECT provider, reference_encrypted, user_id FROM billing_store_subscription WHERE id=$1
AND user_id IS NOT NULL AND NOT superseded
"#;

const ACKNOWLEDGEMENT_REFERENCE_SQL: &str = r#"
SELECT provider, reference_encrypted, user_id FROM billing_store_subscription WHERE id=$1
AND user_id IS NOT NULL
"#;

const COMPLETE_NOTIFICATION_SQL: &str = r#"
UPDATE billing_store_notification SET processed_at=clock_timestamp(),reference_encrypted=NULL WHERE id=$1
"#;

const ACKNOWLEDGED_SQL: &str = r#"
UPDATE billing_store_subscription SET acknowledged=true WHERE id=$1
"#;

const ENQUEUE_SQL: &str = r#"
INSERT INTO outbox_event(id, event_type, aggregate_id, payload) VALUES($3, $1, $2,
'{}'::jsonb) ON CONFLICT(event_type, aggregate_id) DO UPDATE SET status='pending',
attempts=0, available_at=clock_timestamp(), processed_at=NULL, last_error_code=NULL WHERE
outbox_event.status='completed'
"#;

const PURPOSE: &[u8] = b"histae-store-reference-v1";

#[derive(Clone)]
pub struct StoreRepository {
    pub(crate) database: Database,
    encryption: SecretString,
}
impl StoreRepository {
    pub fn new(database: Database, encryption: SecretString) -> Self {
        Self {
            database,
            encryption,
        }
    }
    pub async fn observed_at(&self) -> Result<OffsetDateTime, StoreError> {
        sqlx::query_scalar(OBSERVED_AT_SQL)
            .fetch_one(self.database.acquire().await?.as_mut())
            .await
            .map_err(map_sqlx_error)
            .map_err(Into::into)
    }
    /// Recheck eligibility after acquiring the same owner lock used by payment
    /// persistence. Returning a binding is not a reservation at either store.
    pub async fn purchase_account(
        &self,
        actor: crate::identity::mobile::MobileActor,
    ) -> Result<StoreAccount, StoreError> {
        let user_id = actor.user_id;
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    sqlx::query_scalar::<_, Uuid>(
                        "SELECT user_id FROM user_account WHERE user_id=$1
                           AND deleted_at IS NULL AND NOT is_banned FOR UPDATE",
                    )
                    .bind(user_id)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?
                    .ok_or(StoreError::AccountUnavailable)?;
                    let busy: bool = sqlx::query_scalar(PURCHASE_BUSY_SQL)
                        .bind(user_id)
                        .fetch_one(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                    if busy {
                        return Err(StoreError::AlreadySubscribed);
                    }
                    crate::identity::pg_guards::lock_session(connection, actor).await?;
                    let id = crate::shared::id::v4().map_err(|_| StoreError::Unavailable)?;
                    let google = sha256_hex(format!("histae-play:{id}").as_bytes());
                    let row = sqlx::query(UPSERT_ACCOUNT_SQL)
                        .bind(id)
                        .bind(user_id)
                        .bind(google)
                        .fetch_optional(connection)
                        .await
                        .map_err(map_sqlx_error)?
                        .ok_or(StoreError::AccountUnavailable)?;
                    Ok(StoreAccount {
                        id: row.try_get("id").map_err(map_sqlx_error)?,
                        google_id: row.try_get("google_account_id").map_err(map_sqlx_error)?,
                    })
                })
            })
            .await
    }
    pub async fn apply(
        &self,
        snapshot: StoreSnapshot,
        reference: String,
        expected_user: Option<Uuid>,
        observed_at: OffsetDateTime,
    ) -> Result<Option<Uuid>, StoreError> {
        let encrypted = seal_secret(&reference, &self.encryption, PURPOSE)
            .map_err(|_| StoreError::Unavailable)?;
        self.database
            .transaction_retry_deadlock(|connection| {
                Box::pin(async move {
                    let owner: Option<Uuid> = sqlx::query_scalar(OWNER_SQL)
                        .bind(snapshot.provider.as_str())
                        .bind(&snapshot.account_binding)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?
                        .flatten();
                    let Some(owner) = owner else {
                        return Err(StoreError::Ownership);
                    };
                    if expected_user.is_some_and(|user| user != owner) {
                        return Err(StoreError::Ownership);
                    }
                    let alive: Option<Uuid> = sqlx::query_scalar(LOCK_OWNER_SQL)
                        .bind(owner)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                    if alive.is_none() {
                        return Err(StoreError::AccountUnavailable);
                    }
                    let account: Uuid = sqlx::query_scalar(LOCK_ACCOUNT_SQL)
                        .bind(owner)
                        .fetch_one(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                    if let Some(linked) = &snapshot.linked_reference_hash {
                        let conflict: bool = sqlx::query_scalar(LINKED_OWNER_CONFLICT_SQL)
                            .bind(&snapshot.environment)
                            .bind(linked)
                            .bind(account)
                            .fetch_one(&mut *connection)
                            .await
                            .map_err(map_sqlx_error)?;
                        if conflict {
                            return Err(StoreError::Ownership);
                        }
                    }
                    let row = sqlx::query(APPLY_SUBSCRIPTION_SQL)
                        .bind(owner)
                        .bind(account)
                        .bind(snapshot.provider.as_str())
                        .bind(&snapshot.original_id)
                        .bind(encrypted)
                        .bind(&snapshot.environment)
                        .bind(&snapshot.product_id)
                        .bind(&snapshot.base_plan_id)
                        .bind(&snapshot.transaction_id)
                        .bind(snapshot.billing_period.as_str())
                        .bind(&snapshot.status)
                        .bind(snapshot.starts_at)
                        .bind(snapshot.expires_at)
                        .bind(snapshot.auto_renew)
                        .bind(!snapshot.acknowledgement_required)
                        .bind(observed_at)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                    let Some(row) = row else {
                        let previous_owner: Option<Uuid> = sqlx::query_scalar(PREVIOUS_OWNER_SQL)
                            .bind(snapshot.provider.as_str())
                            .bind(&snapshot.environment)
                            .bind(&snapshot.original_id)
                            .fetch_optional(&mut *connection)
                            .await
                            .map_err(map_sqlx_error)?
                            .flatten();
                        return if previous_owner == Some(owner) {
                            Ok(None)
                        } else {
                            Err(StoreError::Ownership)
                        };
                    };
                    if let Some(linked) = snapshot.linked_reference_hash {
                        sqlx::query(SUPERSEDE_LINKED_SQL)
                            .bind(linked)
                            .bind(&snapshot.environment)
                            .bind(&snapshot.original_id)
                            .bind(observed_at)
                            .bind(owner)
                            .bind(account)
                            .execute(&mut *connection)
                            .await
                            .map_err(map_sqlx_error)?;
                    }
                    if snapshot.acknowledgement_required {
                        let id: Uuid = row.try_get("id").map_err(map_sqlx_error)?;
                        enqueue(connection, StoreJob::Acknowledgement, id).await?;
                    }
                    Ok(Some(owner))
                })
            })
            .await
    }
    pub async fn receive(
        &self,
        provider: StoreProvider,
        event_id: String,
        reference: Option<String>,
    ) -> Result<(), StoreError> {
        let encrypted = reference
            .as_deref()
            .map(|value| seal_secret(value, &self.encryption, PURPOSE))
            .transpose()
            .map_err(|_| StoreError::Unavailable)?;
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    let id: Option<Uuid> = sqlx::query_scalar(RECEIVE_NOTIFICATION_SQL)
                        .bind(provider.as_str())
                        .bind(event_id)
                        .bind(encrypted)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                    if let Some(id) = id.filter(|_| reference.is_some()) {
                        enqueue(connection, StoreJob::Notification, id).await?;
                    }
                    Ok(())
                })
            })
            .await
    }
    pub async fn reference(
        &self,
        id: Uuid,
        job: StoreJob,
    ) -> Result<Option<(StoreProvider, String, Option<Uuid>)>, StoreError> {
        let query = match job {
            StoreJob::Notification => NOTIFICATION_REFERENCE_SQL,
            StoreJob::Reconciliation => RECONCILIATION_REFERENCE_SQL,
            StoreJob::Acknowledgement => ACKNOWLEDGEMENT_REFERENCE_SQL,
        };
        let row = sqlx::query(query)
            .bind(id)
            .fetch_optional(self.database.acquire().await?.as_mut())
            .await
            .map_err(map_sqlx_error)?;
        row.map(|row| {
            let provider: String = row.try_get("provider").map_err(map_sqlx_error)?;
            let encrypted: Vec<u8> = row.try_get("reference_encrypted").map_err(map_sqlx_error)?;
            let reference = open_secret(&encrypted, &self.encryption, PURPOSE)
                .map_err(|_| StoreError::Unavailable)?;
            Ok((
                StoreProvider::parse(&provider)?,
                reference,
                row.try_get("user_id").map_err(map_sqlx_error)?,
            ))
        })
        .transpose()
    }
    pub async fn complete_notification(&self, id: Uuid) -> Result<(), StoreError> {
        sqlx::query(COMPLETE_NOTIFICATION_SQL)
            .bind(id)
            .execute(self.database.acquire().await?.as_mut())
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }
    pub async fn acknowledged(&self, id: Uuid) -> Result<(), StoreError> {
        sqlx::query(ACKNOWLEDGED_SQL)
            .bind(id)
            .execute(self.database.acquire().await?.as_mut())
            .await
            .map_err(map_sqlx_error)?;
        Ok(())
    }
    pub async fn schedule(
        database: &Database,
        apple_enabled: bool,
        google_enabled: bool,
    ) -> Result<u64, StoreError> {
        if !apple_enabled && !google_enabled {
            return Ok(0);
        }
        let scheduled: i64 = sqlx::query_scalar("SELECT fct_schedule_store_reconciliation($1, $2)")
            .bind(apple_enabled)
            .bind(google_enabled)
            .fetch_one(database.acquire().await?.as_mut())
            .await
            .map_err(map_sqlx_error)?;
        Ok(scheduled as u64)
    }
}

async fn enqueue(
    connection: &mut sqlx::PgConnection,
    job: StoreJob,
    id: Uuid,
) -> Result<(), StoreError> {
    sqlx::query(ENQUEUE_SQL)
        .bind(job.as_str())
        .bind(id)
        .bind(crate::shared::id::v7().map_err(|_| StoreError::Unavailable)?)
        .execute(connection)
        .await
        .map_err(map_sqlx_error)?;
    Ok(())
}

impl super::StorePersistence for StoreRepository {
    fn observed_at(&self) -> super::StoreFuture<'_, OffsetDateTime> {
        Box::pin(StoreRepository::observed_at(self))
    }
    fn purchase_account(
        &self,
        user: crate::identity::mobile::MobileActor,
    ) -> super::StoreFuture<'_, StoreAccount> {
        Box::pin(StoreRepository::purchase_account(self, user))
    }
    fn apply(
        &self,
        snapshot: StoreSnapshot,
        reference: String,
        expected_user: Option<Uuid>,
        observed_at: OffsetDateTime,
    ) -> super::StoreFuture<'_, Option<Uuid>> {
        Box::pin(StoreRepository::apply(
            self,
            snapshot,
            reference,
            expected_user,
            observed_at,
        ))
    }
    fn receive(
        &self,
        provider: StoreProvider,
        event_id: String,
        reference: Option<String>,
    ) -> super::StoreFuture<'_, ()> {
        Box::pin(StoreRepository::receive(
            self, provider, event_id, reference,
        ))
    }
    fn reference(
        &self,
        id: Uuid,
        job: StoreJob,
    ) -> super::StoreFuture<'_, Option<super::store::PurchaseReference>> {
        Box::pin(StoreRepository::reference(self, id, job))
    }
    fn complete_notification(&self, id: Uuid) -> super::StoreFuture<'_, ()> {
        Box::pin(StoreRepository::complete_notification(self, id))
    }
    fn acknowledged(&self, id: Uuid) -> super::StoreFuture<'_, ()> {
        Box::pin(StoreRepository::acknowledged(self, id))
    }
}
