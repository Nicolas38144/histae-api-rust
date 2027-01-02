# Feuille de route — API Rust

Point du 2 janvier 2027. L’audit initial portait sur `0cd5e1e4cea1c3cf18ab90dadb691c981ab0e6d1`.
Le premier lot STAT est intégré dans `215b456` et le budget PostgreSQL dans `564de0a`.
Le second lot est intégré dans `dbacdff`, la simplification de la supervision dans `b4e5223`,
les corrections STAT-21 à STAT-30 dans `7390612`, STAT-31 à STAT-33 dans `7bb2347`
et STAT-34 à STAT-37 dans `26085f5`.
Aucun déploiement ni test sur des services de production.

## Reprise des installations 016 — 2 janvier 2027

- [x] [Mise à niveau transactionnelle](docs/database/adoption.md#installations-antérieures)
  des deux historiques 016 reconnus, contrôle du schéma puis retrait du registre.
  La reprise Compose contrôle les huit compteurs et vérifie une archive privée avant migration.
- [x] Debian 13, PostgreSQL 18.7 et PostGIS 3.7.0 isolés. Reproduction du refus initial,
  rejeu des 15 migrations historiques, reprise de la 016 consolidée, restauration d’une
  archive fictive, second passage stable et tests d’intégrité sous le rôle applicatif.
  Un historique altéré, des coordonnées incomplètes ou un déclencheur d’état désactivé
  bloquent la reprise sans suppression du registre. Déploiements simulés localement.

## Déploiement et vérification des services — 2 janvier 2027

- [x] [Déploiement](docs/database/adoption.md#script-de-production) avec validation de Caddy,
  recréation ciblée de `storage-internal` et de Grafana si activé, puis contrôle des services.
- [x] Sur Debian 13, Docker Engine 29.10.2 et Compose 5.8.1 en réseau isolé, reproduction
  du refus de lecture de `internal.Caddyfile` en mode `0600` et validation sous l’UID 101
  après correction. Les deux conteneurs ont été remplacés et PostgreSQL a conservé son identité.
  Vérification de l’échec avec le worker arrêté, puis du succès après reprise, avec une nouvelle
  collecte Prometheus. Image de recette issue du cache de la révision `83162b3`.

## Vérification Docker — 2 janvier 2027

- [x] Sur Debian 13, Docker Engine 29.10.2 et Compose 5.8.1, construction des images et
  démarrage des 11 services de développement. Démarrage puis second passage des 14 services
  des manifests de production avec supervision, réseaux internes et certificats temporaires.
  Les tâches ponctuelles se terminent avec le code zéro. Les huit compteurs d’intégrité
  sont nuls. Séparation des rôles et restauration PostgreSQL vérifiées sur données fictives.
- [x] Disponibilité de l’API, quatre documents de test en quatre langues, demande d’inscription
  et traitement outbox sans SMS, conversion de quatre formats de photo et maintenance.
  Configuration de la synchronisation téléphonique vérifiée sans import des flux publics.
- [x] [Passerelle interne](docker/storage-gateway/internal.Caddyfile) corrigée pour la lecture
  signée des photos lors des exports. Lecture interne et téléchargement présigné validés,
  accès anonyme et écriture depuis la passerelle publique refusés.
- [x] [Grafana](docs/operations/observability.md) démarre sans erreur de configuration en mode
  intégré et autonome. Chargement des 16 panneaux, connexion à Prometheus et collecte de l’API vérifiés.
- [ ] En recette externe, vérifier les certificats réels, le proxy d’entrée et les fournisseurs
  de SMS et de paiements.

## Déploiement autonome de l’API — 1er janvier 2027

- [x] Le [socle PostgreSQL](docs/database/database.md) tient dans huit fichiers. Une installation
  neuve crée 77 tables applicatives. Sur un schéma 017 valide, le premier passage retire
  l’ancien registre reconnu. Pour une base 016, suivre la [procédure de reprise](docs/database/adoption.md#installations-antérieures).
- [x] Le [script de production](scripts/deploy-production.sh) interrompt le déploiement
  si les contrôles d’intégrité échouent. Les outils de charge et de purge ont été retirés.
  La CI vérifie les contrats, les langues et les identifiants juridiques dans ce dépôt.
- [x] Sur Debian 13, PostgreSQL 18.7 et PostGIS 3.7.0 isolés, installation neuve,
  restauration d’une archive fictive, reprise des trois historiques 017, rejet d’un registre
  altéré, contrôle des droits et stabilité du second passage. Les 18 scénarios de déploiement
  simulé et les six tests du vérificateur de paiements sous Node.js 22.22.1 passent.
- [x] Sous Rust 1.100.0 sur Debian 13, formatage, compilation toutes cibles avec et sans
  fonctionnalités par défaut, Clippy strict, 353 tests unitaires et de contrat et trois suites
  PostgreSQL ciblées réussis.

## Historique de l’intégrité PostgreSQL 017 — 1er janvier 2027

- [x] **P1** — La mise à niveau 017 contrôlait les participants des matchs
  et les propriétaires des contenus, envois et abonnements boutique. Elle conservait les
  historiques d’effacement et les deux formats du registre 016.
- [x] **P2** — Coordonnées appariées et bornées, contrôle de fraîcheur et empreintes des
  fonctions hors extensions. [Audit des index](docs/database/sql-performance.md#évaluer-les-index-candidats)
  sur 10 000 comptes fictifs. L’index photo couvert par la clé unique est remplacé.
- [x] **P3** — Prédicats simplifiés et [47 déclencheurs documentés](docs/database/triggers.md).
- [x] Sur Debian 13, Rust 1.100.0, PostgreSQL 18.7 et PostGIS 3.7.0 isolés, création,
  restauration native des deux formats 016 et de 017, second passage, rôles et
  [tests d’intégrité](tests/postgres_integrity.sql) validés. Rejet transactionnel
  d’une présence invalide et d’un expéditeur étranger au match. Les 331 tests unitaires
  et de contrat et les 88 tests d’intégration PostgreSQL ciblés passent, ainsi que le
  formatage, les deux compilations de contrôle et Clippy.
- [x] Le 1er janvier 2027 sur Debian 13, script de production 017 historique
  vérifié sur 20 scénarios simulés. Configuration avec et sans supervision validée avec
  Docker Compose 5.8.1 et des valeurs fictives. Aucun déploiement réel.
- [ ] **Livraison** — [Contrôler la copie et planifier le déploiement](docs/database/adoption.md).
  Mesurer les quatre index candidats sur une charge représentative avant toute suppression.

## Consolidation PostgreSQL — 1er janvier 2027

- [x] Socle 016 regroupé par type d’objet. À cette étape, le migrateur
  conservait les empreintes historiques et inscrivait une seule ligne sur base neuve.
- [x] [Catalogue juridique initial](db/005_legal_seed.json) renuméroté en 005 sans changement
  de contenu. Langues et identifiants vérifiés sous Debian 13.
- [x] Sur Debian 13, PostgreSQL 18.7 et PostGIS 3.7.0 isolés, les exports `pg_dump --schema-only`
  avec la même clé de restriction sont identiques avant et après consolidation. Restauration
  des deux formats de registre et deuxième passage vérifiés. Les rôles applicatifs et les suites
  `outbox_postgres` et `postgres_compatibility` passent. Aucun accès à la production.

## Audit correctif STAT-38 à STAT-41 — 31 décembre 2026 (UTC)

Les quatre défauts reproduits sur `26085f5` sont corrigés localement. Les 170 routes,
les permissions, les durées de conservation et les formats JSON restent inchangés.

### STAT-38 — Conserver un abonnement renouvelé pendant la purge

- [x] La [migration 016](db/003_function_postgres.sql) verrouille les abonnements
  éligibles dans l’ordre du lot avec `FOR UPDATE SKIP LOCKED`. La suppression vérifie
  à nouveau les deux conditions, expiration depuis au moins 400 jours et prochaine
  vérification échue. La purge ne supprime plus un renouvellement validé entre la
  sélection de l’identifiant et la suppression.

### STAT-39 — Préserver un marqueur de bannissement prolongé

- [x] La [même migration](db/003_function_postgres.sql) écarte les marqueurs en cours
  de modification et vérifie leur échéance au moment de la suppression. La prolongation
  de trois ans inscrite par [l’anonymisation](db/003_function_postgres.sql#L152) est conservée.
- [x] Les [tests de rétention](tests/store_billing_postgres.rs) couvrent les deux purges.
  Les témoins expirés disparaissent dès la première passe. Après validation, le droit
  Premium et le marqueur restent présents. Après annulation, la passe suivante supprime
  les lignes redevenues éligibles. Les 34 compteurs gardent leur ordre.

### STAT-40 — Verrouiller les lignes d’un rapport financier dans un ordre commun

- [x] Après validation, [l’import](src/billing/stores/administration/pg.rs) trie les lignes
  par `row_id` avant d’ouvrir la transaction. Deux envois simultanés dans des ordres inverses
  prennent les verrous dans le même ordre. Le [test PostgreSQL](tests/store_billing_postgres.rs)
  vérifie les deux succès, une trace d’audit par import et un seul décompte des montants.
  Une valeur divergente annule aussi les lignes déjà écrites dans le lot et conserve
  le conflit `409 finance_report_conflict`.

### STAT-41 — Reprendre une prolongation ou un achat après un interblocage

- [x] Le déclencheur d’insertion boutique peut prendre le verrou du portefeuille avant
  celui de l’abonnement. Si PostgreSQL annule la [prolongation](src/matches/pg/matches.rs#L344)
  ou [l’écriture boutique](src/billing/stores/pg.rs#L179) avec `40P01`, le dépôt
  [rejoue une seule fois la transaction SQL](src/infra/postgres.rs#L146).
  Les droits, les échéances et le coût sont relus. La vérification boutique et son horodatage
  sont réutilisés sans appel externe. Si le second essai échoue ou si l’issue du commit
  est incertaine, le dépôt renvoie l’erreur.
- [x] Le [test de concurrence](tests/matches_postgres.rs) provoque l’interblocage entre
  le renouvellement et la confirmation. Les deux opérations aboutissent avec un seul
  crédit débité au compte gratuit, aucun au compte Premium, deux notifications et un seul
  événement d’acquittement. Sur base jetable, des erreurs injectées après écriture dans
  chacun des deux parcours confirment la limite d’une reprise et l’absence de reprise sur `40001`.

### Validation de la négociation de langue

- [x] [Language::negotiate](src/localization/language.rs) ignore uniquement l’entrée invalide
  en cas de sous-balise vide, non alphanumérique ou trop longue, de poids répété ou de
  coefficient hors syntaxe HTTP. Les tests couvrent notamment `en-`, `en--US`, `q=1e0`,
  les millièmes, les égalités, les variantes régionales et le repli français. Aucune
  dépendance supplémentaire.

### Vérifications locales du 31 décembre 2026

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans
  fonctionnalités par défaut et Clippy strict toutes fonctionnalités. Les 446 tests
  de `cargo test --locked --all-targets` passent, sans test ignoré.
- [x] **PostgreSQL 18.7 et PostGIS 3.7.** Les 129 tests du [lanceur isolé](tests/README.md#postgresql-isolé)
  passent sur base neuve, dont les 170 routes assemblées et le budget de trois instances.
  Les contrôles des rôles et de reprise de la maintenance passent également.
- [x] **Migration 016.** Création, mise à niveau depuis 015 et second passage du
  [migrateur](src/infra/migrations.rs) sur données fictives. Les anciennes empreintes,
  les dates d’application et les permissions de la fonction sont conservées.
  La mise à niveau du socle historique préserve la présence et ses horodatages.
  La [restauration hors réseau](scripts/verify-migration-copy.sh) d’une archive fictive
  avec une image temporaire du migrateur confirme la stabilité des comptages de 69 tables,
  des déclencheurs et du registre au second passage.
- [ ] **Livraison ultérieure.** Appliquer les [migrations jusqu’à 017](docs/database/database.md#base-existante)
  avant de redémarrer l’API et ses workers. La version 016 protège les prochaines purges
  sans reconstituer les lignes déjà supprimées. Aucun accès à la production ni aux boutiques réelles.

## Audit correctif STAT-34 à STAT-37 — 30 décembre 2026 (UTC)

Les quatre constats ont été reproduits sur `94a9613`. Les corrections conservent les
170 routes, les permissions, les champs JSON, le schéma et les seuils d’alerte.

### STAT-34 — Préserver les événements à la limite de deux pages

- [x] Les curseurs de [l’historique d’authentification](src/identity/admin/domain.rs)
  et des [tâches en échec](src/outbox/admin/service.rs) conservent les microsecondes de
  PostgreSQL et l’UUID de départage. Le passage de `.123900Z` à `.123Z` écartait les
  événements suivants dans la même milliseconde. Les dates affichées sont inchangées.
- [x] Les [anciens curseurs](src/shared/cursor.rs) restent lisibles. Un curseur déjà émis
  ne permet pas de retrouver sa précision perdue. Pour relire les événements éventuellement
  omis, reprendre la liste depuis la première page. Le [contrat HTTP](docs/api/http-contract.md)
  et les [collections Postman](postman/README.md) précisent l’utilisation de `next_cursor`.

### STAT-35 — Distinguer une dépendance inactive d’un échec

- [x] L’[API](src/app/api/resources.rs) fournit l’activation de Valkey et Sweego dans
  l’[instantané commun](src/operations/metrics.rs) à l’administration et à Prometheus.
  Les jauges restent disponibles avant le premier appel.
- [x] Le panneau **Last dependency outcome** du [tableau Grafana](observability/grafana/dashboards/histae-operations.json)
  affiche uniquement les dépendances activées et déjà appelées, par instance. Il conserve
  le zéro d’un véritable échec, même si une autre réplique a réussi.

### STAT-36 — Publier le dernier résultat même si l’horloge recule

- [x] L’[export Prometheus](src/operations/prometheus.rs) utilise `last_outcome` comme
  l’[administration](src/operations/status.rs). Les deux dates restent disponibles à des
  fins de diagnostic. Les tests couvrent un succès suivi d’un échec et l’inverse avec des
  horodatages croissants, égaux ou inversés.

### STAT-37 — Remettre le compteur à zéro après la dernière résolution

- [x] Le panneau **Firing alerts** interroge la valeur instantanée. Une réponse vide
  devient zéro grâce à `or vector(0)`. Une erreur de requête reste visible.
  Le [scénario Prometheus](observability/prometheus/alerts.test.yml) vérifie la séquence
  0, 2, 1, 0 avec deux alertes Sweego simulées et une alerte de maintenance en attente.

### Vérifications locales du 30 décembre 2026 (UTC)

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans
  fonctionnalités par défaut, Clippy général et strict. 444 tests Rust réussis, aucun ignoré.
- [x] **PostgreSQL 18.7 et PostGIS 3.7 jetables.** Les 10 tests ciblés passent, dont
  l’assemblage des 170 routes, les trois instances API, les métriques administratives,
  l’outbox et la modération. Le [test HTTP](src/app/api/contract/pagination.rs) parcourt
  les deux listes avec `limit=1`, trois événements dans la même milliseconde dont deux
  au même instant, sans omission ni doublon. Il vérifie le dernier curseur nul et
  l’acceptation d’un ancien curseur sur chaque route. Données fictives uniquement.
- [x] **Supervision sans réseau.** Prometheus 3.17.0 valide 20 scénarios et les 17
  expressions Grafana. Grafana 13.4.1 charge le tableau et son API locale restitue les
  requêtes instantanées des panneaux 4 et 8. Aucun contrôle visuel dans un navigateur.

## Refactoring après STAT-33 — 30 décembre 2026

- [x] Le [worker](src/outbox/worker.rs) calcule son délai de reprise avec la tentative
  que [PostgreSQL](src/outbox/pg.rs) vient d’enregistrer. L’événement transmis au gestionnaire
  garde son identifiant, son type, sa cible et son contenu. Les statuts restent consultables
  dans l’administration.
- [x] Les [tâches de boutique](src/billing/stores/service.rs) utilisent un type Rust commun
  de la mise en file au traitement. Les trois noms persistés sont conservés.
- [x] La [réservation d’une photo](src/media/pg.rs) conserve l’ordre des verrous. Une seule
  requête rend la demande réutilisable si la photo en traitement passe en suppression.
- [x] L’[export Prometheus](src/operations/prometheus.rs) complète uniquement les séries de
  téléchargement manquantes. Le [contrôle de restauration](scripts/verify-migration-copy.sh)
  utilise une version cible commune pour vérifier la source et le registre final.

### Vérifications locales du refactoring

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans
  fonctionnalités par défaut, Clippy général et strict. 442 tests réussis, aucun ignoré.
- [x] **PostgreSQL jetable.** 127 tests réussis, aucun ignoré, dont les 170 routes
  assemblées, le budget de trois API, les baux de l’outbox, les achats simulés et les
  reprises d’envoi de photos. Les données fictives et la base ont été supprimées.
- [x] **Services jetables.** Quatre tests Valkey et un test S3 sur RustFS réussis.
  Le contrôle de disponibilité de RustFS a réussi après une nouvelle tentative au démarrage.
- [x] **Restauration isolée.** 27 cas de contrôle de la version de départ. Sur PostgreSQL
  18.7 avec PostGIS 3.7 sans réseau, la restauration fictive et le second passage jusqu’à
  015 conservent les comptages des 69 tables contrôlées, les déclencheurs et le registre.
- [x] **Supervision.** Quatre configurations Prometheus, 29 règles, 19 scénarios
  d’alertes, 17 expressions Grafana et découverte de trois répliques fictives.

## Audit correctif STAT-31 à STAT-33 — 30 décembre 2026

Les trois constats confirmés sur `7390612` sont corrigés localement. Les seuils
d’alerte, les contrats HTTP et le schéma PostgreSQL restent inchangés.

### STAT-31 — Détecter les premières erreurs de téléchargement

- [x] L’[export Prometheus](src/operations/prometheus.rs) publie dès le démarrage
  les deux histogrammes `download` pour `error` et `timeout` à zéro. Dès qu’une issue est
  observée, ses mesures remplacent la série vide. Les compteurs internes de flux restent
  réservés aux événements réels.
- [x] Le [test Rust](src/operations/prometheus.rs) vérifie compteurs, sommes et bornes,
  sans doublon. Les [tests Prometheus](observability/prometheus/alerts.test.yml) contrôlent
  le déclenchement après deux erreurs et une expiration, puis la résolution. Deux erreurs
  et cinq annulations ne déclenchent rien. Comme pour tout calcul de hausse, une première
  collecte doit précéder les échecs pour qu’ils soient comptés.

### STAT-32 — Garder le signal de travail restant pendant une passe

- [x] Le [démarrage](src/operations/maintenance.rs) conserve la dernière valeur de
  `work_remaining` pendant l’état `running`. Une première insertion garde la valeur initiale
  à faux. La [fin de passe](src/operations/maintenance.rs) publie la nouvelle valeur.
  Une collecte pendant le traitement ne remet donc plus à zéro le délai de 15 minutes
  de l’alerte. Ce correctif complète la mémorisation du reliquat par le worker en STAT-26.
- [x] Le [test PostgreSQL](tests/maintenance_outbox_postgres.rs) observe la ligne
  depuis une autre connexion pendant les passes du rôle outbox. Il vérifie l’apparition,
  le maintien puis la disparition du signal une fois le reliquat traité.

### STAT-33 — Ignorer les réconciliations d’achats remplacés

- [x] Le [service](src/billing/stores/service.rs) distingue les trois opérations
  de boutique. Seule la [lecture pour réconciliation](src/billing/stores/pg.rs)
  exclut un achat remplacé depuis la mise en file. Le worker termine alors la tâche sans
  appel externe. Les notifications et les acquittements conservent leurs traitements.
  En cas de remplacement après cette lecture, la protection existante en écriture reste active.
- [x] Le [test Google Play](tests/store_billing_postgres.rs) planifie la relecture
  avant de remplacer l’achat. Le vérificateur local reçoit zéro demande de vérification
  pour l’ancien achat et une pour le nouveau. L’acquittement en attente de l’ancien achat
  aboutit et la base enregistre le résultat.

### Vérifications locales du 30 décembre 2026

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans
  fonctionnalités par défaut, Clippy général et strict. 442 tests Rust réussis, aucun
  ignoré. Après un premier échec du test du socket privé du codec photo, les six tests
  du codec ont réussi en série puis la suite complète a réussi dans les conditions ordinaires.
- [x] **Prometheus 3.17.0.** Les 19 scénarios `promtool` passent en conteneur sans réseau.
- [x] **PostgreSQL 18.7 et PostGIS 3.7.** Sur [base jetable](tests/README.md#postgresql-isolé),
  14 tests réussis, dont le contrôle des 170 routes assemblées, trois tests de maintenance,
  neuf tests de boutiques et un test d’outbox.
  Données fictives et vérificateur sur boucle locale. Aucun appel aux boutiques réelles
  ni test en production.

## Supervision simplifiée — 30 décembre 2026

- [x] La pile garde Prometheus et Grafana. Le service de livraison externe, sa configuration, son volume déclaré, le relais de test, son panneau et son alerte ont été retirés. Les alertes restent consultables dans Prometheus. Les plafonds mémoire cumulés des deux services sont de 1,25 Gio.
- [x] Le [contrôle du proxy](docs/api/admin-permissions.md), Caddy, les scripts de déploiement et le client administratif se limitent aux deux outils. Les 170 routes HTTP sont conservées.
- [x] **Local sur Debian 13.** Formatage, compilation toutes cibles avec et sans fonctionnalités par défaut et Clippy strict sur toutes les cibles. 291 tests de bibliothèque, 17 tests de contrat HTTP et 3 tests d’inventaire. Quatre configurations Prometheus, 29 règles, 17 expressions Grafana, découverte de trois répliques fictives, quatre tests Valkey et un test RustFS. Caddy valide sa configuration. Les cinq configurations Compose et les 18 tests de déploiement simulé passent.
- [ ] **Lors de la livraison.** Mettre à jour ensemble l’API, le client administratif, le proxy et les scripts. Vérifier les conteneurs orphelins de l’ancienne pile. Les ressources déjà déployées et les volumes existants n’ont pas été modifiés.

## Audit correctif STAT-21 à STAT-30 — 30 décembre 2026

Les dix constats déjà recensés sont corrigés localement. Le [rapport détaillé](docs/development/audit-stat-21-30.md)
relie chacun au code et aux tests. Pour les prochaines revues, aucun quota de constats.
Retenir uniquement les défauts démontrés dont la correction préserve les usages existants.

| Constat | Correction | Vérification locale |
| --- | --- | --- |
| STAT-21 | La [purge de l’outbox](src/outbox/pg.rs) ignore les lignes verrouillées et revérifie statut et échéance. | Remise en file concurrente préservée, témoin ancien supprimé. |
| STAT-22 | La [rétention](db/003_function_postgres.sql) protège les décisions de découverte renouvelées. | Renouvellement sur une seconde connexion, validité de 30 jours puis purge après expiration. |
| STAT-23 | Un [échec de stockage](src/media/service.rs) libère la réservation et conserve l’empreinte de la demande. | Refus avant écriture, réponse perdue après écriture, autre contenu refusé et reprise avec la même clé. |
| STAT-24 | Le [worker](src/app/outbox.rs) filtre les tâches des boutiques désactivées avant de réserver le lot. | Onze passages sans perte d’essai, progression de l’autre boutique puis reprise. |
| STAT-25 | Le [compteur de tentatives](src/outbox/worker.rs) avance au démarrage du traitement. | Reprise d’un bail expiré avant traitement, ancien propriétaire refusé, renouvellement sans surcoût. |
| STAT-26 | Le worker conserve le reliquat de purge entre deux nettoyages. | Signal encore présent après 16 minutes, effacé à la purge suivante. |
| STAT-27 | La [maintenance photo](src/media/maintenance.rs) revérifie chaque réservation avant suppression. | Reprise après six minutes, ancienne réservation refusée et une seule finalisation par objet. |
| STAT-28 | Le [compteur des boutiques](src/billing/stores/administration/sources.sql) exclut les abonnements remplacés. | Modifier l’acquittement de l’ancien achat Google Play ne change plus le total. |
| STAT-29 | Un [refus push](src/notifications/push.rs) invalide seulement le jeton utilisé pour cet envoi. | Deux refus du premier jeton autour d’un renouvellement, sans troisième authentification. |
| STAT-30 | Le proxy laisse le client administratif servir la page Supervision et contrôle les accès aux outils. | Page avec ou sans barre finale, redirections 308, accès selon le rôle et supervision coupée. |

### Vérifications locales du 30 décembre 2026

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans fonctionnalités par défaut, Clippy général et strict. 441 tests Rust réussis, aucun ignoré.
- [x] **PostgreSQL 18.7 et PostGIS 3.7.** 125 tests sur base neuve, dont les 170 routes et le budget de trois API. Sur le socle historique peuplé, 24 tests ciblés de découverte, maintenance, boutiques, outbox et photos. [Guide des tests](tests/README.md#postgresql-isolé).
- [x] **Migration 015.** Création, mise à niveau, second passage, recréation de schéma et séparation des rôles. Restauration d’une sauvegarde fictive avec `verify-migration-copy.sh --fixture`, 69 tables contrôlées et registre stable.
- [x] **Services locaux.** Quatre tests Valkey et un test S3 sur RustFS. Cinq configurations Compose, quatre configurations Prometheus, 29 règles et 17 expressions Grafana. Test Caddy sans réseau externe avec interface, autorisation et outils simulés.
- [ ] **Livraison ultérieure.** Suivre la [mise à niveau jusqu’à 017](docs/database/database.md#base-existante) avant les nouveaux binaires API et workers. Livrer le proxy pour STAT-30. Aucun déploiement, appel à un fournisseur réel ou test en production.

## Audit correctif STAT-11 à STAT-20

| Constat | Correction | Vérification locale |
| --- | --- | --- |
| STAT-11 | L’administration et Prometheus partagent [quatre tâches et leurs délais](src/operations/maintenance.rs). | Export limité aux quatre tâches actives. Les achats Apple et Google gardent leurs propres métriques. |
| STAT-12 | [La maintenance](src/app/maintenance.rs) attend tous les traitements indépendants et signale l’échec de la planification. | Droit SQL retiré sur une base jetable, succès des matchs, des photos et de la rétention, puis reprise après restitution du droit. |
| STAT-13 | [La planification](db/003_function_postgres.sql) filtre les boutiques activées et décale uniquement les échéances des événements réellement remis en file. | Abonnement Apple exclu quand seul Google est actif, événement en attente préservé, événement terminé réutilisé. |
| STAT-14 | [Découverte DNS](docs/operations/observability.md) de chaque réplique conteneurisée et alerte si toutes les cibles disparaissent. | Trois adresses sur le réseau privé, dépendances distinguées par instance, files partagées comptées une seule fois dans Grafana. |
| STAT-15 | [Nettoyage photo](src/media/maintenance.rs) partiel en échec avec travail restant, dernier succès conservé et compteurs séparés. | Suppression simulée en échec et contrôle du statut SQL, du code `maintenance_partial_failure` et des compteurs. |
| STAT-16 | Les écritures concurrentes du [suivi des passes](src/operations/maintenance.rs) protègent le résultat du traitement effectif contre un abandon concurrent. | [Chevauchement des passes](tests/maintenance_outbox_postgres.rs) et inversion de l’ordre des écritures de démarrage. |
| STAT-17 | [Délai Compose](compose.yaml) de 60 s pour couvrir les arrêts bornés des tâches, des métriques, des pools et de Tokio. | Configurations dev et production résolues localement, arrêt coopératif et expiration avec une tâche ou une ressource bloquée. |
| STAT-18 | [Acquisitions SQL instrumentées](src/infra/postgres.rs), jauges locales disponibles même sans collecte SQL, saturation calculée sur les connexions actives par instance. | [Trois API](src/app/api/contract/budget.rs), 85 sessions, 12 connexions actives sur le premier pool, une attente puis annulation et reprise de la collecte. |
| STAT-19 | `maintenance_job` identifie la tâche et `job` reste réservé à la cible Prometheus. [Grafana](observability/grafana/dashboards/histae-operations.json) affiche le maximum des trois indicateurs par tâche. | [Test PromQL](observability/prometheus/alerts.test.yml) avec travail restant malgré des indicateurs de retard et d’absence à zéro. |
| STAT-20 | [La validation de l’API](src/config/loader.rs) exige les chemins absolus du répertoire d’export et du socket photo en production, y compris avec `--check-config`. | Configuration fictive incomplète, socket relatif refusé et configuration complète acceptée. |

### Vérifications locales du 30 décembre 2026

- [x] **Debian 13, Rust 1.100.0.** Formatage, compilation toutes cibles avec et sans fonctionnalités par défaut, Clippy général et strict. Les 441 tests de `cargo test --locked --all-targets` passent, sans test ignoré.
- [x] **PostgreSQL.** 125 tests sur base neuve, dont les 170 routes assemblées et les trois API. Sur base mise à niveau, 12 tests ciblés couvrent le budget, la maintenance concurrente, les achats et l’outbox. [Procédure locale](tests/README.md).
- [x] **Migration et droits.** PostgreSQL 18.7 et PostGIS 3.7 jetables. Création, reprise du socle historique peuplé, second passage, recréation du schéma et réactivation du rôle de maintenance. Droits de planification refusés à l’API et à l’outbox.
- [x] **Supervision.** Compose dev et production validés localement, y compris la configuration de production sans supervision. Configurations Prometheus, règles et expressions Grafana validées sur cette révision.
- [x] **Services jetables.** Les quatre tests Valkey et le test S3 sur RustFS passent lors de la réexécution complète du [script final](scripts/verify-local-services.sh).
- [x] **Achats.** Six tests Node du vérificateur de boutiques avec données fictives et serveurs locaux.
- [ ] **Recette ultérieure.** Tester la disparition d’une réplique et l’arrêt en charge sur une pile complète. La découverte DNS utilise trois conteneurs factices et la saturation SQL trois routeurs en mémoire. Aucun achat réel ni appel aux boutiques.

## Budget PostgreSQL pour trois API

- [x] **Plafonds.** [Rust](src/config/database.rs) limite les pools principaux à 12 connexions, y compris avec les anciennes valeurs 30 et 20. Les valeurs plus basses sont conservées. Compose est aligné. Le fichier `.env` et les limites serveur restent inchangés.
- [x] **Capacité.** Une, deux ou trois API demandent respectivement 53, 69 ou **85 connexions sur 97 ordinaires**. Le [budget](docs/database/database.md#dimensionner-postgresql-avant-réplication) inclut un worker outbox, une maintenance, les verrous, les tâches ponctuelles et cinq clients supplémentaires. Il reste 12 places ordinaires à trois API, en plus des trois réservées au superutilisateur.
- [x] **Test isolé.** Le [scénario PostgreSQL](src/app/api/contract/budget.rs) intégré à la suite locale confirme 85 sessions simultanées dans `pg_stat_activity`, dont 16 sessions de verrous. Après restitution d’une connexion par API, les trois routeurs indépendants répondent 200 à `/health/ready`.
- [x] **Remplacement.** Le [calculateur](scripts/check-postgres-budget.py) accepte 97 places et refuse 98. Quatre API en demanderaient 101. Actualiser les workers et la première API avant de répliquer, puis limiter à trois le nombre d’API simultanées pendant les mises à jour.
- [x] **Local le 29 décembre 2026, Debian 13 et Rust 1.100.0.** Formatage, compilation avec et sans fonctionnalités par défaut, Clippy général et strict, 440 tests Rust, configurations Compose, quatre tests Valkey et un test RustFS réussis.
- [x] **PostgreSQL/PostGIS jetable le 30 décembre 2026.** Les 124 tests passent, dont les 170 routes assemblées et le budget des trois API. Un premier échec du rejeu d’un « J’aime » ne s’est reproduit ni sur les 12 tests de découverte isolés ni sur la suite complète. Cause indéterminée.
- [ ] **Recette ultérieure.** Mesurer les temps d’attente des pools, la latence et les erreurs sous trafic représentatif avec trois instances. Le test local vérifie le nombre de connexions et la réutilisation des pools.

## Audit correctif STAT-01 à STAT-10

Le [rapport détaillé](docs/development/audit-stat.md) fournit le diagnostic, le code concerné,
les tests et les limites pour chaque constat. « Validé » correspond au périmètre local indiqué.

| Constat | Statut | Résultat et suites |
| --- | --- | --- |
| STAT-01 | CORRIGÉ ET VALIDÉ | Séparation du p95 HTTP, de l’ouverture des flux et de leur durée. Règles et panneaux mis à jour. |
| STAT-02 | CORRIGÉ ET VALIDÉ | Fin serveur, annulation, expiration et erreur distinguées. Le journal d’accès et le statut HTTP restent indépendants de la réception. |
| STAT-04 | CORRIGÉ ET VALIDÉ | 22 déclarations dans 3 workflows, 7 actions épinglées à des commits officiels vérifiés. Actionlint réussi. |
| STAT-05 | CORRIGÉ ET VALIDÉ | Préparation autonome et assistée bornée à 45 s par défaut. Téléchargement séparé. Annulation et retour de la connexion vérifiés. |
| STAT-06 | CORRIGÉ ET VALIDÉ | [Trois API](#budget-postgresql-pour-trois-api) dans le budget PostgreSQL. Pic mesuré de 85 connexions sur 97 ordinaires. |
| STAT-07 | PÉRIMÈTRE RÉVISÉ | Alertes locales consultables dans Prometheus. Le canal de livraison externe du premier lot a été retiré. |
| STAT-08 | CORRIGÉ ET VALIDÉ | Preuves locales et CI reliées à leurs révisions. Recette et livraison rouvertes faute de preuve sur le lot final. |
| STAT-09 | PARTIELLEMENT CORRIGÉ | WebP portable facultatif testé. `DATA_EXPORT_INCLUDE_PHOTO=false` par défaut en attente de décision produit et de recette mobile. |
| STAT-10 | PARTIELLEMENT CORRIGÉ | Prérequêtes CORS mesurées séparément. Évaluer les volumes et limites en amont avant toute nouvelle restriction. |

### Vérifications du lot STAT

- [x] **Local, Debian 13 et Rust 1.100.0.** Formatage, compilation avec et sans fonctionnalités par défaut, Clippy général et strict, 439 tests Rust et RustSec sur 343 dépendances. Les 3 tests d’inventaire passent après actualisation de Postman FR/EN.
- [x] **Services jetables.** 123 tests PostgreSQL/PostGIS, dont l’assemblage des 170 routes. Vérification additionnelle de la mise à niveau géographique, séparation des rôles et deux restaurations fictives jusqu’à 013. Quatre tests Valkey et un RustFS réussis.
- [x] **Supervision locale.** Compose, Prometheus, alertes et requêtes Grafana validés sur cette révision.

### Validations restantes

Les [validations historiques](docs/development/audit-stat.md#validations-historiques)
sont réexaminées individuellement avec leurs prérequis, commandes et critères de réussite.

- [ ] **Technique en recette.** Utiliser une sauvegarde représentative anonymisée, contrôler les preuves de consentement et les éditions archivées via le proxy, puis mesurer les verrous, la charge multiréplique et le débit des prérequêtes CORS.
- [ ] **Livraison et staging.** Après autorisation de publication, obtenir une CI verte du nouveau SHA. Relier les clients à la même base de recette pour les inscriptions, retraits, changements d’édition, rotations et sessions WebAuthn.
- [ ] **Appareils et prestataires.** Vérifier les passkeys physiques, la reconnexion SSE sur appareils mobiles et le cycle des achats avec Apple Sandbox et le canal de test Google Play.
- [ ] **Produit et validation humaine.** Faire approuver les textes et procédures, décider de l’inclusion du WebP et valider sa conservation sur les clients distribués.
- [ ] **Suivi des incidents.** Organiser la consultation des alertes et tester la perte de l’hôte de recette depuis une infrastructure indépendante.

## Historique antérieur au lot STAT

Les résultats ci-dessous décrivent les lots précédents sur leurs révisions respectives.

### Changements précédents

- [x] **28 décembre · `b6a73bb`** — Retrait de la génération OpenAPI. [L’inventaire des routes](tests/route_inventory.rs) compare les déclarations Rust, le contrat HTTP, les droits admin et les collections Postman FR/EN.
- [x] **28 décembre · `81de5af`** — Limitation des requêtes simultanées et des corps JSON, contrôle des compteurs Valkey, plafonnement de la recherche de profils et séparation de la clé des curseurs. Les challenges de revue Google Play sont à usage unique.
- [x] **27 décembre · `a6c2646`, `4bca188`, `0117705`** — Passage à Rust 1.100 et SQLx 0.9.1, remplacement de Chrono par `time`, centralisation des horloges et de la sérialisation des dates.

### Corrections et ajouts proposés

- [x] **Renforcer les contrôles HTTP communs.** Le 29 décembre, harmonisation du traitement des en-têtes répétés pour les autorisations, les sessions, l’origine, la supervision, les clés d’idempotence et les identifiants de requête. Les prérequêtes CORS reçoivent aussi les protections du navigateur. Le [rapport des 170 routes](docs/api/route-checks.md#résultats-et-corrections-du-29-décembre-2026) détaille les huit constats, les corrections et leurs limites.

### Tests des lots précédents

- [x] **Routeur assemblé sur base jetable.** Le 29 décembre, les 170 opérations sur 138 chemins ont fourni les réponses attendues sans session. Les contrôles couvrent aussi les 73 réponses `HEAD`, les listes `Allow`, les 36 mutations admin sous session avec origine répétée, les 23 exigences d’authentification récente et les 14 accès réservés au superadmin. Le [lanceur PostgreSQL](tests/README.md#postgresql-isolé) inclut désormais cette vérification.
- [x] **Régression locale du 29 décembre.** Sur Debian 13, 434 tests Rust, 122 tests sur PostgreSQL/PostGIS isolé, 4 sur Valkey et 1 sur RustFS ont réussi. Formatage, compilation avec et sans fonctionnalités par défaut et Clippy passent. Aucun appel à la production.
- [x] **Contrat HTTP.** Les 51 tests de `route_inventory`, `http_contract`, `profiles_contract` et `discovery_contract` passent. La saturation des 256 requêtes ou des huit traitements photo renvoie `503` avec `Retry-After`. Les places redeviennent disponibles après expiration ou annulation.
- [x] **Services isolés.** Les [suites](tests/README.md) passent avec PostgreSQL/PostGIS, Valkey et RustFS jetables. Découverte (12), revue Google Play (11), Valkey (4), codec (6) et S3 (1). Un seul des deux usages concurrents du challenge aboutit, le rejeu échoue et le compteur Valkey repart à un après expiration.
- [x] **Plusieurs répliques en local.** Des routeurs Axum indépendants reprennent le même curseur avec la [clé de découverte partagée](docs/deployment/production-secrets.md#clé-des-curseurs). Après rotation JWT, un jeton renouvelé permet de poursuivre. Seule la rotation de la clé de découverte entraîne `400 invalid_cursor`.
- [x] **Livraison coordonnée en local.** Les étapes de contrôle du workflow ont été reproduites sur les révisions ci-dessous. Les exemples de profils, les six slugs et les quatre langues concordent. Les suites `profiles_postgres` et `outbox_postgres` passent sur base migrée, y compris les six fiches, les quatre consentements, la lecture d’une archive après publication et la 404 d’une édition inconnue.

### Révisions locales des lots précédents des 28 et 29 décembre 2026

| Projet | Révision locale | Vérifications |
| --- | --- | --- |
| API Rust | `1390d5287d916cd6cb6259063ddbe96c3f2f5594` avec les changements de ce lot | Rust 1.100.0, formatage, compilation avec et sans fonctionnalités par défaut, Clippy, 286 tests unitaires, contrats et intégrations ci-dessus |
