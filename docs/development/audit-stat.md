# Consolidation STAT-01 à STAT-10

Vérifications du 29 décembre 2026 sur Debian 13, Rust 1.100.0. L’audit initial visait
`0cd5e1e4cea1c3cf18ab90dadb691c981ab0e6d1`. Le point de départ de cette reprise est
`f8949e6249241bc332c17151eee928b5f8c87198`, arbre propre. Les résultats locaux incluent
les modifications non commitées de ce lot. Les contrôles hébergés plus bas concernent
uniquement les commits publiés. Aucun déploiement, test de production ou envoi réel.

## Résultats par constat

### STAT-01 · CORRIGÉ ET VALIDÉ

Le [cycle HTTP](../../src/http/lifecycle.rs) attendait EOF, erreur ou abandon pour relever une durée
depuis le début de la requête. [OperationalMetrics](../../src/operations/metrics.rs) alimentait alors
le même histogramme pour une lecture courte et une session SSE. Le seuil de volume de l’alerte
utilisait toutes les requêtes. Les téléchargements avaient le même problème.

`observe_response` compte le statut dès que le gestionnaire rend les en-têtes. Les flux sont identifiés
par `text/event-stream` ou une pièce jointe, sauf HEAD. Le [statut admin](../../src/operations/status.rs)
et [Prometheus](../../src/operations/prometheus.rs) utilisent le nombre de mesures ordinaires pour la
latence. Les deux histogrammes de flux séparent ouverture et durée, avec deux types et quatre fins
possibles. Les [règles](../../observability/prometheus/alerts.yml) et le [dashboard](../../observability/grafana/dashboards/histae-operations.json)
utilisent ces séries. Les [cas promtool](../../observability/prometheus/alerts.test.yml) passent avec
une vie SSE longue, un volume ordinaire insuffisant, des annulations et un p95 réellement élevé.
Le test Rust `stream_headers_are_counted_immediately_and_terminal_outcomes_once` vérifie les compteurs
avant et après fermeture. Une durée d’ouverture mesure la disponibilité de la réponse côté serveur.
Le transport et l’affichage Grafana sur la pile déployée restent hors de cette mesure.

### STAT-02 · CORRIGÉ ET VALIDÉ

Le statut 200 était le seul résultat observable, même après abandon. Le [corps observé](../../src/http/lifecycle.rs)
et le [téléchargement](../../src/privacy/export/service.rs) partagent un enregistrement de fin consommé
une seule fois. La minuterie peut déclarer une expiration sans nouveau sondage du corps.
Le dernier octet attendu libère le créneau même si le serveur ne demande jamais EOF. Une lecture
trop courte produit une erreur. La [réponse](../../src/privacy/export/http.rs) garde son statut.
Le compteur de fin côté serveur ne certifie ni la réception réseau ni l’écriture sur le téléphone.

`record_self_export` journalise l’accès à l’export préparé avant remise du fichier, indépendamment de
la fin du transfert. Les tests de lecture complète, fichier tronqué, erreur, abandon, délai sans
lecture, nettoyage et journalisation passent dans le module et les [contrats](../../tests/privacy_rights_contract.rs).
L’alerte sur les téléchargements exclut les annulations. Vérifier les seuils sur le trafic de recette.

### STAT-03 · FAUX POSITIF

Les trois dépôts clients ont répondu `visibility=public` aux requêtes anonymes de métadonnées
GitHub le 29 décembre. Ils partagent le propriétaire de l’API. Aucun droit privé supplémentaire
n’est nécessaire actuellement. Le [workflow](../../.github/workflows/release-contracts.yml)
conserve la lecture seule et `persist-credentials: false`. Il vérifie désormais les quatre HEAD
après checkout. Les comparaisons locales et actionlint passent. Aucun jeton ni secret ajouté.
Le [plan de transition GitHub App](../deployment/integration.md#accès-aux-contrats-interprojets)
s’applique en cas de privatisation. Le workflow manuel modifié n’a pas été exécuté sur GitHub.

### STAT-04 · CORRIGÉ ET VALIDÉ

Les trois workflows utilisaient des tags majeurs mobiles. Les 22 déclarations externes de
[backend](../../.github/workflows/backend.yml), [RustSec](../../.github/workflows/rustsec.yml)
et [release-contracts](../../.github/workflows/release-contracts.yml) utilisent des commits complets
avec commentaire de version. Les références ont été comparées avec `git ls-remote --tags` sur les
dépôts officiels, en résolvant les tags annotés. Aucune montée de version majeure.

| Action officielle | Version résolue | Commit |
| --- | --- | --- |
| [checkout](https://github.com/actions/checkout) | v7.0.1 | `3d3c42e5aac5ba805825da76410c181273ba90b1` |
| [cache](https://github.com/actions/cache), restore et save | v6.1.0 | `55cc8345863c7cc4c66a329aec7e433d2d1c52a9` |
| [setup-node](https://github.com/actions/setup-node) | v7.2.0 | `8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce` |
| [action-setup](https://github.com/pnpm/action-setup) | v6.1.1 | `73e46992e05b19abd31f2f3c20e0e7370d762115` |
| [setup-buildx-action](https://github.com/docker/setup-buildx-action) | v4.4.1 | `f87e5991a6d7451dcb8d9637bfbc97413f497069` |
| [build-push-action](https://github.com/docker/build-push-action) | v7.4.0 | `c3c9e263c25d99ce0380d002d59b67737d91b0dc` |
| [flutter-action](https://github.com/subosito/flutter-action) | v2.24.0 | `65e5822761c45b7f5db6a348c78e39e77e3ff2dc` |

Actionlint 1.7.12 valide les trois fichiers. La [configuration Dependabot](../../.github/dependabot.yml)
garde l’écosystème `github-actions` à la racine en périodicité hebdomadaire. La prochaine proposition
automatique et la CI hébergée du futur commit restent à observer.

### STAT-05 · CORRIGÉ ET VALIDÉ

Le [magasin PostgreSQL](../../src/privacy/export/pg.rs) borne les requêtes individuellement, ce qui
ne limitait pas la somme des pages. La minuterie de remise du fichier démarrait avant la fin du journal.
Le [service](../../src/privacy/export/service.rs) borne maintenant toute la préparation des deux
parcours. Le [paramètre](../../src/config/runtime.rs) vaut 45 s, de 1 à 50 s. Les fichiers Compose
le transmettent à [l’API](../../src/app/api/router.rs). Caddy attend 60 s pour les en-têtes
(`histae-reverse-proxy`, `b5fbd21e`, `Caddyfile`), Flutter deux minutes
(`lib/core/network/api_client.dart`). Conserver de la marge pour l’admission et l’authentification.

L’instantané reste en lecture seule et `REPEATABLE READ`. Le créneau suit la création du fichier
dans la tâche bloquante. Les [tests de contrat](../../tests/privacy_rights_contract.rs) vérifient
annulation et expiration sur les deux types d’export. Le [test SQL](../../tests/privacy_rights_postgres.rs)
observe l’attente réelle d’un verrou, laisse expirer la préparation puis vérifie, après libération,
qu’un pool d’une seule connexion accepte une nouvelle transaction non limitée à la lecture.
Le délai borne l’attente applicative. Une opération disque commencée ou une requête SQL envoyée
peut finir après le retour du délai. Voir les [limites de nettoyage](../features/privacy-and-photo-security.md#exports).

### STAT-06 · CORRIGÉ ET VALIDÉ

Le [serveur](../../docker/postgres/postgresql.conf) a confirmé par `postgres -C` les valeurs
100, 3 et 0, soit 97 connexions ordinaires. L’ancien commentaire attribuait quatre connexions
supplémentaires à tous les workers. Seules [l’API](../../src/app/api/resources.rs) et
[l’outbox](../../src/app/outbox.rs) créent le [pool de verrous](../../src/infra/postgres_locks.rs).
Le [migrateur](../../src/bin/db_migrate.rs) et [l’enrôlement](../../src/bin/admin_bootstrap.rs)
bornent désormais leurs pools séquentiels à une connexion. Aucun changement de capacité serveur.

Avec les anciens pools de 30 pour l’API et de 20 pour les workers, le calcul initial donnait
87, 121 et 155 places pour une, deux et trois API. La correction complémentaire du 29 décembre
plafonne les pools principaux à 12. Le [calculateur](../../scripts/check-postgres-budget.py)
donne désormais 53, 69 et 85 places, dont cinq pour l’exploitation.
Le [test isolé](../../src/app/api/contract/budget.rs) confirme le pic à trois API.
Voir les [conditions de remplacement](../database/database.md#dimensionner-postgresql-avant-réplication)
avant toute réplication. Ce contrôle ne mesure pas les performances sous charge.

### STAT-07 · PARTIELLEMENT CORRIGÉ

Le [mode par défaut](../../observability/alertmanager/alertmanager.yml) reste local. La [surcharge](../../compose.alert-webhook.yaml)
charge le destinataire par fichier secret. Le [webhook](../../observability/alertmanager/webhook.yml)
désactive les redirections et transmet les résolutions. Les quatre configurations Prometheus
collectent maintenant Alertmanager, y compris les préfixes des piles intégrées.
Le [récepteur isolé](../../scripts/verify-alert-webhook.mjs) a refusé la première livraison avec 503,
constaté le compteur d’échec, reçu la nouvelle tentative à 17 h 07 min 24 s UTC et la résolution
à 17 h 07 min 26 s UTC. Les délais de groupement étaient réduits.

Une alerte de panne de livraison doit aussi être consultable hors du canal en panne. Le
[runbook](../operations/observability.md#webhook-privé) précise les droits du fichier, le filtrage
des métadonnées, le choix du relais et la sonde indépendante. Aucune permanence humaine ni
infrastructure externe n’a été configurée ou testée.

### STAT-08 · CORRIGÉ ET VALIDÉ

La case « Recette et livraison » mélangeait simulations locales et livraison sans preuve associée.
Le [bilan historique](backend-audit.md), le [suivi 009](consolidation-009.md) et la
[consolidation finale](consolidation-finale.md) ne valent que pour leurs périmètres respectifs.
La [feuille de route](../../ROADMAP.md) distingue les SHA, exécutions hébergées, essais locaux,
recettes externes et décisions en attente. Les nouvelles modifications restent hors CI hébergée.

### STAT-09 · PARTIELLEMENT CORRIGÉ

`profile.photo` contenait uniquement une URL signée de 60 s, d’après le [domaine média](../../src/media/domain.rs)
et [le service](../../src/media/service.rs). Elle ne permet pas une récupération durable.
Le champ facultatif `photo_webp_base64` est disponible sur décision du propriétaire, désactivé
par défaut. Cette option conserve l’URL, son expiration et le format des clients existants.
Le [lecteur S3](../../src/media/s3.rs) limite la lecture à 500 000 octets après fermeture de
l’instantané. Le service vérifie propriétaire, format, dimensions et taille JSON. Pas de nouvelle
copie persistante sur le serveur. Le fichier du titulaire peut survivre à la suppression de son compte.

Lecture RustFS vérifiée dans [media_integration](../../tests/media_integration.rs). Les contrats
vérifient activation, absence par défaut, exactitude des octets, propriétaire et dépassement.
Décider de [l’activation](../features/privacy-and-photo-security.md#exports) après examen de la
rétention côté client et essai de l’archive complète sur les versions mobiles distribuées.

### STAT-10 · PARTIELLEMENT CORRIGÉ

Le [middleware CORS](../../src/http/router.rs) répondait avant tout observateur. Le test
[http_contract](../../tests/http_contract.rs) confirme maintenant des compteurs distincts pour
origine admise et refusée, hors des quotas et histogrammes métier. Aucun label libre. Réponse 204,
en-têtes et cache CORS inchangés. Le Caddyfile local impose des limites de taille et de durée.
Aucune politique de débit OPTIONS de bout en bout n’est démontrée par les configurations disponibles.
Aucun nouveau seuil bloquant sans mesure des volumes légitimes et des limites du fournisseur
en amont. Vérifier ces deux points sur l’infrastructure de recette.

## Problèmes connexes traités

- Les calculs du statut administrateur utilisaient le total de réponses comme dénominateur,
  alors que l’histogramme révisé ne contient que les réponses ordinaires. Les deux utilisent
  désormais le nombre de mesures de latence.
- Une réponse avec `Content-Length` peut s’arrêter au dernier bloc, sans seconde lecture.
  Le transfert reconnaît ce bloc et détecte aussi un fichier tronqué.
- Le délai de téléchargement pouvait être entamé par le journal d’accès. La minuterie démarre
  après cette écriture. L’ouverture bloquante du fichier conserve son permis en cas d’annulation.
- L’ancienne image locale 012 a échoué au contrôle du registre attendu en 013. Le contrôle
  a été conservé. La répétition a utilisé le binaire actuel dans une image de test sans réseau.
  Le premier assemblage de cette image n’était pas lisible par l’utilisateur non privilégié.
  Les permissions ont été corrigées uniquement sur la copie temporaire de l’exécutable.

## Preuves de validation

### CI hébergée

Métadonnées publiques de GitHub Actions consultées le 29 décembre, filtrées par `head_sha`
et vérifiées sur le champ de chaque run. Les cinq exécutions suivantes étaient terminées
avec la conclusion `success`. Dans le dépôt concerné, ouvrir `Actions` ou consulter
`gh run view ID --repo OWNER/DEPOT --json headSha,conclusion,url`.

| Projet | SHA exact | Workflow et numéro de run |
| --- | --- | --- |
| API avant ce lot | `f8949e6249241bc332c17151eee928b5f8c87198` | `backend.yml` 52568782387 et `rustsec.yml` 52568782380 |
| App | `e43d064c917f9e3b9fea8792f9d34062f05090f7` | `mobile.yml` 52434279362 |
| Dashboard | `525de69ff737f75825c620884f81fd7b9f90c15c` | `dashboard.yml` 52518037154 |
| Site | `e8e1cfed27ba26406d511def9222f23703fc51c6` | `site.yml` 52518058704 |

Aucune preuve de `release-contracts.yml` pour ce groupe de révisions. Aucun résultat hébergé
pour l’API modifiée. La version antérieure de la feuille de route référençait d’autres SHA
pour l’API, le dashboard et le site. Les résultats d’alors restent historiques.

### Exécution locale sur l’arbre modifié

| Contrôle | Résultat observé |
| --- | --- |
| `cargo fmt --all -- --check`, `cargo check --locked --all-targets` avec et sans fonctionnalités par défaut | Réussite |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` et étape stricte de [backend.yml](../../.github/workflows/backend.yml) | Réussite, y compris les binaires |
| `cargo test --locked --all-targets` | 439 réussites, 20 suites non vides, 0 échec, 0 ignoré. Les 321 tests ciblés sont inclus. |
| [Lanceur PostgreSQL](../../scripts/verify-continuation-postgres.py) avec le migrateur natif recompilé | 123 réussites, 27 suites, dont le routeur assemblé et 4 scénarios de droits et exports. Passage de mise à niveau géographique avec `--test outbox_postgres` également réussi. |
| [Séparation des rôles](../../scripts/verify-postgres-roles.sh) | Installation, second passage et remise à zéro sur instance jetable réussis |
| [Restauration](../../scripts/verify-migration-copy.sh) sur PostgreSQL 18.7 / PostGIS 3.7.0 | `--fixture` et `--fixture-v11` jusqu’à 013 avec le nouveau migrateur. 69 tables contrôlées dans chaque cas, registre, preuves et second passage stables. |
| [Services jetables](../../scripts/verify-local-services.sh) | 4 tests Valkey et 1 RustFS réussis. Configurations Compose dev et production validées hors ligne avec secrets fictifs, sans démarrage de production. Quatre configurations Prometheus, 30 règles, tests promtool, Alertmanager et webhook réussis. |
| `bash scripts/audit-rust.sh` | cargo-audit 0.23.0, 1 709 avis chargés, 343 dépendances examinées, aucun échec. Graphe SQLx PostgreSQL seul. |
| Contrats croisés | Les deux comparaisons jq du workflow ont réussi sur les trois SHA clients ci-dessus. Profils identiques, six slugs et quatre langues concordants. |
| Copies temporaires des clients | 56 tests Flutter, 33 tests Vitest du dashboard (contrat et documents). Le test de contrat isolé fait partie des 33. |
| Chromium local | 10 scénarios dashboard avec authentificateur virtuel et API simulée. Export statique du site, post-traitement et 6 scénarios Chromium réussis. Une première tentative dashboard avec une URL de test erronée a expiré. La reprise utilise `VITE_API_URL=/api`, comme la CI. |
| Grafana | JSON lisible, 17 identifiants de panneaux distincts, 18 expressions acceptées par promtool. Aucun contrôle visuel sur l’instance déployée. |


Les tests d’intégration ont utilisé seulement des données synthétiques. Les données réelles,
la disponibilité en production et les approbations humaines n’ont pas été contrôlées.

## Les douze validations historiques

Les numéros reprennent la mission. Les critères externes suivants concernent un environnement
de recette autorisé. N’inscrire aucune donnée personnelle dans le dossier de preuves.

| N° | État démontré | Prérequis et critère de clôture |
| --- | --- | --- |
| 1. Sauvegarde représentative | **Staging ouvert.** Deux archives synthétiques restaurées localement. | Préparer une archive représentative anonymisée, les rôles, les images identifiées et le catalogue compagnon si nécessaire. Sur machine isolée, suivre [la procédure](../database/adoption.md) et lancer `bash scripts/verify-migration-copy.sh "$ARCHIVE" "$PG" "$API"`. Comparer volumes, registre, triggers, preuves et durée avec les objectifs de reprise. |
| 2. CI sur quatre SHA | **Confirmée sur les quatre commits de départ** ci-dessus. Nouvelle API ouverte. | Après autorisation de commit et publication, obtenir les runs verts du nouveau SHA API et des trois clients retenus. Déclencher manuellement `Pinned release contracts` sur la référence API retenue avec les trois SHA complets et conserver ses quatre HEAD et son URL. |
| 3. Paiements Apple et Google | **Recette externe ouverte.** Tests Rust de facturation et données simulées seulement. | Comptes de test App Store Sandbox et Google Play, produits, appareils et callbacks de recette. Tester achat, restauration, renouvellement, annulation et remboursement. Exiger droits cohérents après relecture, notification rejouée sans double attribution et absence d’accès croisé. Voir [boutiques](../features/store-billing.md). |
| 4. Validation juridique | **Décision humaine ouverte.** Cohérence des textes, langues et versions contrôlée techniquement. | Faire relire les six documents dans les quatre langues, les procédures de retrait, conservation et export, y compris la photo. Conserver une approbation datée par version et empreinte avant publication. |
| 5. Migrations et consentements | **Validé localement sur données fictives.** Voir les deux restaurations et les tests de retrait. | Conserver les preuves du registre et les empreintes des événements avant et après deux passages. Refaire le contrôle sur l’archive de la ligne 1 pour conclure sur la recette. |
| 6. WebAuthn navigateur | **Chromium local validé avec clé virtuelle.** Intégration matérielle ouverte. | Sur origine HTTPS de recette, vérifier RP ID et cookie sécurisé avec API réelle. Enrôler une clé, se reconnecter, renouveler la preuve, révoquer dans un second onglet et constater la perte d’accès des deux côtés. |
| 7. Contrats inter-dépôts | **Validé localement au périmètre des fixtures et parseurs.** | Reproduire les étapes jq, Vitest et Flutter du [workflow](../../.github/workflows/release-contracts.yml). Conserver le run commun sur les SHA définitifs, puis comparer les réponses d’une même base avec les clients connectés. |
| 8. Reconnexion SSE | **Partiel.** Flux, reprise et perte de relais testés dans les suites Rust et Valkey. | Deux appareils Flutter réels avec comptes fictifs, réseau de recette. Provoquer coupure, changement de réseau, arrière-plan et redémarrage du relais. Vérifier la relecture persistante, l’absence de doublon et la fin après révocation. |
| 9. Contention SQL | **Partiel.** Verrous, annulations, concurrence et plans de requête testés localement. | Fixer les objectifs de latence, les volumes, la répartition des lectures, écritures et exports. Tester les pics prévus avec les [budgets](../database/database.md#dimensionner-postgresql-avant-réplication) à une, deux puis trois API. Mesurer p95, erreurs, attentes, saturation et retour à la normale. |
| 10. Astreinte | **Partiel.** Refus, reprise, envoi et résolution sur relais fictif. | Sélectionner une permanence et un relais privé. Monter le secret, vérifier l’acquittement humain puis la résolution. Démontrer une notification indépendante lors de la perte simulée de l’hôte de recette. Voir [le runbook](../operations/observability.md#webhook-privé). |
| 11. Anciennes éditions | **Partiel.** Archives et publication PostgreSQL testées. Le lecteur Chromium simulé rejette une empreinte erronée et ne substitue pas une version. | Conserver une édition fictive, en publier une seconde sur la pile de recette. Relire la première par URL versionnée dans chaque langue via le proxy, comparer le contenu et l’empreinte, vérifier 404 sur une version inconnue et la reprise après indisponibilité. |
| 12. Inscription et consentements | **Partiel.** Identité, quatre documents, décisions et retraits vérifiés par suites séparées. | Sur la même pile de recette isolée, contrôler `/health/ready` et les quatre entrées de `/api/legal/documents` avant inscription. Avec numéros de test, vérifier OTP, les quatre décisions, refus, reprise, changement d’édition avant validation, preuve persistée et retrait. Valider aussi sur les clients mobiles distribués. |

### Limites d’environnement

Aucune validation de production. Aucun accès à une sauvegarde réelle. Aucun test sur appareil physique
ni utilisation de comptes de boutique réels. Les services de test et les copies temporaires des clients
ont été supprimés. Les dépôts clients, les migrations appliquées et le fichier `.env` de travail sont inchangés.
