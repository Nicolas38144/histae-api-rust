use uuid::Uuid;

pub async fn onboard(
    connection: &mut sqlx::PgConnection,
    user_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO user_consent(user_id,consent_type,granted,document_version)
        SELECT $1,consent_type,true,document_version FROM legal_publication
        WHERE consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement')",
    )
    .bind(user_id)
    .execute(&mut *connection)
    .await?;
    super::match_session::open_session(connection, user_id).await
}
