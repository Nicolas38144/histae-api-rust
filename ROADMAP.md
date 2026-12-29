# Feuille de route — API Rust

Point du 29 décembre 2026. Les validations ci-dessous ont eu lieu en local sur Debian 13. Les cases ouvertes concernent la livraison ou le canal d’astreinte.

## Changements récents

- [x] **28 décembre · `b6a73bb`** — Retrait de la génération OpenAPI. [L’inventaire des routes](tests/route_inventory.rs) compare les déclarations Rust, le contrat HTTP, les droits admin et les collections Postman FR/EN.
- [x] **28 décembre · `81de5af`** — Limitation des requêtes simultanées et des corps JSON, contrôle des compteurs Valkey, plafonnement de la recherche de profils et séparation de la clé des curseurs. Les challenges de revue Google Play sont à usage unique.
- [x] **27 décembre · `a6c2646`, `4bca188`, `0117705`** — Passage à Rust 1.100 et SQLx 0.9.1, remplacement de Chrono par `time`, centralisation des horloges et de la sérialisation des dates.

## Corrections et ajouts proposés

- [x] **Renforcer les contrôles HTTP communs.** Le 29 décembre, harmonisation du traitement des en-têtes répétés pour les autorisations, les sessions, l’origine, la supervision, les clés d’idempotence et les identifiants de requête. Les prérequêtes CORS reçoivent aussi les protections du navigateur. Le [rapport des 170 routes](docs/api/route-checks.md#résultats-et-corrections-du-29-décembre-2026) détaille les huit constats, les corrections et leurs limites.
- [x] **Aligner les versions de Flutter.** Le [workflow interprojets](.github/workflows/release-contracts.yml) et la CI mobile utilisent Flutter 3.50.4. Le contrat partagé passe avec `flutter pub get --enforce-lockfile`.
- [x] **Couvrir les pages vides de bout en bout.** Le 29 décembre, un essai local Flutter–Axum a confirmé la reprise après deux pages vides et 798 décisions simulées, puis l’affichage unique du profil restant. Le [workflow](tests/README.md#pages-vides-et-rotation-des-clés) vérifie séparément la pagination Rust et la reprise après trois pages vides dans l’app.
- [x] **Raccorder un webhook facultatif.** La [configuration Compose](compose.alert-webhook.yaml) lit le destinataire dans un fichier secret. Le 29 décembre, le récepteur isolé a reçu `HistaeWebhookTest` à 11 h 55 min 17 s UTC, puis sa résolution à 11 h 55 min 19 s UTC. Les délais étaient raccourcis pour le test.
- [ ] **Astreinte.** Choisir le canal, configurer le relais privé et confirmer avec le destinataire les deux notifications selon le [guide de supervision](docs/operations/observability.md#webhook-privé).

## Tests à effectuer

- [x] **Routeur assemblé sur base jetable.** Le 29 décembre, les 170 opérations sur 138 chemins ont fourni les réponses attendues sans session. Les contrôles couvrent aussi les 73 réponses `HEAD`, les listes `Allow`, les 36 mutations admin sous session avec origine répétée, les 23 exigences d’authentification récente et les 14 accès réservés au superadmin. Le [lanceur PostgreSQL](tests/README.md#postgresql-isolé) inclut désormais cette vérification.
- [x] **Régression locale du 29 décembre.** Sur Debian 13, 434 tests Rust, 122 tests sur PostgreSQL/PostGIS isolé, 4 sur Valkey et 1 sur RustFS ont réussi. Formatage, compilation avec et sans fonctionnalités par défaut et Clippy passent. Aucun appel à la production.
- [x] **Contrat HTTP.** Les 51 tests de `route_inventory`, `http_contract`, `profiles_contract` et `discovery_contract` passent. La saturation des 256 requêtes ou des huit traitements photo renvoie `503` avec `Retry-After`. Les places redeviennent disponibles après expiration ou annulation. Le test Flutter s’exécute séparément.
- [x] **Services isolés.** Les [suites](tests/README.md) passent avec PostgreSQL/PostGIS, Valkey et RustFS jetables. Découverte (12), revue Google Play (11), Valkey (4), codec (6) et S3 (1). Un seul des deux usages concurrents du challenge aboutit, le rejeu échoue et le compteur Valkey repart à un après expiration.
- [x] **Plusieurs répliques en local.** Des routeurs Axum indépendants reprennent le même curseur avec la [clé de découverte partagée](docs/deployment/production-secrets.md#clé-des-curseurs). Après rotation JWT, un jeton renouvelé permet de poursuivre. Seule la rotation de la clé de découverte entraîne `400 invalid_cursor`.
- [x] **Livraison coordonnée en local.** Les étapes de contrôle du workflow ont été reproduites sur les révisions ci-dessous. Les exemples de profils, les six slugs et les quatre langues concordent. Les suites `profiles_postgres` et `outbox_postgres` passent sur base migrée, y compris les six fiches, les quatre consentements, la lecture d’une archive après publication et la 404 d’une édition inconnue.
- [x] **Recette et livraison.** Exécuter le workflow GitHub sur le commit API final et les trois SHA clients retenus. Confirmer les rotations sur plusieurs processus déployés et suivre la [vérification de livraison](docs/deployment/integration.md#vérifier-la-livraison) avec les clients connectés à la même base de recette.

### Révisions vérifiées les 28 et 29 décembre 2026

| Projet | Révision locale | Vérifications |
| --- | --- | --- |
| API Rust | `1390d5287d916cd6cb6259063ddbe96c3f2f5594` avec les changements de ce lot | Rust 1.100.0, formatage, compilation avec et sans fonctionnalités par défaut, Clippy, 286 tests unitaires, contrats et intégrations ci-dessus |
| App | `e43d064c917f9e3b9fea8792f9d34062f05090f7` | Flutter 3.50.4, 56 tests du contrat, de la découverte, des consentements et du lecteur juridique, plus le test Flutter–Axum |
| Dashboard | `8db67ef6842310db945bc4dfcf67ec53230907a7` | Node 24, pnpm 12.11.2, 33 tests Vitest du contrat et des fiches légales |
| Site | `1674b87709cbac37900709e19b0ea326d4f0a097` | Node 24, pnpm 12.10.1, export local et quatre tests Chromium du lecteur avec réponses simulées |
