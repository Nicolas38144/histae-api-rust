use histae_api_rust::infra::postgres::{Database, DatabaseError, map_sqlx_error};
use uuid::Uuid;
#[path = "match_session.rs"]
mod match_session;
pub async fn ready_user(
    database: &Database,
    user_id: Uuid,
    ordinal: i32,
    latitude: f64,
) -> Result<(), DatabaseError> {
    let mut connection = database.acquire().await?;
    sqlx::query(
        "INSERT INTO user_account
         (user_id, role, phone_number_hash, phone_number_encrypted)
         VALUES ($1, 'user', $2, $3)",
    )
    .bind(user_id)
    .bind(format!("s19-{user_id}"))
    .bind(Vec::<u8>::new())
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    match_session::open_session(&mut connection, user_id)
        .await
        .map_err(map_sqlx_error)?;
    let sex = if ordinal % 2 == 0 { "female" } else { "male" };
    sqlx::query(
        "INSERT INTO user_profile (user_id, firstname, birthdate, sex, bio)
         VALUES ($1, $2, DATE '1990-01-01', $3, 'Approved S19 biography')",
    )
    .bind(user_id)
    .bind(format!("S19 {ordinal}"))
    .bind(sex)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO user_preferences (user_id, min_age, max_age, max_distance_km, looking_for)
         VALUES ($1, 18, 99, 500, 'both')",
    )
    .bind(user_id)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO user_presence (user_id, latitude, longitude, is_location_fresh, updated_at)
         VALUES ($1, $2, 2.3522, true, clock_timestamp())",
    )
    .bind(user_id)
    .bind(latitude)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    let photo_id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO user_photo
         (id, user_id, object_key, status, mime_type, size_bytes, width, height, sha256)
         VALUES ($1,$2,$3,'ready','image/webp',128,32,32,$4)",
    )
    .bind(photo_id)
    .bind(user_id)
    .bind(format!("profile-photos/{user_id}/{photo_id}.webp"))
    .bind(vec![7_u8; 32])
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    sqlx::query(
        "INSERT INTO content_moderation_case
         (id,user_id,content_type,photo_id,status,policy_version)
         VALUES ($1,$2,'photo',$3,'approved','photo-discovery-test')",
    )
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(photo_id)
    .execute(&mut *connection)
    .await
    .map_err(map_sqlx_error)?;
    for consent_type in [
        "terms_of_service_acceptance",
        "privacy_notice_acknowledgement",
        "sensitive_data_consent",
        "location_consent",
    ] {
        sqlx::query(
            "INSERT INTO user_consent (user_id, consent_type, granted, document_version)
             VALUES ($1, $2, true, public.fct_legal_version($2))",
        )
        .bind(user_id)
        .bind(consent_type)
        .execute(&mut *connection)
        .await
        .map_err(map_sqlx_error)?;
    }
    Ok(())
}
