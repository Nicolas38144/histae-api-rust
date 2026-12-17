use crate::config::LegalConfig;
use crate::localization::{Language, legal::LegalTranslations};

use super::domain::{ConsentType, PublicLegalDocument};

/// Immutable document metadata, independent of accounts and consent evidence.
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

    pub(super) fn published(&self, editions: Vec<super::store::PublishedEdition>) -> Self {
        let mut catalog = self.clone();
        let config = &mut catalog.config;
        for edition in editions {
            let dates = &mut config.document_dates;
            let (version, date) = match edition.kind {
                ConsentType::TermsOfServiceAcceptance => {
                    (&mut config.terms_version, &mut dates.terms)
                }
                ConsentType::PrivacyNoticeAcknowledgement => {
                    (&mut config.privacy_version, &mut dates.privacy)
                }
                ConsentType::SensitiveDataConsent => (
                    &mut config.sensitive_data_consent_version,
                    &mut dates.sensitive_data,
                ),
                ConsentType::LocationConsent => {
                    (&mut config.location_consent_version, &mut dates.location)
                }
            };
            *version = edition.version;
            *date = edition.date;
        }
        catalog
    }

    pub(super) fn config(&self) -> &LegalConfig {
        &self.config
    }

    pub(super) fn document(
        &self,
        consent_type: ConsentType,
        language: Language,
    ) -> PublicLegalDocument {
        let (document_url, document_language) = self.translations.resolve(
            consent_type,
            &consent_type.document_url(&self.config),
            language,
        );
        PublicLegalDocument {
            consent_type,
            required_document_version: consent_type.version(&self.config).to_owned(),
            document_url,
            document_language,
            document_date: consent_type.document_date(&self.config),
        }
    }

    pub(super) fn documents(&self, language: Language) -> Vec<PublicLegalDocument> {
        ConsentType::ALL
            .into_iter()
            .map(|kind| self.document(kind, language))
            .collect()
    }
}
