use uuid::Uuid;

pub async fn open_session(
    connection: &mut sqlx::PgConnection,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO refresh_token_family(id,user_id,created_at,last_refreshed_at,expires_at)
                 VALUES($1,$1,now(),now(),now()+interval '1 day')",
    )
    .bind(user_id)
    .execute(connection)
    .await?;
    Ok(())
}
