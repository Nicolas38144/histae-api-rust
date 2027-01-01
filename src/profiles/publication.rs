//! Administrative publication is separate from collecting a user's decision.
pub(super) mod content;

use axum::{
    Router,
    extract::Extension,
    http::StatusCode,
    routing::{get, patch},
};
use serde::{Deserialize, Deserializer, de::Error};
use time::Date;

use super::{domain::ConsentType, pg::PgProfileRepository};
use crate::{
    config::LegalConfig,
    http::{
        error::ApiError,
        extract::{ApiDto, ValidatedJson, ValidatedQuery},
        router::HttpState,
    },
    identity::{
        admin::http::require_superadmin,
        admin::http::{AdminAuthHttpState, AdminIdentity, RecentAdminIdentity},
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
        .route("/api/public/legal", get(content::public_content))
        .route(
            "/api/admin/legal/content",
            get(content::editor).patch(content::edit),
        )
        .route(
            "/api/admin/legal/documents",
            get(admin_documents).patch(publish),
        )
        .route(
            "/api/admin/legal/documents/review-reference",
            patch(update_review_reference),
        )
        .route(
            "/api/admin/legal/documents/explicit-mode",
            patch(change_mode),
        )
        .route(
            "/api/admin/legal/documents/publications",
            get(publication_history),
        )
        .route(
            "/api/admin/legal/documents/review-references",
            get(correction_history),
        )
        .route("/api/admin/legal/documents/history", get(document_history))
        .layer(Extension(state))
        .layer(Extension(auth))
}

pub(super) type AdminEdition = (
    Option<String>,
    Option<String>,
    Option<Date>,
    Option<String>,
    Option<bool>,
    serde_json::Value,
);

async fn admin_documents(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    locale: crate::localization::http::Locale,
) -> Result<axum::Json<serde_json::Value>, ApiError> {
    require_superadmin(&actor)?;
    let editions = state.repository.admin_editions(&actor).await?;
    let archive = state.repository.archived_editions().await?;
    let language = locale.anonymous().language;
    let documents = ConsentType::ALL.map(|kind| {
        let row = editions
            .iter()
            .find(|e| e.0.as_deref() == Some(kind.as_str()));
        let (url, language) = row
            .and_then(|e| {
                archive
                    .iter()
                    .find(|a| a.consent_type == kind && Some(&a.version) == e.1.as_ref())
                    .and_then(|a| a.translations.iter().find(|t| t.language == language))
            })
            .map(|t| (t.url.clone(), language))
            .unwrap_or_else(|| state.catalog.resolve(kind, language));
        let editions = archive
            .iter()
            .filter(|e| e.consent_type == kind)
            .collect::<Vec<_>>();
        serde_json::json!({
            "consent_type": kind,
            "required_document_version": row.and_then(|e| e.1.as_ref()),
            "document_date": row.and_then(|e| e.2).map(|d| d.to_string()),
            "require_explicit":row.and_then(|e|e.4).unwrap_or(true),
            "review_reference": row.and_then(|e| e.3.as_ref()),
            "document_language": language,
            "editions": editions,
            "document_url": url
        })
    });
    let overview = editions.into_iter().map(|e| e.5).collect::<Vec<_>>();
    Ok(axum::Json(
        serde_json::json!({"documents":documents,"overview":overview}),
    ))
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
    pub document_date: Option<Date>,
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
fn calendar_date<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Date>, D::Error> {
    Option::<String>::deserialize(input)?
        .map(|value| {
            crate::shared::datetime::parse_date(&value)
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
    require_superadmin(&actor)?;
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
    require_superadmin(&actor)?;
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
        "unknown_edition" => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "legal_edition_unknown",
            "Choose a complete archived edition.",
        )),
        "invalid" => Err(ApiError::invalid_body()),
        "conflict" => Err(ApiError::new(
            StatusCode::CONFLICT,
            "legal_document_version_conflict",
            "Reload the document and check the published version.",
        )),
        "mode_conflict" => Err(ApiError::new(
            StatusCode::CONFLICT,
            "legal_explicit_mode_conflict",
            "Reload the document and check its consent mode.",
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModeChange {
    pub consent_type: ConsentType,
    pub expected_version: String,
    pub expected_require_explicit: bool,
    pub require_explicit: bool,
    pub reason: String,
    #[serde(default)]
    pub confirm_disable: bool,
}
impl ApiDto for ModeChange {
    fn is_valid(&self) -> bool {
        valid_version(&self.expected_version)
            && self.expected_require_explicit != self.require_explicit
            && self.confirm_disable != self.require_explicit
            && (3..=1000).contains(&self.reason.trim().chars().count())
            && !self.reason.chars().any(char::is_control)
    }
}
async fn change_mode(
    RecentAdminIdentity(actor): RecentAdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedJson(body): ValidatedJson<ModeChange>,
) -> Result<StatusCode, ApiError> {
    require_superadmin(&actor)?;
    let status = state
        .repository
        .change_mode(&actor, state.recent_ms, &body)
        .await?;
    write_response(&status)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HistoryPage {
    limit: Option<i32>,
    cursor: Option<String>,
}
impl ApiDto for HistoryPage {
    const ERROR_CODE: &'static str = "invalid_history_page";
    fn is_valid(&self) -> bool {
        (1..=100).contains(&self.limit.unwrap_or(20))
            && self
                .cursor
                .as_deref()
                .is_none_or(|c| (1..=160).contains(&c.len()))
    }
}
type HistoryResponse = Result<axum::Json<serde_json::Value>, ApiError>;
pub(super) enum HistorySource {
    Global(bool),
    Document { slug: String, section: String },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DocumentHistory {
    slug: String,
    section: String,
    limit: Option<i32>,
    cursor: Option<String>,
}

impl ApiDto for DocumentHistory {
    const ERROR_CODE: &'static str = "invalid_history_page";

    fn is_valid(&self) -> bool {
        content::valid_slug(&self.slug)
            && matches!(
                self.section.as_str(),
                "publications" | "references" | "modes" | "editions"
            )
            && (1..=100).contains(&self.limit.unwrap_or(20))
            && self.cursor.as_deref().is_none_or(|key| {
                if matches!(self.section.as_str(), "references" | "modes") {
                    valid_history_id(key)
                } else {
                    key.split_once(':').is_some_and(|(time, version)| {
                        if self.section == "editions" {
                            // Imported editions have no known publication timestamp.
                            (time == "00000000000000000000" || valid_history_time(time))
                                && content::valid_edition(version)
                        } else {
                            valid_history_time(time) && valid_version(version)
                        }
                    })
                }
            })
    }
}

fn valid_history_time(time: &str) -> bool {
    time.len() == 20
        && time.bytes().all(|c| c.is_ascii_digit())
        && time::PrimitiveDateTime::parse(
            time,
            time::macros::format_description!(
                "[year][month][day][hour][minute][second][subsecond digits:6]"
            ),
        )
        .is_ok()
}

fn valid_history_id(key: &str) -> bool {
    uuid::Uuid::try_parse(key).is_ok_and(|id| id.to_string() == key)
}

async fn document_history(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedQuery(query): ValidatedQuery<DocumentHistory>,
) -> HistoryResponse {
    require_superadmin(&actor)?;
    let source = HistorySource::Document {
        slug: query.slug,
        section: query.section,
    };
    history_page(
        actor,
        state,
        HistoryPage {
            limit: query.limit,
            cursor: query.cursor,
        },
        source,
    )
    .await
}

async fn publication_history(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedQuery(page): ValidatedQuery<HistoryPage>,
) -> HistoryResponse {
    history(actor, state, page, false).await
}
async fn correction_history(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedQuery(page): ValidatedQuery<HistoryPage>,
) -> HistoryResponse {
    history(actor, state, page, true).await
}
async fn history(
    actor: crate::identity::admin::service::AuthenticatedAdmin,
    state: PublicationState,
    page: HistoryPage,
    corrections: bool,
) -> HistoryResponse {
    require_superadmin(&actor)?;
    if let Some(key) = page.cursor.as_deref() {
        let valid = if corrections {
            valid_history_id(key)
        } else {
            let parts = key.split(':').collect::<Vec<_>>();
            matches!(parts.as_slice(), [time, kind, edition]
                if valid_history_time(time) && ConsentType::ALL.iter().any(|k|k.as_str()==*kind)
                    && valid_version(edition))
        };
        if !valid {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "invalid_history_page",
                "Invalid history cursor.",
            ));
        }
    }
    history_page(actor, state, page, HistorySource::Global(corrections)).await
}

async fn history_page(
    actor: crate::identity::admin::service::AuthenticatedAdmin,
    state: PublicationState,
    page: HistoryPage,
    source: HistorySource,
) -> HistoryResponse {
    let limit = page.limit.unwrap_or(20);
    let mut rows = state
        .repository
        .legal_history(
            &actor,
            source,
            page.cursor,
            limit.checked_add(1).ok_or_else(ApiError::internal)?,
        )
        .await?;
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next = if more {
        rows.last().map(|r| r.1.clone())
    } else {
        None
    };
    let items = rows.into_iter().map(|r| r.0).collect::<Vec<_>>();
    Ok(axum::Json(
        serde_json::json!({"items":items,"next_cursor":next}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn document_history_distinguishes_imported_editions_from_legacy_publications() {
        let valid = |section: &str, cursor: &str| {
            DocumentHistory {
                slug: "terms-of-use".into(),
                section: section.into(),
                limit: Some(1),
                cursor: Some(cursor.into()),
            }
            .is_valid()
        };
        let edition = format!("ed-{}", "a".repeat(40));
        assert!(valid(
            "editions",
            &format!("00000000000000000000:{edition}")
        ));
        assert!(valid(
            "editions",
            &format!("20240229101730500100:{edition}")
        ));
        assert!(valid("publications", "20240229101730500100:v1"));
        assert!(!valid("publications", "00000000000000000000:v1"));
        assert!(!valid("publications", "20260229101730500100:v1"));
        assert!(!valid("editions", "20240229101730500100:v1"));
        assert!(!valid("editions", "00000000000000000000:ed-bad"));
    }

    #[test]
    fn relaxing_explicit_consent_requires_confirmation_and_a_reason() {
        let mut change: ModeChange = serde_json::from_value(json!({
            "consent_type":"location_consent", "expected_version":"v1",
            "expected_require_explicit":true, "require_explicit":false, "reason":"Legacy client"
        }))
        .unwrap();
        assert!(!change.is_valid());
        change.confirm_disable = true;
        assert!(change.is_valid());
        change.reason = "  ".into();
        assert!(!change.is_valid());
        change.reason = "Legacy client".into();
        change.expected_require_explicit = false;
        assert!(!change.is_valid());
        change.require_explicit = true;
        assert!(!change.is_valid());
        change.confirm_disable = false;
        assert!(change.is_valid());
    }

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
    fn version_and_date_must_match_the_publication_contract() {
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
