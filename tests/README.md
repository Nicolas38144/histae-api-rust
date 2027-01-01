# Tester l’API

[Documentation](../docs/README.md) · [Développement](../docs/development/development.md) · [Livraison](../docs/deployment/container-deployment.md#validation-de-la-livraison)

Exécuter les commandes depuis la racine du dépôt. Utiliser des données fictives et une cible de
développement isolée. Les suites d’intégration modifient des données ; ne pas les diriger vers la production.

## Contrats partagés par les quatre projets

```bash
cargo test --locked --test route_inventory --test http_contract --test profiles_contract --test discovery_contract
```

Cette commande vérifie dans le dépôt API les routes Axum, la documentation HTTP, les deux
[collections Postman](../postman/README.md) et les réponses des routes de profil.
Le [workflow de livraison](../.github/workflows/release-contracts.yml) compare aussi les exemples
JSON partagés avec Flutter et le dashboard, ainsi que les documents et langues du site avec
le [catalogue juridique initial](../db/005_legal_seed.json).

### Pages vides et rotation des clés

`discovery_contract` construit plusieurs routeurs Axum indépendants. À la limite mobile de 20,
chaque page parcourt six lots de 21, 42, 84, 84, 84 et 84 candidats. Le stockage simulé rend
798 décisions visibles entre la sélection et la seconde lecture. Des décisions déjà présentes
dans PostgreSQL seraient filtrées dès la sélection. Les deux pages vides avancent donc chacune
de 399 profils. La troisième contient le seul profil éligible. Un JWT renouvelé après rotation
permet la reprise. Seul le remplacement de la clé dédiée produit `400 invalid_cursor`.

Le workflow exécute séparément les tests Rust de l’API et les tests existants de l’app.
Avec trois pages vides simulées, l’app attend une actualisation, reprend au dernier curseur
et affiche le profil une seule fois. Pour vérifier le client avec Flutter 3.50.4 depuis la
racine de l’API, utiliser une copie temporaire du dépôt voisin afin de préserver son `.env`.

```bash
(
  set -euo pipefail
  app=$(mktemp -d)
  trap 'rm -rf -- "$app"' EXIT
  git -C ../histae-app archive HEAD | tar -x -C "$app"
  printf 'APP_ENV=staging\nAPI_BASE_URL=https://api.example.invalid\n' > "$app/.env"
  cd "$app"
  flutter pub get --enforce-lockfile
  flutter test --no-pub test/shared_contract_test.dart test/discovery_test.dart
)
```

Pour les documents légaux, compléter par les scénarios [PostgreSQL isolés](#postgresql-isolé)
de [tests/outbox_postgres/legal.rs](outbox_postgres/legal.rs) et la [recette des clients](../docs/deployment/integration.md#vérifier-la-livraison).

## Suites

| Niveau | Emplacement | Vérifie |
| --- | --- | --- |
| Unitaire | Modules `#[cfg(test)]` de `src/` | Règles métier, configuration, cryptographie et cycles de vie |
| Contrat HTTP | `*_contract.rs`, `http_contract.rs` | Statuts, JSON, validation, authentification et permissions |
| Inventaire | `route_inventory.rs` | Correspondance des routes Axum, du contrat, des rôles admin, de la matrice de vérification et des collections Postman FR/EN |
| PostgreSQL | Suites activées par `postgres-integration` | Requêtes, contraintes, migrations, verrous et concurrence |
| Valkey / S3 | `redis_integration`, `media_integration` | Adaptateurs sur services locaux |
| Codec | `photo_codec.rs`, `fixtures/photos/` | Conversion, formats, taille, métadonnées et gestion du processus Node |
| Comparaison | `contract_harness.rs`, `contract/corpus/` | Corpus explicite contre deux API isolées |
| Smoke | `scripts/smoke-api.sh` | Santé, authentification, validation et route inexistante sur l’API assemblée |

L’inventaire des routes ne remplace pas les tests de permissions ou de réponses JSON.
Les mesures de performance sont décrites dans [Performance SQL](../docs/database/sql-performance.md)
et [Test de charge](../docs/testing/load-testing.md).

## GitHub Actions

Le [workflow Backend](../.github/workflows/backend.yml) vérifie d’abord les secrets suivis par Git.
Trois tâches s’exécutent ensuite en parallèle. `quality` contrôle le code Rust,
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

Préparer localement l’image PostgreSQL définie dans le dépôt, puis compiler le migrateur et la maintenance.

```bash
sudo docker build --pull -t histae-postgres:18.7-postgis3.7.0 docker/postgres
cargo build --locked --bin db-migrate --bin maintenance
sudo -v
python3 scripts/verify-continuation-postgres.py --sudo-docker \
  --native-migrator target/debug/db-migrate --native-maintenance target/debug/maintenance
```

Avec `--native-maintenance`, le lanceur retire temporairement au rôle de maintenance
le droit de planifier les relectures sur la base jetable. Il contrôle l’échec du binaire,
les trois autres traitements terminés et la reprise après rétablissement du droit.

Avec un accès Docker déjà administré, omettre `sudo -v` et `--sudo-docker`.
Cargo reste exécuté par l’utilisateur courant. Le lanceur vérifie la présence des images avant
création et refuse de télécharger implicitement une image manquante.

Pour vérifier uniquement les [170 routes assemblées](../docs/api/route-checks.md) avec le migrateur compilé ci-dessus, utiliser la commande suivante.

```bash
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate --test assembled_routes
```

La suite complète inclut ce contrôle. Il utilise le routeur de l’API en mémoire et une base
jetable. Il compare le statut, le code JSON et les en-têtes de chaque opération aux attentes,
puis vérifie `HEAD` et les méthodes annoncées par `Allow`. Pour toute nouvelle route,
mettre à jour la matrice avec le contrat et fournir un exemple adapté si nécessaire.

Pour vérifier le [budget des trois API](../docs/database/database.md#dimensionner-postgresql-avant-réplication)
avec le même migrateur, lancer les deux contrôles suivants.

```bash
python3 scripts/check-postgres-budget.py
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate --test postgres_budget
```

Le premier calcule les plafonds. Le second fait partie de la suite PostgreSQL complète.
Il assemble trois routeurs indépendants, occupe les pools principaux et maintient 16 verrous
d’activité sur des identifiants fictifs. Il ouvre les connexions des rôles outbox, maintenance,
synchronisation et migration, et simule l’enrôlement administrateur et cinq clients supplémentaires.
Il vérifie 85 sessions dans `pg_stat_activity` pour 97 places ordinaires. Pendant la saturation,
il contrôle les jauges locales de Prometheus, l’expiration de la collecte SQL et l’annulation
d’une acquisition en attente. Il vérifie la reprise de la collecte après libération d’une connexion
par API et attend trois réponses 200 simultanées sur `/health/ready`.
Les traitements des jobs et la charge HTTP réelle ne sont pas reproduits.

Pour cibler des suites sur un schéma neuf :

```bash
python3 scripts/verify-continuation-postgres.py --sudo-docker \
  --native-migrator target/debug/db-migrate \
  --test matches_postgres --test notifications_postgres
```

`--postgres-image` sélectionne une autre image locale compatible. Pour tester le migrateur d’une
image API reconstruite depuis les sources, omettre `--native-migrator` et préciser `--api-image`.
Le test PostgreSQL de `media_integration` simule les erreurs de stockage avant et après
écriture, la reprise avec la même clé et la réattribution du nettoyage. Le test S3 utilise
un stockage local séparé. Pour reproduire les [cas de concurrence STAT-21 à STAT-28](../docs/development/audit-stat-21-30.md),
sélectionner `--test outbox_postgres --test discovery_postgres --test media_integration --test store_billing_postgres --test maintenance_outbox_postgres` avec le lanceur isolé.

`outbox_postgres` vérifie la stabilité du schéma après deux réexécutions, les identifiants des événements
et la réparation d’un index invalide. Cette cible inclut aussi le passage en échec
définitif de trois invalidations, la reprise SSE et la publication concurrente
des éditions. Les erreurs de registre et de publication simulées sont attendues.
Le lanceur ne publie l’édition de localisation fictive que pour la suite
`localization_postgres`. Suivre [la répétition sur archive](../docs/database/adoption.md)
pour les modes `--fixture` (socle consolidé) et `--fixture-v16` (registre historique complet).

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

Le lanceur valide Compose, contrôle les délais d’arrêt et exécute promtool.
Trois conteneurs temporaires partagent le même alias DNS sur un réseau interne pour vérifier
la découverte de trois cibles distinctes. Le lanceur vérifie les expressions Grafana et
[les règles d’alerte](../docs/operations/observability.md#test-controle-des-alertes). Il crée ensuite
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
Prometheus et leur validation avec `promtool`.

Pour les avis Rust, le [workflow RustSec](../.github/workflows/rustsec.yml)
installe l’outil isolément puis exécute `bash scripts/audit-rust.sh`.
Le contrôle vérifie que les pilotes MySQL et SQLite de SQLx restent inactifs sur
toutes les cibles, puis analyse tout le fichier `Cargo.lock` sans exclure d’avis.

## Scénarios par fonctionnalité

| Fonctionnalité | Suites représentatives | Guide |
| --- | --- | --- |
| OTP et plafonds SMS | `otp_sweego_contract`, `otp_delivery`, `sms_safety_postgres` | [Protection SMS](../docs/features/sms-safety.md) |
| Numéros publics et exceptions | `phone_blocklist_postgres` | [Politique SMS](../docs/features/phone-blocklist.md) |
| Sessions et reprise de refresh | `mobile_auth_contract`, `mobile_identity` | [Reprise des sessions](../docs/features/refresh-recovery.md) |
| Identité et permissions admin | `route_inventory`, `moderation_postgres`, `administration_reports_postgres`, `outbox_postgres` | [Matrice et session](../docs/api/admin-permissions.md) |
| Publication légale | `profiles_contract`, `outbox_postgres` (deux instances HTTP, WebAuthn), `postgres_roles.sql`, `verify-migration-copy.sh --fixture-v16` | [Migration et publication](../docs/database/adoption.md) |
| Profil, consentements et langues | `profiles_contract`, `profiles_postgres`, `localization_postgres` | [Internationalisation](../docs/api/internationalization.md) |
| Feed, pause et exclusions | `discovery_contract`, `discovery_postgres` | [Contrat HTTP](../docs/api/http-contract.md#decouverte-matchs-et-messages) |
| Matchs, messages et crédits | `matches_contract`, `matches_postgres`, `matches_inactivity_postgres` | [Continuations](../docs/features/continuation-and-rewards.md) |
| Notifications et préférences | `notifications_postgres`, `sse_contract` | [Notifications push](../docs/features/push-notifications.md) |
| Achats et revenus | `store_billing_postgres`, `admin_metrics_postgres`, `complimentary_premium_postgres` | [Abonnements](../docs/features/store-billing.md) |
| Revue Google Play | `play_review_postgres` | [Compte de revue](../docs/features/google-play-review.md) |
| Droits et effacement | `privacy_rights_postgres`, `account_erasure_postgres`, `web_privacy_postgres` | [Contrat HTTP](../docs/api/http-contract.md#droits-effacement-et-surete) |
| SQL et outbox | `query_performance_postgres`, `outbox_postgres`, `maintenance_outbox_postgres` | [Base de données](../docs/database/database.md) |

<a id="mode-pause"></a>

### Simuler la migration de production 017

`bash tests/migrate-production-017.sh` exécute le script avec des doublures Docker et
systemd dans un répertoire temporaire, sans accès à la production. Il vérifie l’ordre
des opérations, les deux registres 016, le contrôle seul, le second passage et les
arrêts sur erreur avant et après la coupure. La CI lance ce test dans `preflight`.
Pour vérifier le SQL réel, utiliser aussi la [répétition isolée](../docs/database/adoption.md#répétition-locale-sur-une-sauvegarde-existante).

### Reproduire les scénarios de la migration 009

Utiliser le [lanceur PostgreSQL isolé](../scripts/verify-continuation-postgres.py) avec un migrateur à jour. Les premières suites utilisent le rôle applicatif. La suite outbox travaille dans sa propre base jetable, où elle simule notamment un échec d’écriture d’événement. Elle ne doit jamais viser un service réel.

```bash
cargo build --locked --bin db-migrate
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate \
  --test administration_reports_postgres --test moderation_postgres \
  --test discovery_postgres --test profiles_postgres --test outbox_postgres
cargo test --locked --test route_inventory --test profiles_contract --test discovery_contract
```

Le lanceur exécute [postgres_integrity.sql](postgres_integrity.sql) avec `histae_app` dans une transaction annulée.
Il vérifie les participants, les propriétaires, la suppression d’une photo, l’anonymisation et les bornes des coordonnées.
La [procédure de restauration](../docs/database/adoption.md) vérifie les deux formats 016 vers 017,
les preuves, les modes de compatibilité et le second passage du migrateur.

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

## Flux, exports et budget de connexions

Depuis la racine, sur les services jetables décrits plus haut, utiliser les commandes suivantes.

```sh
cargo test --locked --lib --test http_contract --test sse_contract --test privacy_rights_contract
cargo build --locked --bin db-migrate
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate --test privacy_rights_postgres
bash scripts/verify-local-services.sh
python3 scripts/check-postgres-budget.py
```

Le test de délai attend un verrou PostgreSQL sur une base de test, puis contrôle la restitution
de la seule connexion du pool. Utiliser le lanceur isolé pour cette suite. Les contrôles de
stockage vérifient séparément la lecture privée et le fichier WebP de l’export. Le calcul du
[budget PostgreSQL](../docs/database/database.md#dimensionner-postgresql-avant-réplication)
est statique. Le [test d’alerte](../docs/operations/observability.md#test-controle-des-alertes)
simule une indisponibilité du destinataire avant la réception et la résolution.
