use super::access::{map_match_record, parse_status};
use crate::infra::postgres::Database;
use crate::infra::postgres::{DatabaseError, map_sqlx_error};
use crate::matches::domain::{
    ContinuationResult, EffectivePlan, LastMessageRow, MATCH_PURGE_DAYS, MatchCommandResult,
    MatchEnd, MatchRecord, MatchStatus, PageCursor, PhotoRevealConsent, UserMatchRow,
};
use crate::matches::store::MatchActor;
use crate::matches::store::MatchStoreError;
use crate::matches::store::{MatchStore, MatchStoreFuture};
use crate::notifications::{domain::NotificationIntent, enqueue_notification};
use crate::profiles::domain::Sex;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

#[derive(Clone)]
pub struct PgMatchRepository {
    database: Database,
    legal: Option<crate::config::LegalConfig>,
}

impl PgMatchRepository {
    /// Remove revoked or replaced keys from a previously fetched page. This
    /// second snapshot authorizes signing, never grants access to a new key.
    pub async fn revalidate_photos(
        connection: &mut PgConnection,
        user_id: Uuid,
        rows: &mut [UserMatchRow],
    ) -> Result<(), DatabaseError> {
        let candidates: Vec<_> = rows
            .iter()
            .filter(|row| row.other_photo.is_some())
            .map(|row| row.record.id)
            .collect();
        if !candidates.is_empty() {
            // Recheck the page in one fresh snapshot, including object replacement.
            let allowed = sqlx::query_as::<_, (Uuid, String)>(
                    "SELECT m.id,p.object_key FROM match_init m
                     JOIN user_account a ON a.user_id=m.user1_id AND NOT a.is_banned AND a.deleted_at IS NULL
                     JOIN user_account b ON b.user_id=m.user2_id AND NOT b.is_banned AND b.deleted_at IS NULL
                     JOIN user_photo p ON p.user_id=CASE WHEN m.user1_id=$1 THEN m.user2_id ELSE m.user1_id END
                     JOIN content_moderation_case c ON c.photo_id=p.id AND c.status='approved'
                     WHERE m.id=ANY($2) AND $1 IN(m.user1_id,m.user2_id) AND p.status='ready'
                       AND a.is_review_account=b.is_review_account
                       AND m.status IN ('active','awaiting_continuation','confirmed')
                       AND m.expires_at + CASE WHEN m.status='active' THEN interval '24 hours' ELSE interval '0' END > statement_timestamp()
                       AND (SELECT count(*)=2 AND bool_and(revealed) FROM match_state WHERE match_id=m.id)
                       AND EXISTS (SELECT FROM user_photo own JOIN content_moderation_case check_own ON check_own.photo_id=own.id
                          WHERE own.user_id=$1 AND own.status='ready' AND check_own.status='approved')
                       AND NOT EXISTS (SELECT FROM user_block WHERE (blocker_id,blocked_id) IN ((m.user1_id,m.user2_id),(m.user2_id,m.user1_id)))",
            )
            .bind(user_id)
            .bind(&candidates)
            .fetch_all(connection)
            .await
            .map_err(map_sqlx_error)?
            .into_iter()
            .collect::<std::collections::HashMap<_, _>>();
            for row in rows {
                if row.other_photo.is_some()
                    && allowed.get(&row.record.id) != row.other_photo.as_ref()
                {
                    row.other_photo = None;
                    row.photos_revealed = false;
                }
            }
        }
        Ok(())
    }

    pub fn new(database: Database) -> Self {
        Self {
            database,
            legal: None,
        }
    }
}

impl PgMatchRepository {
    pub fn with_legal(mut self, legal: crate::config::LegalConfig) -> Self {
        self.legal = Some(legal);
        self
    }
}

impl MatchStore for PgMatchRepository {
    fn create(&self, record: MatchRecord) -> MatchStoreFuture<'_, ()> {
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(async move {
                        crate::identity::pg_guards::lock_user_pair(
                            connection,
                            record.user1_id,
                            record.user2_id,
                        )
                        .await?;
                        let available: Vec<bool> = sqlx::query_scalar(
                            "SELECT discovery_paused FROM user_account
                             WHERE user_id=ANY($1) AND deleted_at IS NULL AND NOT is_banned
                             ORDER BY user_id FOR SHARE",
                        )
                        .bind(vec![record.user1_id, record.user2_id])
                        .fetch_all(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        if available.len() != 2 || available.into_iter().any(|paused| paused) {
                            return Err(MatchStoreError::ParticipantUnavailable);
                        }
                        let inserted = sqlx::query(
                            "INSERT INTO match_init
                             (id, user1_id, user2_id, status, expires_at, purge_after,
                              continuation_initiator_id, created_at, last_message_at)
                             SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9
                             FROM user_account AS first_account
                             JOIN user_account AS second_account ON second_account.user_id = $3
                             WHERE first_account.user_id = $2
                               AND first_account.deleted_at IS NULL
                               AND first_account.is_banned = false
                               AND second_account.deleted_at IS NULL
                               AND second_account.is_banned = false
                               AND first_account.is_review_account = second_account.is_review_account
                               AND NOT EXISTS (
                                 SELECT 1 FROM user_block
                                 WHERE (blocker_id = $2 AND blocked_id = $3)
                                    OR (blocker_id = $3 AND blocked_id = $2)
                               )",
                        )
                        .bind(record.id)
                        .bind(record.user1_id)
                        .bind(record.user2_id)
                        .bind(record.status.as_str())
                        .bind(record.expires_at)
                        .bind(record.purge_after)
                        .bind(record.continuation_initiator_id)
                        .bind(record.created_at)
                        .bind(record.last_message_at)
                        .execute(&mut *connection)
                        .await
                        .map_err(|error| {
                            if error.as_database_error().and_then(|db|db.constraint())==Some("match_init_user1_id_user2_id_key"){
                                MatchStoreError::PairExists
                            }else{MatchStoreError::Database(map_sqlx_error(error))}
                        })?;
                        if inserted.rows_affected() != 1 {
                            let blocked: bool = sqlx::query_scalar(
                                "SELECT EXISTS (
                                   SELECT 1 FROM user_block
                                   WHERE (blocker_id = $1 AND blocked_id = $2)
                                      OR (blocker_id = $2 AND blocked_id = $1)
                                 )",
                            )
                            .bind(record.user1_id)
                            .bind(record.user2_id)
                            .fetch_one(&mut *connection)
                            .await
                            .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?;
                            return Err(if blocked {
                                MatchStoreError::Blocked
                            } else {
                                MatchStoreError::ParticipantUnavailable
                            });
                        }
                        sqlx::query(
                            "INSERT INTO match_state (match_id, user_id, revealed, continued)
                             VALUES ($1, $2, false, false), ($1, $3, false, false)",
                        )
                        .bind(record.id)
                        .bind(record.user1_id)
                        .bind(record.user2_id)
                        .execute(&mut *connection)
                        .await
                        .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?;
                        let source_id = record.id.hyphenated().to_string();
                        let intent = NotificationIntent::NewMatch {
                            match_id: record.id,
                        };
                        enqueue_notification(connection, record.user1_id, &source_id, &intent)
                            .await?;
                        enqueue_notification(connection, record.user2_id, &source_id, &intent)
                            .await?;
                        Ok(())
                    })
                })
                .await
        })
    }

    fn find_by_pair(
        &self,
        user1_id: Uuid,
        user2_id: Uuid,
    ) -> MatchStoreFuture<'_, Option<MatchRecord>> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            sqlx::query(
                "SELECT id, user1_id, user2_id, status, expires_at, purge_after,
                        continuation_initiator_id, created_at, last_message_at
                 FROM match_init WHERE user1_id = $1 AND user2_id = $2",
            )
            .bind(user1_id)
            .bind(user2_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(map_sqlx_error)?
            .map(|row| map_match_record(&row))
            .transpose()
            .map_err(MatchStoreError::from)
        })
    }

    fn list_for_user(
        &self,
        user_id: Uuid,
        limit: u32,
        offset: u32,
        cursor: Option<PageCursor>,
    ) -> MatchStoreFuture<'_, Vec<UserMatchRow>> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            let rows = sqlx::query(LIST_FOR_USER_SQL)
                .bind(user_id)
                .bind(i64::from(limit))
                .bind(i64::from(offset))
                .bind(cursor.as_ref().map(|cursor| cursor.at))
                .bind(cursor.map(|cursor| cursor.id))
                .fetch_all(&mut *connection)
                .await
                .map_err(map_sqlx_error)?;
            let mut rows = rows
                .into_iter()
                .map(map_user_match_row)
                .collect::<Result<Vec<_>, _>>()?;
            Self::revalidate_photos(&mut connection, user_id, &mut rows).await?;
            Ok(rows)
        })
    }

    fn record_reveal(
        &self,
        match_id: Uuid,
        actor: MatchActor,
        consent: PhotoRevealConsent,
    ) -> MatchStoreFuture<'_, MatchCommandResult<bool>> {
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(super::reveal::record_reveal(
                        connection, match_id, actor, consent,
                    ))
                })
                .await
        })
    }

    fn record_end(
        &self,
        match_id: Uuid,
        actor: MatchActor,
    ) -> MatchStoreFuture<'_, Option<MatchEnd>> {
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(async move {
                        // Serialize with messages, reveal, continuation and maintenance.
                        let row = sqlx::query(
                            "SELECT user1_id, user2_id, status FROM match_init
                             WHERE id = $1 AND (user1_id = $2 OR user2_id = $2)
                               AND NOT EXISTS (
                                 SELECT 1 FROM user_account
                                 WHERE user_id IN (match_init.user1_id, match_init.user2_id)
                                   AND deleted_at IS NOT NULL
                               )
                             FOR UPDATE",
                        )
                        .bind(match_id)
                        .bind(actor.user_id)
                        .fetch_optional(&mut *connection)
                        .await
                        .map_err(map_sqlx_error)?;
                        let Some(row) = row else {
                            return Ok(None);
                        };
                        // Closure requires an active caller, even if the other party was banned.
                        crate::identity::pg_guards::lock_eligible_accounts(
                            connection,
                            &[actor.user_id],
                            None,
                        )
                        .await?;
                        crate::identity::pg_guards::lock_session(connection, actor).await?;
                        let status = parse_status(row.try_get("status").map_err(map_sqlx_error)?)?;
                        let changed = status != MatchStatus::Ended;
                        if changed {
                            sqlx::query(
                                "UPDATE match_init SET status = 'ended',
                                   purge_after = COALESCE(purge_after, CASE
                                     WHEN status='confirmed' AND expires_at<=clock_timestamp()
                                       THEN clock_timestamp()
                                     ELSE clock_timestamp() + ($2::bigint * INTERVAL '1 day') END)
                                 WHERE id = $1",
                            )
                            .bind(match_id)
                            .bind(MATCH_PURGE_DAYS)
                            .execute(&mut *connection)
                            .await
                            .map_err(map_sqlx_error)?;
                            sqlx::query("DELETE FROM continuation_reservation WHERE match_id=$1")
                                .bind(match_id)
                                .execute(connection)
                                .await
                                .map_err(map_sqlx_error)?;
                        }
                        Ok(Some(MatchEnd {
                            participant_ids: [
                                row.try_get("user1_id").map_err(map_sqlx_error)?,
                                row.try_get("user2_id").map_err(map_sqlx_error)?,
                            ],
                            changed,
                        }))
                    })
                })
                .await
        })
    }

    fn participant_ids(
        &self,
        match_id: Uuid,
        user_id: Uuid,
    ) -> MatchStoreFuture<'_, Option<[Uuid; 2]>> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            let row = sqlx::query(
                "SELECT m.user1_id, m.user2_id FROM match_init m
                 JOIN user_account first_account ON first_account.user_id=m.user1_id
                 JOIN user_account second_account ON second_account.user_id=m.user2_id
                 WHERE m.id = $1 AND $2 IN (m.user1_id,m.user2_id)
                   AND first_account.is_review_account=second_account.is_review_account",
            )
            .bind(match_id)
            .bind(user_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(map_sqlx_error)?;
            row.map(|row| {
                Ok::<[Uuid; 2], DatabaseError>([
                    row.try_get("user1_id").map_err(map_sqlx_error)?,
                    row.try_get("user2_id").map_err(map_sqlx_error)?,
                ])
            })
            .transpose()
            .map_err(MatchStoreError::from)
        })
    }

    fn quota_snapshot(
        &self,
        user_id: Uuid,
        now: DateTime<Utc>,
    ) -> MatchStoreFuture<'_, super::super::domain::ContinuationQuota> {
        Box::pin(async move {
            let mut connection = self.database.acquire().await?;
            super::credits::quota_on(&mut connection, user_id, now).await
        })
    }

    fn record_continuation(
        &self,
        match_id: Uuid,
        actor: MatchActor,
        cost: i32,
    ) -> MatchStoreFuture<'_, ContinuationResult> {
        let legal = self.legal.clone();
        Box::pin(async move {
            self.database
                .transaction(|connection| {
                    Box::pin(super::continuation::record(
                        connection, match_id, actor, legal, cost,
                    ))
                })
                .await
        })
    }
}

pub(super) async fn effective_plan_on(
    connection: &mut PgConnection,
    user_id: Uuid,
    now: DateTime<Utc>,
) -> Result<EffectivePlan, MatchStoreError> {
    let row = sqlx::query(
        "SELECT plan.code, plan.weekly_continuation_limit
         FROM subscription_plan AS plan
         WHERE plan.code = COALESCE((
           SELECT subscription.plan
           FROM effective_subscription_at($1, $2) AS subscription
           WHERE subscription.access_granted OR subscription.plan='free'
             OR (subscription.provider IS NULL AND (subscription.current_period_ends_at IS NULL OR subscription.current_period_ends_at>$2))
         ), 'free')",
    )
    .bind(user_id)
    .bind(now)
    .fetch_optional(connection)
    .await
    .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?
    .ok_or(MatchStoreError::Database(DatabaseError::RowNotFound))?;
    Ok(EffectivePlan {
        plan: row
            .try_get("code")
            .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?,
        weekly_credits: row
            .try_get("weekly_continuation_limit")
            .map_err(|error| MatchStoreError::Database(map_sqlx_error(error)))?,
    })
}

fn map_user_match_row(row: sqlx::postgres::PgRow) -> Result<UserMatchRow, DatabaseError> {
    let other_sex = row
        .try_get::<Option<String>, _>("other_sex")
        .map_err(map_sqlx_error)?
        .map(|value| Sex::parse(&value).ok_or(DatabaseError::QueryFailed))
        .transpose()?;
    let answers: Value = row
        .try_get("other_profile_answers")
        .map_err(map_sqlx_error)?;
    let other_profile_answers = answers
        .as_array()
        .cloned()
        .ok_or(DatabaseError::QueryFailed)?;
    let last_message_id: Option<Uuid> = row.try_get("last_message_id").map_err(map_sqlx_error)?;
    let last_message = last_message_id
        .map(|id| {
            Ok(LastMessageRow {
                id,
                sender_id: row
                    .try_get("last_message_sender_id")
                    .map_err(map_sqlx_error)?,
                content: row
                    .try_get("last_message_content")
                    .map_err(map_sqlx_error)?,
                created_at: row
                    .try_get("last_message_created_at")
                    .map_err(map_sqlx_error)?,
                read_at: row
                    .try_get("last_message_read_at")
                    .map_err(map_sqlx_error)?,
            })
        })
        .transpose()?;
    Ok(UserMatchRow {
        record: map_match_record(&row)?,
        cursor_at: row.try_get("cursor_at").map_err(map_sqlx_error)?,
        other_user_id: row.try_get("other_user_id").map_err(map_sqlx_error)?,
        other_firstname: row.try_get("other_firstname").map_err(map_sqlx_error)?,
        other_age: row.try_get("other_age").map_err(map_sqlx_error)?,
        other_sex,
        other_bio: row.try_get("other_bio").map_err(map_sqlx_error)?,
        other_photo: row.try_get("other_photo").map_err(map_sqlx_error)?,
        other_traits: row.try_get("other_traits").map_err(map_sqlx_error)?,
        other_profile_answers,
        my_revealed: row.try_get("my_revealed").map_err(map_sqlx_error)?,
        photos_revealed: row.try_get("photos_revealed").map_err(map_sqlx_error)?,
        my_continued: row.try_get("my_continued").map_err(map_sqlx_error)?,
        unread_count: row.try_get("unread_count").map_err(map_sqlx_error)?,
        last_message,
    })
}

const LIST_FOR_USER_SQL: &str = r#"
WITH viewer AS MATERIALIZED (
  SELECT is_review_account FROM user_account WHERE user_id=$1 AND NOT is_banned AND deleted_at IS NULL
), page AS MATERIALIZED (
  SELECT participant_matches.*
  FROM (
    (SELECT match_record.id, match_record.user1_id, match_record.user2_id,
      match_record.status, match_record.expires_at, match_record.purge_after,
      match_record.continuation_initiator_id, match_record.created_at,
      match_record.last_message_at, match_record.user2_id AS other_user_id,
      COALESCE(match_record.last_message_at, match_record.created_at) AS activity_at
    FROM match_init AS match_record
    WHERE match_record.user1_id = $1 AND match_record.status <> 'ended'
      AND (match_record.status <> 'confirmed' OR match_record.expires_at > statement_timestamp())
      AND EXISTS (SELECT 1 FROM user_account
                  WHERE user_id = match_record.user2_id AND deleted_at IS NULL AND NOT is_banned
                    AND is_review_account=(SELECT is_review_account FROM viewer))
      AND NOT EXISTS (
        SELECT 1 FROM user_block
        WHERE (blocker_id = $1 AND blocked_id = match_record.user2_id)
           OR (blocker_id = match_record.user2_id AND blocked_id = $1)
      )
      AND ($4::timestamptz IS NULL OR
        (COALESCE(match_record.last_message_at, match_record.created_at), match_record.id)
          < ($4::timestamptz, $5::uuid))
    ORDER BY COALESCE(match_record.last_message_at, match_record.created_at) DESC,
      match_record.id DESC
    LIMIT ($2::bigint + $3::bigint))
    UNION ALL
    (SELECT match_record.id, match_record.user1_id, match_record.user2_id,
      match_record.status, match_record.expires_at, match_record.purge_after,
      match_record.continuation_initiator_id, match_record.created_at,
      match_record.last_message_at, match_record.user1_id AS other_user_id,
      COALESCE(match_record.last_message_at, match_record.created_at) AS activity_at
    FROM match_init AS match_record
    WHERE match_record.user2_id = $1 AND match_record.status <> 'ended'
      AND (match_record.status <> 'confirmed' OR match_record.expires_at > statement_timestamp())
      AND EXISTS (SELECT 1 FROM user_account
                  WHERE user_id = match_record.user1_id AND deleted_at IS NULL AND NOT is_banned
                    AND is_review_account=(SELECT is_review_account FROM viewer))
      AND NOT EXISTS (
        SELECT 1 FROM user_block
        WHERE (blocker_id = $1 AND blocked_id = match_record.user1_id)
           OR (blocker_id = match_record.user1_id AND blocked_id = $1)
      )
      AND ($4::timestamptz IS NULL OR
        (COALESCE(match_record.last_message_at, match_record.created_at), match_record.id)
          < ($4::timestamptz, $5::uuid))
    ORDER BY COALESCE(match_record.last_message_at, match_record.created_at) DESC,
      match_record.id DESC
    LIMIT ($2::bigint + $3::bigint))
  ) AS participant_matches
  ORDER BY activity_at DESC, id DESC
  LIMIT $2 OFFSET $3
)
SELECT match_record.id, match_record.user1_id, match_record.user2_id,
  match_record.status, match_record.expires_at, match_record.purge_after,
  match_record.continuation_initiator_id, match_record.created_at,
  match_record.last_message_at, other_profile.user_id AS other_user_id,
  other_profile.firstname AS other_firstname,
  date_part('year', age(current_date, other_profile.birthdate))::integer AS other_age,
  other_profile.sex AS other_sex,
  CASE WHEN other_bio_moderation.status = 'approved'
    THEN other_profile.bio ELSE NULL END AS other_bio,
  CASE WHEN COALESCE(my_state.revealed, false)
         AND COALESCE(other_state.revealed, false)
         AND EXISTS (
           SELECT 1 FROM user_photo AS own_photo
           JOIN content_moderation_case AS own_moderation
             ON own_moderation.photo_id = own_photo.id AND own_moderation.status = 'approved'
           WHERE own_photo.user_id = $1 AND own_photo.status = 'ready'
         )
    THEN other_photo.object_key ELSE NULL END AS other_photo,
  COALESCE(other_traits.names, ARRAY[]::text[]) AS other_traits,
  COALESCE(other_answers.items, '[]'::jsonb) AS other_profile_answers,
  COALESCE(my_state.revealed, false) AS my_revealed,
  COALESCE(my_state.revealed, false)
    AND COALESCE(other_state.revealed, false) AS photos_revealed,
  COALESCE(my_state.continued, false)
    AND (match_record.status = 'confirmed' OR EXISTS (
      SELECT 1 FROM continuation_reservation AS reservation
      WHERE reservation.match_id = match_record.id AND reservation.user_id = $1
        AND (reservation.source <> 'advertising'
          OR reservation.week_start = date_trunc('week', statement_timestamp() AT TIME ZONE 'UTC')::date)
    )) AS my_continued,
  COALESCE(unread.count, 0)::integer AS unread_count,
  latest.id AS last_message_id, latest.sender_id AS last_message_sender_id,
  latest.content AS last_message_content,
  latest.created_at AS last_message_created_at,
  latest.read_at AS last_message_read_at,
  to_char(COALESCE(match_record.last_message_at, match_record.created_at)
    AT TIME ZONE 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') AS cursor_at
FROM page AS match_record
JOIN user_profile AS other_profile
  ON other_profile.user_id = match_record.other_user_id
LEFT JOIN user_photo AS other_photo
  ON other_photo.user_id = other_profile.user_id AND other_photo.status = 'ready'
  AND EXISTS (
    SELECT 1 FROM content_moderation_case
    WHERE photo_id = other_photo.id AND status = 'approved'
  )
LEFT JOIN content_moderation_case AS other_bio_moderation
  ON other_bio_moderation.bio_user_id = other_profile.user_id
LEFT JOIN match_state AS my_state
  ON my_state.match_id = match_record.id AND my_state.user_id = $1
LEFT JOIN match_state AS other_state
  ON other_state.match_id = match_record.id
  AND other_state.user_id = other_profile.user_id
LEFT JOIN LATERAL (
  SELECT array_agg(trait.name ORDER BY trait.name) AS names
  FROM user_trait JOIN trait ON trait.id = user_trait.trait_id
  WHERE user_trait.user_id = other_profile.user_id
) AS other_traits ON true
LEFT JOIN LATERAL (
  SELECT jsonb_agg(jsonb_build_object(
    'question_id', answer.question_id,
    'code', question.code,
    'question', question.prompt,
    'answer', answer.answer,
    'position', answer.position
  ) ORDER BY answer.position) AS items
  FROM user_profile_answer AS answer
  JOIN profile_question AS question ON question.id = answer.question_id
  JOIN content_moderation_case AS moderation
    ON moderation.profile_answer_id = answer.id AND moderation.status = 'approved'
  WHERE answer.user_id = other_profile.user_id
) AS other_answers ON true
LEFT JOIN LATERAL (
  SELECT message.id, message.sender_id, message.content,
         message.created_at, message.read_at
  FROM chat_message AS message
  WHERE message.match_id = match_record.id
  ORDER BY message.created_at DESC, message.id DESC
  LIMIT 1
) AS latest ON true
LEFT JOIN LATERAL (
  SELECT count(*)::integer AS count
  FROM chat_message AS message
  WHERE message.match_id = match_record.id
    AND message.sender_id <> $1 AND message.read_at IS NULL
) AS unread ON true
ORDER BY match_record.activity_at DESC, match_record.id DESC
"#;
