use crate::config::LegalConfig;
use crate::localization::{Language, legal::LegalTranslations};

use super::domain::{ConsentType, PublicLegalDocument};
use super::service::ProfileError;
use super::store::PublishedEdition;

/// Only the URLs and their translation rules are process-local.
#[derive(Clone)]
pub(super) struct LegalDocumentCatalog {
    config: LegalConfig,
    translations: LegalTranslations,
}

impl LegalDocumentCatalog {
    pub(super) fn new(config: LegalConfig) -> Self {
        Self {
            config,
            translations: LegalTranslations::default(),
        }
    }

    pub(super) fn with_translations(mut self, translations: LegalTranslations) -> Self {
        self.translations = translations;
        self
    }

    pub(super) fn resolve(&self, kind: ConsentType, language: Language) -> (String, Language) {
        self.translations
            .resolve(kind, &kind.document_url(&self.config), language)
    }

    pub(super) fn documents(
        &self,
        language: Language,
        editions: &[PublishedEdition],
    ) -> Result<Vec<PublicLegalDocument>, ProfileError> {
        ConsentType::ALL
            .into_iter()
            .map(|kind| {
                let edition = editions
                    .iter()
                    .find(|e| e.kind == kind)
                    .ok_or(ProfileError::CatalogueIncomplete)?;
                let (document_url, document_language, document_sha256) = if let Some(item) =
                    edition.translations.iter().find(|t| t.language == language)
                {
                    (item.url.clone(), language, Some(item.sha256.clone()))
                } else if edition.version.starts_with("ed-") {
                    return Err(ProfileError::CatalogueIncomplete);
                } else {
                    let (url, locale) = self.resolve(kind, language);
                    (url, locale, None)
                };
                Ok(PublicLegalDocument {
                    consent_type: kind,
                    required_document_version: edition.version.clone(),
                    document_url,
                    document_sha256,
                    document_language,
                    document_date: edition.date,
                })
            })
            .collect()
    }
}

#[cfg(feature = "webauthn-probe")]
#[derive(serde::Serialize)]
pub(super) struct Edition {
    pub consent_type: ConsentType,
    pub version: String,
    pub translations: Vec<super::store::LegalTranslation>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn archived_versions_have_all_languages_and_distinct_paths() {
        let data: Vec<Value> =
            serde_json::from_str(include_str!("../../db/editions.json")).expect("manifest");
        let mut urls = std::collections::HashSet::new();
        for kind in ConsentType::ALL {
            assert!(data.iter().any(|e| e["consent_type"] == kind.as_str()));
        }
        for edition in data {
            let translations: Vec<super::super::store::LegalTranslation> =
                serde_json::from_value(edition["translations"].clone()).expect("translations");
            for lang in Language::ALL {
                let item = translations
                    .iter()
                    .find(|t| t.language == lang)
                    .expect("translation");
                assert!(urls.insert(item.url.clone()));
                assert_eq!(item.sha256.len(), 64);
                assert!(item.url.ends_with(&format!(
                    "/{}/",
                    edition["version"].as_str().expect("version")
                )));
            }
        }
    }
}
