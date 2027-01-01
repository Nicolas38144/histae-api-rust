# Consolidation de l’API — 19 et 20 décembre 2026

Ce bilan historique concerne les évolutions 010 et 011 du serveur. Pour une installation
actuelle, consulter [le guide de reprise](../database/adoption.md).

## Évolutions de l’API

| Migration | Transformation |
| --- | --- |
| `010_profile_lock.sql` | Deux colonnes et un trigger. Profils historiques verrouillés, révision UUID aléatoire. Profils nouveaux sans sexe déverrouillés. Aucun changement de valeur du sexe. |
| `011_legal_archive.sql` | Registre, contraintes et trigger d'immutabilité. 16 traductions pour les quatre types de consentement. Mise à jour de la fonction administrative de publication. Aucune décision juridique ni preuve utilisateur créée. |

| HTTP | Évolution |
| --- | --- |
| `PATCH /api/users/me/profile/bio` | Nouveau. `{bio: string \| null}`. Succès 200. |
| `PATCH /api/users/me/profile/sex` | Nouveau. `{sex: male \| female \| other}`. Succès 200. Refus 403 si consentement manquant, 409 si verrou. |
| `GET /api/users/me` | Ajout de `sex_locked`. |
| `GET /api/admin/users/:id` | Ajout de `identity_revision` (null si profil absent). |
| `PATCH /api/admin/users/:id/profile-identity` | `expected_identity_revision` exigé. Conflit de révision 409. |
| `GET /api/legal/documents` et `GET /api/users/me/consents` | Nouvelle métadonnée `document_sha256` pour une archive, URL propre à la version et à la langue. |
| `GET /api/admin/legal/documents` | Ajout des éditions disponibles et de leurs traductions. |
| `PATCH /api/admin/legal/documents` | 400 `legal_edition_unknown` pour une édition non archivée. |
| `PUT /api/users/me/consents` | Le retrait reste compatible avec une réponse HTTP 204. |

## Vérifications du 20 décembre sous Linux

| Contrôle | Résultat |
| --- | --- |
| API Rust | Formatage, compilation avec et sans fonctionnalités par défaut, Clippy toutes fonctionnalités avec avertissements bloquants, 391 tests et compilation Docker en mode release réussis. |
| Base de données | 119 tests PostgreSQL/PostGIS réussis. La vérification complémentaire de la migration géographique a préservé la ligne initiale et ses horodatages. Vérification des rôles sur installation neuve, seconde exécution et réinitialisation. Accès applicatif en lecture seule aux traductions juridiques. |
| Restauration | Passage du schéma initial puis de la version 009 à 011 sur deux copies distinctes. Les deux essais ont conservé le profil historique, les preuves et les comptages des 69 tables contrôlées. Registre et révisions stables au second passage. |
| Services | Configurations Compose et règles Prometheus validées. Quatre tests Valkey et un test RustFS réussis. |


Pour la recette actuelle, voir les [tests de contrat et d’intégration](../../tests/README.md).
