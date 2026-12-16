use sqlx::Row as _;
use uuid::Uuid;

use super::domain::BlockedUserRow;
use crate::infra::postgres::{Database, map_sqlx_error};

const ENDED_MATCH_RETENTION_DAYS: i32 = 30;

use super::store::{PrivacyStore, PrivacyStoreFuture};

#[derive(Clone)]
pub struct PgPrivacyStore {
    database: Database,
}

impl PgPrivacyStore {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
}

impl PrivacyStore for PgPrivacyStore {
    fn block(&self, blocker_id: Uuid, blocked_id: Uuid) -> PrivacyStoreFuture<'_, bool> {
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(async move {
                        crate::identity::pg_guards::lock_user_pair(
                            connection, blocker_id, blocked_id,
                        )
                        .await?;
                        let target: Option<Uuid> = sqlx::query_scalar(
                            "SELECT user_id FROM user_account
                             WHERE user_id = $1 AND deleted_at IS NULL",
                        )
                        .bind(blocked_id)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if target.is_none() {
                            return Ok(false);
                        }
                        sqlx::query(
                            "INSERT INTO user_block (blocker_id, blocked_id)
                             VALUES ($1, $2) ON CONFLICT DO NOTHING",
                        )
                        .bind(blocker_id)
                        .bind(blocked_id)
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        sqlx::query(
                            "UPDATE match_init
                             SET status = 'ended',
                                 purge_after = clock_timestamp() + ($3 * INTERVAL '1 day')
                             WHERE user1_id = least($1::uuid, $2::uuid)
                               AND user2_id = greatest($1::uuid, $2::uuid)
                               AND status IN ('active', 'awaiting_continuation', 'confirmed')",
                        )
                        .bind(blocker_id)
                        .bind(blocked_id)
                        .bind(ENDED_MATCH_RETENTION_DAYS)
                        .execute(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        Ok(true)
                    })
                })
                .await
        })
    }

    fn unblock(&self, blocker_id: Uuid, blocked_id: Uuid) -> PrivacyStoreFuture<'_, ()> {
        Box::pin(async move {
            sqlx::query("DELETE FROM user_block WHERE blocker_id = $1 AND blocked_id = $2")
                .bind(blocker_id)
                .bind(blocked_id)
                .execute(self.database.pool())
                .await
                .map_err(map_sqlx_error)?;
            Ok(())
        })
    }

    fn blocked_users(
        &self,
        blocker_id: Uuid,
        page: crate::privacy::domain::BlockPage,
    ) -> PrivacyStoreFuture<'_, Vec<BlockedUserRow>> {
        Box::pin(async move {
            let rows = sqlx::query(
                "SELECT block.blocked_id AS user_id, profile.firstname,
                        block.created_at AS blocked_at
                 FROM user_block AS block
                 LEFT JOIN user_profile AS profile ON profile.user_id = block.blocked_id
                   AND EXISTS (SELECT 1 FROM user_account
                               WHERE user_id = block.blocked_id AND deleted_at IS NULL)
                 WHERE block.blocker_id = $1
                   AND ($2::timestamptz IS NULL OR block.created_at < $2 OR
                        (block.created_at=$2 AND block.blocked_id>$3))
                 ORDER BY block.created_at DESC, block.blocked_id ASC LIMIT $4",
            )
            .bind(blocker_id)
            .bind(page.before.map(|key| key.0))
            .bind(page.before.map(|key| key.1))
            .bind(i64::from(page.limit) + 1)
            .fetch_all(self.database.pool())
            .await
            .map_err(map_sqlx_error)?;
            rows.into_iter()
                .map(|row| {
                    Ok(BlockedUserRow {
                        user_id: row.try_get("user_id").map_err(map_sqlx_error)?,
                        firstname: row.try_get("firstname").map_err(map_sqlx_error)?,
                        blocked_at: row.try_get("blocked_at").map_err(map_sqlx_error)?,
                    })
                })
                .collect()
        })
    }
}
