//! Administrative publication is separate from collecting a user's decision.
use axum::{
    Router,
    extract::Extension,
    http::StatusCode,
    routing::{get, patch},
};
use chrono::{Datelike, NaiveDate};
use serde::{Deserialize, Deserializer, de::Error};

use super::{domain::ConsentType, pg::PgProfileRepository};
use crate::{
    config::LegalConfig,
    http::{
        error::ApiError,
        extract::{ApiDto, ValidatedJson},
        router::HttpState,
    },
    identity::{
        admin::http::{AdminAuthHttpState, AdminIdentity, RecentAdminIdentity},
        admin_role::AdminRole,
    },
    infra::postgres::Database,
};

#[derive(Clone)]
struct PublicationState {
    repository: PgProfileRepository,
    catalog: super::legal::LegalDocumentCatalog,
    recent_ms: i64,
}

pub fn routes(
    database: Database,
    configured: LegalConfig,
    translations: crate::localization::legal::LegalTranslations,
    auth: AdminAuthHttpState,
) -> Router<HttpState> {
    let state = PublicationState {
        repository: PgProfileRepository::new(database),
        catalog: super::legal::LegalDocumentCatalog::new(configured)
            .with_translations(translations),
        recent_ms: auth.recent_authentication_ms(),
    };
    Router::new()
        .route(
            "/api/admin/legal/documents",
            get(admin_documents).patch(publish),
        )
        .route(
            "/api/admin/legal/documents/review-reference",
            patch(update_review_reference),
        )
        .layer(Extension(state))
        .layer(Extension(auth))
}

pub(super) type AdminEdition = (String, String, Option<NaiveDate>, Option<String>);

async fn admin_documents(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    locale: crate::localization::http::Locale,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    if actor.role != AdminRole::Superadmin {
        return Err(forbidden());
    }
    let editions = state.repository.admin_editions().await?;
    let language = locale.anonymous().language;
    let documents = ConsentType::ALL.map(|kind| {
        let row = editions.iter().find(|e| e.0 == kind.as_str());
        let (url, language) = state.catalog.resolve(kind, language);
        serde_json::json!({
            "consent_type": kind,
            "required_document_version": row.map(|e| &e.1),
            "document_date": row.and_then(|e| e.2),
            "review_reference": row.and_then(|e| e.3.as_ref()),
            "document_language": language,
            "document_url": url
        })
    });
    Ok(axum::Json(serde_json::json!({"documents":documents})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Publication {
    pub consent_type: ConsentType,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expected_version: Option<String>,
    pub review_reference: String,
    pub document_version: String,
    #[serde(deserialize_with = "calendar_date")]
    pub document_date: Option<NaiveDate>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ReviewReferenceUpdate {
    pub consent_type: ConsentType,
    pub expected_version: String,
    #[serde(deserialize_with = "Option::deserialize")]
    pub expected_review_reference: Option<String>,
    pub review_reference: String,
}

// Require the key, including an explicit null when removing a date.
fn calendar_date<'de, D: Deserializer<'de>>(input: D) -> Result<Option<NaiveDate>, D::Error> {
    Option::<String>::deserialize(input)?
        .map(|value| {
            value
                .parse::<NaiveDate>()
                .ok()
                .filter(|date| date.year() > 0 && value.len() == 10 && date.to_string() == value)
                .ok_or_else(|| D::Error::custom("invalid document date"))
        })
        .transpose()
}

fn valid_version(value: &str) -> bool {
    value.len() <= 64
        && value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn valid_review_reference(value: &str) -> bool {
    !value.is_empty()
        && value.trim() == value
        && value.chars().count() <= 128
        && !value.chars().any(char::is_control)
}

impl ApiDto for ReviewReferenceUpdate {
    fn is_valid(&self) -> bool {
        valid_version(&self.expected_version)
            && valid_review_reference(&self.review_reference)
            && self.expected_review_reference.as_deref() != Some(self.review_reference.as_str())
    }
}

impl ApiDto for Publication {
    fn is_valid(&self) -> bool {
        self.expected_version.as_deref().is_none_or(valid_version)
            && valid_version(&self.document_version)
            && self.expected_version.as_deref() != Some(self.document_version.as_str())
            && valid_review_reference(&self.review_reference)
    }
}

fn forbidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "admin_action_forbidden",
        "Superadministrator access is required.",
    )
}

async fn publish(
    RecentAdminIdentity(actor): RecentAdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedJson(body): ValidatedJson<Publication>,
) -> Result<StatusCode, ApiError> {
    if actor.role != AdminRole::Superadmin {
        return Err(forbidden());
    }
    let status = state
        .repository
        .publish_document(&actor, state.recent_ms, &body)
        .await?;
    write_response(&status)
}

async fn update_review_reference(
    RecentAdminIdentity(actor): RecentAdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedJson(body): ValidatedJson<ReviewReferenceUpdate>,
) -> Result<StatusCode, ApiError> {
    if actor.role != AdminRole::Superadmin {
        return Err(forbidden());
    }
    let status = state
        .repository
        .update_review_reference(&actor, state.recent_ms, &body)
        .await?;
    write_response(&status)
}

fn write_response(status: &str) -> Result<StatusCode, ApiError> {
    match status {
        "published" | "updated" => Ok(StatusCode::NO_CONTENT),
        "forbidden" => Err(forbidden()),
        "session_invalid" => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "admin_session_invalid",
            "The administrator session is invalid or expired.",
        )),
        "reauthenticate" => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "admin_reauthentication_required",
            "A recent WebAuthn authentication is required.",
        )),
        "invalid" => Err(ApiError::invalid_body()),
        "conflict" => Err(ApiError::new(
            StatusCode::CONFLICT,
            "legal_document_version_conflict",
            "Reload the document and check the published version.",
        )),
        "reference_conflict" => Err(ApiError::new(
            StatusCode::CONFLICT,
            "legal_review_reference_conflict",
            "Reload the document and check the current review reference.",
        )),
        "reused" => Err(ApiError::new(
            StatusCode::CONFLICT,
            "legal_document_version_reused",
            "Choose a new document version.",
        )),
        _ => Err(ApiError::internal()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn correction_requires_a_version_and_an_explicit_previous_reference() {
        let body = json!({"consent_type":"location_consent", "expected_version":"v1",
            "expected_review_reference":null, "review_reference":"DPO-1"});
        let accepts = |value| {
            serde_json::from_value::<ReviewReferenceUpdate>(value).is_ok_and(|dto| dto.is_valid())
        };
        assert!(accepts(body.clone()));
        let mut missing = body.clone();
        missing
            .as_object_mut()
            .unwrap()
            .remove("expected_review_reference");
        assert!(!accepts(missing));
        for (field, invalid) in [
            ("expected_version", json!(null)),
            ("expected_version", json!(" v1")),
            ("expected_review_reference", json!("DPO-1")),
            ("document_version", json!("v2")),
            ("document_date", json!(null)),
            ("review_reference", json!("")),
            ("review_reference", json!("ref ")),
            ("review_reference", json!("ref\n123")),
            ("review_reference", json!("é".repeat(129))),
        ] {
            let mut change = body.clone();
            change[field] = invalid;
            assert!(!accepts(change));
        }
    }

    #[test]
    fn version_and_date_must_match_the_dashboard_contract() {
        assert!(valid_version(&"Z".repeat(64)));
        assert!(valid_version("2.0-rc_1"));
        for value in ["", " v1", "v2\n", "_first", "a/b", "é", &"Z".repeat(65)] {
            assert!(!valid_version(value));
        }
        let mut valid = json!({"consent_type":"location_consent","expected_version":"v1","document_version":"v2","review_reference":"DPO-1","document_date":null});
        let accepts =
            |body| serde_json::from_value::<Publication>(body).is_ok_and(|dto| dto.is_valid());
        assert!(accepts(valid.clone()));
        valid["document_date"] = json!("2028-02-29");
        assert!(accepts(valid.clone()));
        for (field, value) in [
            ("consent_type", "unknown"),
            ("expected_version", "v2"),
            ("expected_version", "?"),
            ("document_date", "2026-02-29"),
            ("document_date", "0000-01-01"),
            ("document_date", "2026-1-2"),
            ("managed", "true"),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = json!(value);
            assert!(!accepts(invalid));
        }
        for key in ["expected_version", "review_reference", "document_date"] {
            let mut incomplete = valid.clone();
            incomplete.as_object_mut().unwrap().remove(key);
            assert!(!accepts(incomplete));
        }
        valid["expected_version"] = serde_json::Value::Null;
        assert!(accepts(valid.clone()));
        valid["review_reference"] = json!(" ");
        assert!(!accepts(valid));
    }
}
