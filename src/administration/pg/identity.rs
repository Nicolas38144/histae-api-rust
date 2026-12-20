use uuid::Uuid;

use crate::administration::domain::{IdentityCorrectionResult, ProfileIdentityCorrection};
use crate::identity::admin_role::AdminRole;
use crate::infra::postgres::{DatabaseError, map_sqlx_error};
use crate::profiles::domain::Sex;

impl super::PgAdministrationStore {
    pub(super) async fn correct_identity(
        &self,
        target_id: Uuid,
        correction: ProfileIdentityCorrection,
        reason: String,
        actor_id: Uuid,
        actor_role: AdminRole,
    ) -> Result<IdentityCorrectionResult, DatabaseError> {
        self.database
            .transaction(move |connection| {
                Box::pin(async move {
                    let accounts = super::lock_accounts(connection, actor_id, target_id).await?;
                    if !accounts.authorized(actor_id, actor_role) {
                        return Ok(IdentityCorrectionResult::Forbidden);
                    }
                    let Some(target) = accounts.find(target_id) else {
                        return Ok(IdentityCorrectionResult::NotFound);
                    };
                    if actor_role == AdminRole::Admin
                        && target.role != crate::administration::domain::AdminUserRole::User
                    {
                        return Ok(IdentityCorrectionResult::Forbidden);
                    }
                    let profile: Option<Uuid> = sqlx::query_scalar(
                        "SELECT identity_revision FROM user_profile WHERE user_id=$1 FOR UPDATE",
                    )
                    .bind(target_id)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(map_sqlx_error)?;
                    let Some(revision) = profile else {
                        return Ok(IdentityCorrectionResult::NotFound);
                    };
                    if correction.expected_identity_revision.is_some_and(|expected| expected != revision) {
                        return Ok(IdentityCorrectionResult::Conflict);
                    }
                    if correction.sex.is_some() {
                        crate::identity::pg_guards::lock_publications(connection).await?;
                        let consent: bool = sqlx::query_scalar(
                            "SELECT EXISTS(SELECT 1 FROM user_consent
                         WHERE user_id=$1 AND consent_type='sensitive_data_consent'
                           AND granted=true AND withdrawn_at IS NULL AND document_version = (SELECT public.fct_legal_version('sensitive_data_consent')))",
                        )
                        .bind(target_id)
                        .fetch_one(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if !consent {
                            return Ok(IdentityCorrectionResult::ConsentRequired);
                        }
                    }
                    sqlx::query(
                    "UPDATE user_profile SET firstname=$2, birthdate=$3, sex=$4 WHERE user_id=$1",
                )
                .bind(target_id)
                .bind(correction.firstname)
                .bind(correction.birthdate)
                .bind(correction.sex.map(Sex::as_str))
                .execute(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
                    // Do not duplicate birthdates or sex values in the audit trail.
                    super::record_audit(
                        connection,
                        target_id,
                        actor_id,
                        actor_role,
                        "admin_correct_profile_identity",
                        &reason,
                    )
                    .await?;
                    Ok(IdentityCorrectionResult::Updated)
                })
            })
            .await
    }
}
