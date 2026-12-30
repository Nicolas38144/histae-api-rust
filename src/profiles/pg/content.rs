//! Read a single public translation without exposing draft or review metadata.
use super::PgProfileRepository;
use crate::{
    identity::admin::service::AuthenticatedAdmin,
    infra::postgres::{DatabaseError, map_sqlx_error},
    profiles::publication::content::Edit,
};
use serde_json::Value;

impl PgProfileRepository {
    pub(in crate::profiles) async fn public_content(
        &self,
        slug: String,
        language: &'static str,
        version: Option<String>,
    ) -> Result<Option<Value>, DatabaseError> {
        sqlx::query_scalar(
            "SELECT jsonb_build_object('slug',e.slug,'version',e.version,'language',$2::text,
                'markdown',e.translations->>$2,'sha256',encode(sha256(convert_to(e.translations->>$2,'UTF8')),'hex'))
             FROM public.legal_current c JOIN public.legal_edition e
               ON e.slug=c.slug AND e.version=coalesce($3,c.content_version)
             WHERE c.slug=$1"
        )
        .bind(slug)
        .bind(language)
        .bind(version)
        .fetch_optional(self.database.acquire().await?.as_mut())
        .await
        .map_err(map_sqlx_error)
    }

    pub(in crate::profiles) async fn legal_editor(
        &self,
        actor: &AuthenticatedAdmin,
        slug: String,
    ) -> Result<Option<Value>, DatabaseError> {
        let query = sqlx::query_scalar("SELECT public.fct_read_legal_editor($1,$2,$3,$4)")
            .bind(actor.user_id)
            .bind(actor.session_id)
            .bind(actor.credential_id)
            .bind(slug);
        self.database
            .transaction(move |c| {
                Box::pin(async move { query.fetch_one(c).await.map_err(map_sqlx_error) })
            })
            .await
    }

    pub(in crate::profiles) async fn edit_content(
        &self,
        actor: &AuthenticatedAdmin,
        recent_ms: i64,
        body: Edit,
    ) -> Result<String, DatabaseError> {
        let query = sqlx::query_scalar(
            "SELECT public.fct_edit_legal_content($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11)",
        )
        .bind(actor.user_id)
        .bind(actor.session_id)
        .bind(actor.credential_id)
        .bind(recent_ms)
        .bind(body.slug)
        .bind(body.expected_version)
        .bind(body.draft_revision)
        .bind(body.action.as_str())
        .bind(body.translations.map(sqlx::types::Json))
        .bind(body.review_reference)
        .bind(body.document_date);
        self.database
            .transaction(move |c| {
                Box::pin(async move { query.fetch_one(c).await.map_err(map_sqlx_error) })
            })
            .await
    }
}
