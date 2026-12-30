# Feuille de route — API Rust

Point du 30 décembre 2026. L’audit initial portait sur `0cd5e1e4cea1c3cf18ab90dadb691c981ab0e6d1`.
Le lot STAT est intégré dans `215b456`. La correction complémentaire du budget PostgreSQL
part de cette révision. Aucun déploiement ni test sur des services de production.

## Budget PostgreSQL pour trois API

- [x] **Plafonds.** [Rust](src/config/database.rs) limite les pools principaux à 12 connexions, y compris avec les anciennes valeurs 30 et 20. Les valeurs plus basses sont conservées. Compose est aligné. Le fichier `.env` et les limites serveur restent inchangés.
- [x] **Capacité.** Une, deux ou trois API demandent respectivement 53, 69 ou **85 connexions sur 97 ordinaires**. Le [budget](docs/database/database.md#dimensionner-postgresql-avant-réplication) inclut un worker outbox, une maintenance, les verrous, les tâches ponctuelles et cinq clients supplémentaires. Il reste 12 places ordinaires à trois API, en plus des trois réservées au superutilisateur.
- [x] **Test isolé.** Le [scénario PostgreSQL](src/app/api/contract/budget.rs) intégré à la suite locale confirme 85 sessions simultanées dans `pg_stat_activity`, dont 16 sessions de verrous. Après restitution d’une connexion par API, les trois routeurs indépendants répondent 200 à `/health/ready`.
- [x] **Remplacement.** Le [calculateur](scripts/check-postgres-budget.py) accepte 97 places et refuse 98. Quatre API en demanderaient 101. Actualiser les workers et la première API avant de répliquer, puis limiter à trois le nombre d’API simultanées pendant les mises à jour.
- [x] **Local le 29 décembre 2026, Debian 13 et Rust 1.100.0.** Formatage, compilation avec et sans fonctionnalités par défaut, Clippy général et strict, 440 tests Rust, configurations Compose, quatre tests Valkey et un test RustFS réussis.
- [x] **PostgreSQL/PostGIS jetable le 30 décembre 2026.** Les 124 tests passent, dont les 170 routes assemblées et le budget des trois API. Un premier échec du rejeu d’un « J’aime » ne s’est reproduit ni sur les 12 tests de découverte isolés ni sur la suite complète. Cause indéterminée.
- [ ] **Recette ultérieure.** Mesurer les temps d’attente des pools, la latence et les erreurs sous trafic représentatif avec trois instances. Le test local vérifie le nombre de connexions et la réutilisation des pools.

## Audit correctif STAT

Le [rapport détaillé](docs/development/audit-stat.md) fournit le diagnostic, le code concerné,
les tests et les limites pour chaque constat. « Validé » correspond au périmètre local indiqué.

| Constat | Statut | Résultat et suites |
| --- | --- | --- |
| STAT-01 | CORRIGÉ ET VALIDÉ | Séparation du p95 HTTP, de l’ouverture des flux et de leur durée. Règles et panneaux mis à jour. |
| STAT-02 | CORRIGÉ ET VALIDÉ | Fin serveur, annulation, expiration et erreur distinguées. Le journal d’accès et le statut HTTP restent indépendants de la réception. |
| STAT-03 | FAUX POSITIF | Les trois dépôts clients sont publics au 29 décembre. Contrôle des SHA après récupération. [Procédure GitHub App](docs/deployment/integration.md#accès-aux-contrats-interprojets) si leur visibilité change. |
| STAT-04 | CORRIGÉ ET VALIDÉ | 22 déclarations dans 3 workflows, 7 actions épinglées à des commits officiels vérifiés. Actionlint réussi. |
| STAT-05 | CORRIGÉ ET VALIDÉ | Préparation autonome et assistée bornée à 45 s par défaut. Téléchargement séparé. Annulation et retour de la connexion vérifiés. |
| STAT-06 | CORRIGÉ ET VALIDÉ | [Trois API](#budget-postgresql-pour-trois-api) dans le budget PostgreSQL. Pic mesuré de 85 connexions sur 97 ordinaires. |
| STAT-07 | PARTIELLEMENT CORRIGÉ | Refus 503, reprise, envoi et résolution vérifiés sur relais fictif. Permanence humaine et sonde indépendante à raccorder. |
| STAT-08 | CORRIGÉ ET VALIDÉ | Preuves locales et CI reliées à leurs révisions. Recette et livraison rouvertes faute de preuve sur le lot final. |
| STAT-09 | PARTIELLEMENT CORRIGÉ | WebP portable facultatif testé. `DATA_EXPORT_INCLUDE_PHOTO=false` par défaut en attente de décision produit et de recette mobile. |
| STAT-10 | PARTIELLEMENT CORRIGÉ | Prérequêtes CORS mesurées séparément. Évaluer les volumes et limites en amont avant toute nouvelle restriction. |

### Vérifications du lot STAT

- [x] **Local, Debian 13 et Rust 1.100.0.** Formatage, compilation avec et sans fonctionnalités par défaut, Clippy général et strict, 439 tests Rust et RustSec sur 343 dépendances. Les 3 tests d’inventaire passent après actualisation de Postman FR/EN.
- [x] **Services jetables.** 123 tests PostgreSQL/PostGIS, dont l’assemblage des 170 routes. Vérification additionnelle de la mise à niveau géographique, séparation des rôles et deux restaurations fictives jusqu’à 013. Quatre tests Valkey et un RustFS réussis.
- [x] **Supervision locale.** Compose, quatre configurations Prometheus, 30 règles, tests d’alertes, 18 requêtes Grafana et Alertmanager validés. Aucune livraison externe.
- [x] **Clients sur copies temporaires.** Profils, six slugs et quatre langues concordants. 56 tests Flutter, 33 Vitest, 10 Chromium dashboard avec authentificateur virtuel, génération du site et 6 Chromium site avec réponses simulées.
- [x] **CI hébergée de départ uniquement.** GitHub confirme les cinq runs réussis de l’API `f8949e62`, de l’app `e43d064c`, du dashboard `525de69f` et du site `e8e1cfed`. Voir les [SHA complets et numéros de runs](docs/development/audit-stat.md#ci-hébergée).

### Validations restantes

Les [douze validations historiques](docs/development/audit-stat.md#les-douze-validations-historiques)
sont réexaminées individuellement avec leurs prérequis, commandes et critères de réussite.

- [ ] **Technique en recette.** Utiliser une sauvegarde représentative anonymisée, contrôler les preuves de consentement et les éditions archivées via le proxy, puis mesurer les verrous, la charge multiréplique et le débit des prérequêtes CORS.
- [ ] **Livraison et staging.** Après autorisation de publication, obtenir une CI verte du nouveau SHA et du workflow inter-dépôts. Relier les clients à la même base de recette pour les inscriptions, retraits, changements d’édition, rotations et sessions WebAuthn.
- [ ] **Appareils et prestataires.** Vérifier les passkeys physiques, la reconnexion SSE sur appareils Flutter et le cycle des achats avec Apple Sandbox et le canal de test Google Play.
- [ ] **Produit et validation humaine.** Faire approuver les textes et procédures, décider de l’inclusion du WebP et valider sa conservation sur les clients distribués.
- [ ] **Astreinte externe.** Choisir et configurer le relais privé, faire confirmer réception et résolution, puis tester une panne de l’hôte de recette depuis une infrastructure indépendante.

## Historique antérieur au lot STAT

Les résultats ci-dessous décrivent les lots précédents sur leurs révisions respectives.

### Changements précédents

- [x] **28 décembre · `b6a73bb`** — Retrait de la génération OpenAPI. [L’inventaire des routes](tests/route_inventory.rs) compare les déclarations Rust, le contrat HTTP, les droits admin et les collections Postman FR/EN.
- [x] **28 décembre · `81de5af`** — Limitation des requêtes simultanées et des corps JSON, contrôle des compteurs Valkey, plafonnement de la recherche de profils et séparation de la clé des curseurs. Les challenges de revue Google Play sont à usage unique.
- [x] **27 décembre · `a6c2646`, `4bca188`, `0117705`** — Passage à Rust 1.100 et SQLx 0.9.1, remplacement de Chrono par `time`, centralisation des horloges et de la sérialisation des dates.

### Corrections et ajouts proposés

- [x] **Renforcer les contrôles HTTP communs.** Le 29 décembre, harmonisation du traitement des en-têtes répétés pour les autorisations, les sessions, l’origine, la supervision, les clés d’idempotence et les identifiants de requête. Les prérequêtes CORS reçoivent aussi les protections du navigateur. Le [rapport des 170 routes](docs/api/route-checks.md#résultats-et-corrections-du-29-décembre-2026) détaille les huit constats, les corrections et leurs limites.
- [x] **Aligner les versions de Flutter.** Le [workflow interprojets](.github/workflows/release-contracts.yml) et la CI mobile utilisent Flutter 3.50.4. Le contrat partagé passe avec `flutter pub get --enforce-lockfile`.
- [x] **Couvrir les pages vides de bout en bout.** Le 29 décembre, un essai local Flutter–Axum a confirmé la reprise après deux pages vides et 798 décisions simulées, puis l’affichage unique du profil restant. Le [workflow](tests/README.md#pages-vides-et-rotation-des-clés) vérifie séparément la pagination Rust et la reprise après trois pages vides dans l’app.
- [x] **Raccorder un webhook facultatif.** La [configuration Compose](compose.alert-webhook.yaml) lit le destinataire dans un fichier secret. Le 29 décembre, le récepteur isolé a reçu `HistaeWebhookTest` à 11 h 55 min 17 s UTC, puis sa résolution à 11 h 55 min 19 s UTC. Les délais étaient raccourcis pour le test.

### Tests des lots précédents

- [x] **Routeur assemblé sur base jetable.** Le 29 décembre, les 170 opérations sur 138 chemins ont fourni les réponses attendues sans session. Les contrôles couvrent aussi les 73 réponses `HEAD`, les listes `Allow`, les 36 mutations admin sous session avec origine répétée, les 23 exigences d’authentification récente et les 14 accès réservés au superadmin. Le [lanceur PostgreSQL](tests/README.md#postgresql-isolé) inclut désormais cette vérification.
- [x] **Régression locale du 29 décembre.** Sur Debian 13, 434 tests Rust, 122 tests sur PostgreSQL/PostGIS isolé, 4 sur Valkey et 1 sur RustFS ont réussi. Formatage, compilation avec et sans fonctionnalités par défaut et Clippy passent. Aucun appel à la production.
- [x] **Contrat HTTP.** Les 51 tests de `route_inventory`, `http_contract`, `profiles_contract` et `discovery_contract` passent. La saturation des 256 requêtes ou des huit traitements photo renvoie `503` avec `Retry-After`. Les places redeviennent disponibles après expiration ou annulation. Le test Flutter s’exécute séparément.
- [x] **Services isolés.** Les [suites](tests/README.md) passent avec PostgreSQL/PostGIS, Valkey et RustFS jetables. Découverte (12), revue Google Play (11), Valkey (4), codec (6) et S3 (1). Un seul des deux usages concurrents du challenge aboutit, le rejeu échoue et le compteur Valkey repart à un après expiration.
- [x] **Plusieurs répliques en local.** Des routeurs Axum indépendants reprennent le même curseur avec la [clé de découverte partagée](docs/deployment/production-secrets.md#clé-des-curseurs). Après rotation JWT, un jeton renouvelé permet de poursuivre. Seule la rotation de la clé de découverte entraîne `400 invalid_cursor`.
- [x] **Livraison coordonnée en local.** Les étapes de contrôle du workflow ont été reproduites sur les révisions ci-dessous. Les exemples de profils, les six slugs et les quatre langues concordent. Les suites `profiles_postgres` et `outbox_postgres` passent sur base migrée, y compris les six fiches, les quatre consentements, la lecture d’une archive après publication et la 404 d’une édition inconnue.

### Révisions locales des lots précédents des 28 et 29 décembre 2026

| Projet | Révision locale | Vérifications |
| --- | --- | --- |
| API Rust | `1390d5287d916cd6cb6259063ddbe96c3f2f5594` avec les changements de ce lot | Rust 1.100.0, formatage, compilation avec et sans fonctionnalités par défaut, Clippy, 286 tests unitaires, contrats et intégrations ci-dessus |
| App | `e43d064c917f9e3b9fea8792f9d34062f05090f7` | Flutter 3.50.4, 56 tests du contrat, de la découverte, des consentements et du lecteur juridique, plus le test Flutter–Axum |
| Dashboard | `8db67ef6842310db945bc4dfcf67ec53230907a7` | Node 24, pnpm 12.11.2, 33 tests Vitest du contrat et des fiches légales |
| Site | `1674b87709cbac37900709e19b0ea326d4f0a097` | Node 24, pnpm 12.10.1, export local et quatre tests Chromium du lecteur avec réponses simulées |
