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
    use crate::infra::crypto::sha256_hex;
    use std::collections::{BTreeMap, HashSet};

    #[derive(serde::Deserialize)]
    struct SeedDocument {
        slug: String,
        version: String,
        consent_type: Option<String>,
        translations: BTreeMap<String, String>,
    }

    #[test]
    fn archived_consent_urls_and_digests_match_the_imported_texts() {
        let documents: Vec<SeedDocument> =
            serde_json::from_str(include_str!("../../db/005_legal_seed.json")).expect("legal seed");
        let archive = include_str!("../../db/004_insert_postgres.sql");
        let mut urls = HashSet::new();
        assert_eq!(documents.len(), 6);
        for kind in ConsentType::ALL {
            let name = kind.as_str();
            let document = documents
                .iter()
                .find(|doc| doc.consent_type.as_deref() == Some(name))
                .expect("missing consent document");
            let slug = &document.slug;
            let version = &document.version;
            for language in Language::ALL {
                let lang = language.as_str();
                let digest = sha256_hex(document.translations[lang].as_bytes());
                let url = format!("https://www.histae.com/{lang}/legal/{slug}/{version}/");
                let row = format!("('{name}', '{version}', '{lang}', '{url}', '{digest}')");
                assert!(
                    archive.contains(&row),
                    "missing translation for {slug}/{lang}"
                );
                assert!(urls.insert(url));
            }
        }
    }
}
