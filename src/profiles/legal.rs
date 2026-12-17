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
                let (document_url, document_language) = self.resolve(kind, language);
                Ok(PublicLegalDocument {
                    consent_type: kind,
                    required_document_version: edition.version.clone(),
                    document_url,
                    document_language,
                    document_date: edition.date,
                })
            })
            .collect()
    }
}
