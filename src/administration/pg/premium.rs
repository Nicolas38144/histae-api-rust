//! Operator grants are independent of billing provider projections.

use uuid::Uuid;

use super::{PgAdministrationStore, record_audit};
use crate::{
    administration::domain::PremiumGrantResult,
    identity::admin_role::AdminRole,
    infra::postgres::{DatabaseError, map_sqlx_error},
    matches::pg::credits::lock_wallet,
};

impl PgAdministrationStore {
    pub(super) async fn set_premium_grant(
        &self,
        target_id: Uuid,
        enabled: bool,
        reason: String,
        actor_id: Uuid,
    ) -> Result<PremiumGrantResult, DatabaseError> {
        self.database
            .transaction(|connection| {
                Box::pin(async move {
                    // Match confirmations use these same ordered locks before account rows.
                    for id in std::collections::BTreeSet::from([actor_id, target_id]) {
                        lock_wallet(connection, id).await?;
                    }
                    let accounts = super::lock_accounts(connection, actor_id, target_id).await?;
                    if !accounts.authorized(actor_id, AdminRole::Superadmin) {
                        return Ok(PremiumGrantResult::Forbidden);
                    }
                    let Some(target) = accounts.find(target_id) else {
                        return Ok(PremiumGrantResult::NotFound);
                    };
                    if target.is_review || (enabled && target.is_banned) {
                        return Ok(PremiumGrantResult::Forbidden);
                    }
                    let changed = if enabled {
                        sqlx::query(
                            "INSERT INTO complimentary_premium_grant(user_id,granted_by)
                             VALUES($1,$2) ON CONFLICT(user_id) DO NOTHING",
                        )
                        .bind(target_id)
                        .bind(actor_id)
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?
                        .rows_affected()
                    } else {
                        sqlx::query("DELETE FROM complimentary_premium_grant WHERE user_id=$1")
                            .bind(target_id)
                            .execute(&mut *connection)
                            .await
                            .map_err(map_sqlx_error)?
                            .rows_affected()
                    };
                    if changed == 0 {
                        return Ok(PremiumGrantResult::Unchanged);
                    }
                    record_audit(
                        connection,
                        target_id,
                        actor_id,
                        AdminRole::Superadmin,
                        if enabled {
                            "admin_grant_premium"
                        } else {
                            "admin_revoke_premium"
                        },
                        &reason,
                    )
                    .await?;
                    Ok(PremiumGrantResult::Updated)
                })
            })
            .await
    }
}
