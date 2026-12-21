//! Only a published snapshot is visible on the public endpoint. Drafts are read
//! and changed through the administrator's database session guard.
use super::{
    AdminIdentity, ApiDto, ApiError, Extension, NaiveDate, PublicationState, RecentAdminIdentity,
    StatusCode, ValidatedJson, ValidatedQuery, calendar_date, require_superadmin,
    valid_review_reference, valid_version, write_response,
};
use crate::localization::Language;
use axum::Json;
use serde::Deserialize;
use serde_json::Value;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Document {
    slug: String,
}
impl ApiDto for Document {
    fn is_valid(&self) -> bool {
        valid_slug(&self.slug)
    }
}

pub(super) fn valid_slug(slug: &str) -> bool {
    matches!(
        slug,
        "terms-of-use"
            | "privacy-policy"
            | "sensitive-data-consent"
            | "location-consent"
            | "acceptable-use-policy"
            | "law-enforcement-policy"
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ContentQuery {
    slug: String,
    language: Language,
    version: Option<String>,
}
impl ApiDto for ContentQuery {
    fn is_valid(&self) -> bool {
        valid_slug(&self.slug) && self.version.as_deref().is_none_or(valid_edition)
    }
}

pub(super) fn valid_edition(version: &str) -> bool {
    version.strip_prefix("ed-").is_some_and(|digest| {
        digest.len() == 40
            && digest
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

fn missing() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "legal_content_not_found",
        "Legal edition not found.",
    )
}

pub(super) async fn public_content(
    Extension(state): Extension<PublicationState>,
    ValidatedQuery(q): ValidatedQuery<ContentQuery>,
) -> Result<Json<Value>, ApiError> {
    let value = state
        .repository
        .public_content(q.slug, q.language.as_str(), q.version)
        .await?;
    Ok(Json(value.ok_or_else(missing)?))
}

pub(super) async fn editor(
    AdminIdentity(actor): AdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedQuery(q): ValidatedQuery<Document>,
) -> Result<Json<Value>, ApiError> {
    require_superadmin(&actor)?;
    let value = state.repository.legal_editor(&actor, q.slug).await?;
    Ok(Json(value.ok_or_else(super::forbidden)?))
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub(in crate::profiles) enum Action {
    Save,
    Review,
    Publish,
    Discard,
}
impl Action {
    pub(in crate::profiles) fn as_str(self) -> &'static str {
        match self {
            Self::Save => "save",
            Self::Review => "review",
            Self::Publish => "publish",
            Self::Discard => "discard",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::profiles) struct Edit {
    pub(in crate::profiles) slug: String,
    pub(in crate::profiles) action: Action,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(in crate::profiles) expected_version: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub(in crate::profiles) draft_revision: Option<Uuid>,
    pub(in crate::profiles) translations: Option<std::collections::BTreeMap<String, String>>,
    pub(in crate::profiles) review_reference: Option<String>,
    #[serde(default, deserialize_with = "calendar_date")]
    pub(in crate::profiles) document_date: Option<NaiveDate>,
}
fn valid_text(text: &str, action: Action) -> bool {
    text.len() <= 65_536
        && !text.contains(['\0', '\r'])
        && !text.starts_with('\u{feff}')
        && (matches!(action, Action::Save)
            || text
                .strip_prefix("# ")
                .is_some_and(|s| s.chars().next().is_some_and(|ch| !ch.is_whitespace())))
}

impl ApiDto for Edit {
    fn is_valid(&self) -> bool {
        if !valid_slug(&self.slug) || !self.expected_version.as_deref().is_none_or(valid_version) {
            return false;
        }
        let no_review = self.review_reference.is_none() && self.document_date.is_none();
        match self.action {
            Action::Save | Action::Review => {
                no_review
                    && self.translations.as_ref().is_some_and(|map| {
                        map.len() == 4
                            && Language::ALL.iter().all(|lang| {
                                map.get(lang.as_str())
                                    .is_some_and(|text| valid_text(text, self.action))
                            })
                    })
            }
            Action::Publish => {
                self.translations.is_none()
                    && self.draft_revision.is_some()
                    && self
                        .review_reference
                        .as_deref()
                        .is_some_and(valid_review_reference)
            }
            Action::Discard => {
                no_review && self.translations.is_none() && self.draft_revision.is_some()
            }
        }
    }
}

pub(super) async fn edit(
    RecentAdminIdentity(actor): RecentAdminIdentity,
    Extension(state): Extension<PublicationState>,
    ValidatedJson(body): ValidatedJson<Edit>,
) -> Result<StatusCode, ApiError> {
    require_superadmin(&actor)?;
    let status = state
        .repository
        .edit_content(&actor, state.recent_ms, body)
        .await?;
    write_response(&status)
}
