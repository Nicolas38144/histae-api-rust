# Tester l’API

[Documentation](../docs/README.md) · [Développement](../docs/development/development.md) · [Livraison](../docs/deployment/container-deployment.md#validation-de-la-livraison)

Exécuter les commandes depuis la racine du dépôt. Utiliser des données fictives et une cible de
développement isolée. Les suites d’intégration modifient des données ; ne pas les diriger vers la production.

## Contrats partagés par les quatre projets

```bash
python3 scripts/openapi-contract.py
python3 -m unittest discover -s tests -p test_openapi_contract.py
python3 scripts/openapi-contract.py --workspace ..
```

Les deux premières commandes contrôlent le contrat dans le dépôt API. La dernière suppose que les
quatre dépôts sont voisins. Elle vérifie notamment les valeurs du lecteur juridique du site et les
jeux de données communs au dashboard et à Flutter. Ces contrôles ne démarrent aucune application.

Pour les documents légaux, compléter par les scénarios [PostgreSQL isolés](#postgresql-isolé)
de [tests/outbox_postgres/legal.rs](outbox_postgres/legal.rs) et la [recette des clients](../docs/deployment/integration.md#vérifier-la-livraison).

## Suites

| Niveau | Emplacement | Vérifie |
| --- | --- | --- |
| Unitaire | Modules `#[cfg(test)]` de `src/` | Règles métier, configuration, cryptographie et cycles de vie |
| Contrat HTTP | `*_contract.rs`, `http_contract.rs` | Statuts, JSON, validation, authentification et permissions |
| Inventaire | `route_inventory.rs` | Correspondance des routes Axum, du contrat et des collections Postman FR/EN |
| PostgreSQL | Suites activées par `postgres-integration` | Requêtes, contraintes, migrations, verrous et concurrence |
| Valkey / S3 | `redis_integration`, `media_integration` | Adaptateurs sur services locaux |
| Codec | `photo_codec.rs`, `fixtures/photos/` | Conversion, formats, taille, métadonnées et gestion du processus Node |
| Comparaison | `contract_harness.rs`, `contract/corpus/` | Corpus explicite contre deux API isolées |
| Smoke | `scripts/smoke-api.sh` | Santé, authentification, validation et route inexistante sur l’API assemblée |

L’inventaire des routes ne remplace pas les tests de permissions ou de réponses JSON.
Les mesures de performance sont décrites dans [Performance SQL](../docs/database/sql-performance.md)
et [Test de charge](../docs/testing/load-testing.md).

## GitHub Actions

Le [workflow Backend](../.github/workflows/backend.yml) vérifie d’abord les secrets suivis par Git
et le contrat OpenAPI. Trois tâches s’exécutent ensuite en parallèle. `quality` contrôle le code Rust,
`tests` exécute les suites de tests et `runtime` construit les images et vérifie les rôles et la restauration.
Le contrôle final `backend` exige la réussite des quatre tâches précédentes.

Seuls les push sur `main` alimentent le cache des dépendances Rust compilées du job `tests`.
Cargo recompile le code du projet et exécute les tests à chaque passage. Le lancement
hebdomadaire vérifie aussi la compilation sans ce cache.

Le job `runtime` alimente les caches Docker sur les push sur `main`. Buildx conserve les couches
de l’API, de PostgreSQL/PostGIS et du vérificateur de boutiques dans trois caches distincts.
Le job `tests` utilise le cache PostgreSQL en lecture seule. Pour l’API, le Dockerfile compile
les dépendances en mode `release` avant de copier `src/` et `db/`. Une modification de ces
répertoires relance la compilation de l’API et de ses outils à partir des dépendances en cache.

## Fusion automatique des PR Dependabot

Le [workflow de fusion](../.github/workflows/dependabot-auto-merge.yml) attend la réussite de **Backend et RustSec**.
Il accepte une PR vers `main` avec un seul commit vérifié de Dependabot si toutes les mises à jour
sont mineures ou correctives. Une mise à jour majeure, Docker, Docker Compose ou de type indéterminé
laisse toute la PR en attente de validation manuelle.

Les tâches attendues, les contrôles et les statuts publiés doivent réussir sur le même commit.
Adapter `workflows` et `EXPECTED` lors d’un changement de nom dans la CI. Si un contrôle externe se
termine tardivement, relancer le workflow de fusion. GitHub doit autoriser la fusion par squash et
l’écriture du workflow. Les revues obligatoires restent applicables. Aucune approbation automatique.

## Contrôles sans stockages externes

```bash
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --lib --test http_contract --test route_inventory
```

WebAuthn est activé par défaut via `webauthn-probe`. `--no-default-features` vérifie la compilation
des outils sans WebAuthn ; le démarrage de l’API complète l’exige.
Cibler un domaine avec `--test <nom_du_fichier_sans_rs>`, par exemple :

```bash
cargo test --locked --test matches_contract --test mobile_auth_contract --test profiles_contract
```

Les tests HTTP de fournisseurs utilisent des serveurs simulés locaux. Leur réussite ne prouve pas
la livraison d’un SMS, d’un push ou la validité d’un achat sur appareil.

## PostgreSQL isolé

Le lanceur crée son propre PostgreSQL/PostGIS sur une adresse loopback et un port aléatoire.
Il génère des identifiants temporaires, prépare les rôles séparés et lance le migrateur réel sur
une base neuve. Il exécute les suites applicatives avec
`histae_app`, puis les fixtures qui créent leur propre base avec l’administrateur temporaire.
La base, les conteneurs et les identifiants temporaires sont supprimés à la fin.

Préparer localement l’image PostgreSQL définie dans le dépôt, puis compiler le migrateur :

```bash
sudo docker build --pull -t histae-postgres:18.7-postgis3.7.0 docker/postgres
cargo build --locked --bin db-migrate
sudo -v
python3 scripts/verify-continuation-postgres.py --sudo-docker \
  --native-migrator target/debug/db-migrate
```

Avec un accès Docker déjà administré, omettre `sudo -v` et `--sudo-docker`.
Cargo reste exécuté par l’utilisateur courant. Le lanceur vérifie la présence des images avant
création et refuse de télécharger implicitement une image manquante.

Pour cibler des suites sur un schéma neuf :

```bash
python3 scripts/verify-continuation-postgres.py --sudo-docker \
  --native-migrator target/debug/db-migrate \
  --test matches_postgres --test notifications_postgres
```

`--postgres-image` sélectionne une autre image locale compatible. Pour tester le migrateur d’une
image API reconstruite depuis les sources, omettre `--native-migrator` et préciser `--api-image`.
Le test PostgreSQL de `media_integration` est inclus ; son test S3 nécessite le stockage objet séparément.

`outbox_postgres` vérifie la stabilité du schéma après deux réexécutions, les identifiants des événements
et la réparation d’un index invalide. Cette cible inclut aussi le passage en échec
définitif de trois invalidations, la reprise SSE et la publication concurrente
des éditions. Les erreurs de registre et de publication simulées sont attendues.
Le lanceur ne publie l’édition de localisation fictive que pour la suite
`localization_postgres`. Suivre [la répétition sur archive](../docs/database/adoption.md)
pour les modes `--fixture` et `--fixture-v4`.

Pour les privilèges des rôles, suivre [Rôles PostgreSQL](../docs/database/postgres-roles.md#verifier-la-separation).

## Valkey, S3 et codec

Les tests de panne interrompent une connexion TCP de test et publient un message
mal formé sur le canal mobile. Utiliser uniquement le lanceur isolé, jamais une
instance qui héberge des clients. Docker doit pouvoir exécuter les images du dépôt.

```bash
pnpm --dir tools/photo-codec install --frozen-lockfile
cargo test --locked --test photo_codec
bash scripts/verify-local-services.sh
```

Le lanceur valide Compose avec un fichier temporaire, exécute promtool, crée
Valkey et RustFS sur des ports éphémères de bouclage, teste le quota, les
abonnements et les URL privées, puis arrête ses propres conteneurs. Il positionne
`HISTAE_TEST_VALKEY_ISOLATED=true` uniquement pour cette cible jetable.
La suite SQL de `media_integration` est exécutée par le lanceur PostgreSQL.
Ne pas lancer globalement `cargo test --all-features` contre un `.env` local.
Les suites de création de bases et les suites applicatives requièrent des rôles différents.

## Vérificateur des achats et supervision

Le service privé Apple/Google possède ses propres tests et dépendances :

```bash
npm --prefix services/store-verifier ci --ignore-scripts
npm --prefix services/store-verifier test
```

Voir son [guide](../services/store-verifier/README.md), les [achats natifs](../docs/features/store-billing.md)
et les procédures de [supervision](../docs/operations/observability.md#test-controle-des-alertes) pour les règles
Prometheus, leur validation avec `promtool` et les essais contrôlés d’Alertmanager.

Pour les avis Rust, le [workflow RustSec](../.github/workflows/rustsec.yml)
installe l’outil isolément puis exécute `bash scripts/audit-rust.sh`.
Voir la [politique de contrôle](../docs/development/backend-audit.md#dépendances-et-politique-daudit)
avant toute modification des exclusions.

## Scénarios par fonctionnalité

| Fonctionnalité | Suites représentatives | Guide |
| --- | --- | --- |
| OTP et plafonds SMS | `otp_sweego_contract`, `otp_delivery`, `sms_safety_postgres` | [Protection SMS](../docs/features/sms-safety.md) |
| Numéros publics et exceptions | `phone_blocklist_postgres` | [Politique SMS](../docs/features/phone-blocklist.md) |
| Sessions et reprise de refresh | `mobile_auth_contract`, `mobile_identity` | [Reprise des sessions](../docs/features/refresh-recovery.md) |
| Identité et permissions admin | `route_inventory`, `moderation_postgres`, `administration_reports_postgres`, `outbox_postgres` | [Matrice et session](../docs/api/admin-permissions.md) |
| Publication légale | `profiles_contract`, `outbox_postgres` (deux instances HTTP, WebAuthn), `postgres_roles.sql`, `verify-migration-copy.sh --fixture-v5` | [Migration et publication](../docs/database/adoption.md) |
| Profil, consentements et langues | `profiles_contract`, `profiles_postgres`, `localization_postgres` | [Internationalisation](../docs/api/internationalization.md) |
| Feed, pause et exclusions | `discovery_contract`, `discovery_postgres` | [Contrat HTTP](../docs/api/http-contract.md#decouverte-matchs-et-messages) |
| Matchs, messages et crédits | `matches_contract`, `matches_postgres`, `matches_inactivity_postgres` | [Continuations](../docs/features/continuation-and-rewards.md) |
| Notifications et préférences | `notifications_postgres`, `sse_contract` | [Notifications push](../docs/features/push-notifications.md) |
| Achats et revenus | `store_billing_postgres`, `admin_metrics_postgres`, `complimentary_premium_postgres` | [Abonnements](../docs/features/store-billing.md) |
| Revue Google Play | `play_review_postgres` | [Compte de revue](../docs/features/google-play-review.md) |
| Droits et effacement | `privacy_rights_postgres`, `account_erasure_postgres`, `web_privacy_postgres` | [Contrat HTTP](../docs/api/http-contract.md#droits-effacement-et-surete) |
| SQL et outbox | `query_performance_postgres`, `outbox_postgres`, `maintenance_outbox_postgres` | [Base de données](../docs/database/database.md) |

<a id="mode-pause"></a>

### Reproduire les scénarios de la migration 009

Utiliser le [lanceur PostgreSQL isolé](../scripts/verify-continuation-postgres.py) avec un migrateur à jour. Les premières suites utilisent le rôle applicatif. La suite outbox travaille dans sa propre base jetable, où elle simule notamment un échec d’écriture d’événement. Elle ne doit jamais viser un service réel.

```bash
cargo build --locked --bin db-migrate
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate \
  --test administration_reports_postgres --test moderation_postgres \
  --test discovery_postgres --test profiles_postgres --test outbox_postgres
cargo test --locked --test route_inventory --test profiles_contract --test discovery_contract
```

La [procédure de restauration 008](../docs/database/adoption.md) vérifie séparément les preuves, les modes de compatibilité et le second passage du migrateur.

### Vérifier la pause de découverte

`discovery_postgres` couvre le refus du feed et du swipe pendant la pause, les replays, les règles
de confidentialité et les exclusions après reprise. Exécuter cette suite avec le lanceur isolé ;
`discovery_contract` vérifie les réponses HTTP et l’ordre des contrôles d’accès.

Les fournisseurs sont simulés dans ces scénarios. Les tests de récompenses publicitaires gardent
la vérification des signatures avec une clé de test ; ils ne désactivent pas les contrôles de production.
Les refus d’autorisation sous charge et variantes du feed sont décrits dans
[Tests de charge](../docs/testing/load-testing.md#sécurité-pendant-une-charge-indépendante).

<a id="comparaison-de-deux-api"></a>

## Comparaison de deux API

Préparer deux déploiements et namespaces d’état distincts, avec bases, clés Valkey et préfixes S3 isolés :

```bash
cargo run --locked --bin contract-compare -- \
  --corpus tests/contract/corpus/smoke.json \
  --reference-url http://127.0.0.1:8080/ --reference-state reference-test \
  --candidate-url http://127.0.0.1:8081/ --candidate-state candidate-test
```

Sortie : `0` parité, `1` différences, `2` configuration, corpus ou transport invalide.
`--allow-isolated-mutations` autorise les scénarios correspondants mais ne crée pas leur isolation.

## Vérifications sur une pile démarrée

```bash
bash scripts/smoke-api.sh
```

Le smoke accepte seulement une URL loopback. Pour le LAN et les parcours authentifiés, utiliser
[Postman](../postman/README.md). Pour les proxys, suivre [Vérifier Caddy et le tunnel](../docs/deployment/container-deployment.md#verifier-caddy-et-le-tunnel).

Tester WebAuthn dans le navigateur, les achats sur appareil, les livraisons FCM/Sweego et
la restauration après déploiement. Voir [Validation de la livraison](../docs/deployment/container-deployment.md#validation-de-la-livraison).
