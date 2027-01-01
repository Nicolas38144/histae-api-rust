# Consignes pour histae-api-rust

Ces consignes couvrent le dépôt de l’API, ses workers et ses outils. Exécuter les commandes depuis la racine.
Commencer par le [guide local](docs/development/development.md) et l’[architecture](docs/development/architecture.md).

## Environnement

- Laisser rustup appliquer [rust-toolchain.toml](rust-toolchain.toml) (Rust 1.100.0). Le crate utilise l’édition 2024, Axum, Tokio et SQLx 0.9.1. Garder `Cargo.lock` cohérent et utiliser `--locked`.
- Pour la pile locale sous Debian 13, préparer les rôles et les secrets selon le guide local. Utiliser ensemble `compose.yaml` et `compose.dev.yaml`. Préserver le fichier `.env` existant.
- Sur la pile démarrée, lancer `bash scripts/smoke-api.sh`. Vérifier séparément `GET /health/ready` et les quatre entrées de `GET /api/legal/documents` avant un test d’inscription.

## Modifier le backend

- Partir de [src/app/api/router.rs](src/app/api/router.rs) puis du domaine concerné. Dans chaque domaine, garder la validation HTTP et les erreurs dans `http.rs`, les règles dans `domain.rs` et `service.rs`, le port dans `store.rs`, les requêtes et transactions dans `pg.rs`.
- PostgreSQL fait autorité. Préserver l’ordre des verrous du domaine et revalider les droits après attente. Inscrire les effets différés dans l’outbox de la même transaction. Effectuer les appels aux boutiques et au stockage hors des verrous SQL.
- Pour une évolution du schéma, ajouter une migration dans [db/](db/) et l’enregistrer dans [le migrateur](src/infra/migrations.rs). Préserver les empreintes des migrations appliquées. Vérifier création, mise à niveau et second passage sur une base jetable.
- Utiliser [les conversions partagées](src/shared/datetime.rs) avec `time::Date` pour les dates civiles et `OffsetDateTime` en UTC pour les instants. Préserver la précision des curseurs et les formats JSON existants.
- Garder les quotas distribués dans Valkey. Les événements SSE invitent le client à relire l’état persistant. Conserver les photos en stockage privé. Exclure secrets, données personnelles et URL signées des journaux, exemples et rapports.

## Contrats avec les clients

- Pour une route, synchroniser le [contrat HTTP](docs/api/http-contract.md), les [collections Postman FR et EN](postman/README.md) et [l’inventaire](tests/route_inventory.rs). Revoir le nombre attendu de routes. Pour l’administration, actualiser aussi la [matrice des droits](docs/api/admin-permissions.md).
- Couvrir les statuts, erreurs, permissions et corps JSON avec le test de domaine. Préserver les clients mobiles déjà distribués. Pour un changement partagé, consulter le [guide d’intégration](docs/deployment/integration.md).
- Aligner [les exemples de profils](tests/contract/shared-profiles.json) avec `tests-contract.json` de l’app et du dashboard. Le [workflow interprojets](.github/workflows/release-contracts.yml) compare aussi les langues et slugs du site au [catalogue juridique initial](db/005_legal_seed.json).

## Vérifier

Cibler d’abord les suites touchées, puis reprendre les contrôles de la [CI](.github/workflows/backend.yml) selon le périmètre.

```sh
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --lib --test http_contract --test route_inventory
```

- Pour une route de découverte, ajouter `cargo test --locked --test discovery_contract`. Pour la suite générale, préparer les dépendances du codec selon le [guide des tests](tests/README.md) avant `cargo test --locked --all-targets`.
- Ne conserver ni versionner de fichiers Dart (`.dart`) dans les tests de l’API. Pour les vérifications locales uniquement, les créer si nécessaire dans un répertoire temporaire hors du dépôt et les supprimer après usage.
- Pour le SQL, suivre la procédure PostgreSQL isolée du même guide. Pour Valkey et S3, utiliser `bash scripts/verify-local-services.sh` sur des services de test. Utiliser exclusivement des données fictives et des environnements isolés pour toute suite qui écrit.

## Fin de tâche

- Si les commandes, les contrats ou les parcours changent, actualiser les guides concernés et la [feuille de route](ROADMAP.md). Dater les validations et préciser leur environnement.
- Résumer les modifications, les vérifications effectuées et les limites restantes. Terminer chaque réponse par une proposition de message de commit en anglais pour chaque projet concerné.
