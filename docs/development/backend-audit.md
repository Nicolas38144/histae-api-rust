# Consolidation backend

La vérification finale porte sur main, `911e9c6f7e2d593735cfeb9b7d9d66d893bfd125`,
avec les modifications locales décrites ici, crate 0.1.0, Rust 1.88.0.
L’examen a commencé sur `12b8df0`. La mise à jour vers la référence demandée
a retiré les anciens outils de migration SeaweedFS et actualisé les notices.
Elle n’a modifié ni Rust ni SQL ni les tests. Les contrats mobiles ont été
relus sans écriture sur la version demandée 1.0.19+19 (`3658264`) et la
version disponible 1.0.20+20 (`7f6b806`).

**20 points examinés.** 14 corrections vérifiées localement, 1 correction
dont l’exécution hébergée reste à valider, 3 changements jugés non applicables
au périmètre actuel et 2 décisions produit avec des protections déjà testées.
Aucun point classé déjà corrigé ou bloqué par une dépendance externe.
Les résultats ne constituent pas une recette de production.

Les chemins Rust sont relatifs à `src/`. Le numéro 01 désigne API-01 et ainsi de suite.
Chaque statut porte sur le défaut décrit et les scénarios indiqués, sans
extrapolation à l’environnement de production. Les références aux tests
sont des noms de cibles Rust sauf mention contraire.

[Architecture et garanties](architecture.md) · [Adoption PostgreSQL](../database/adoption.md) ·
[Contrat Flutter](../api/mobile-transition.md) · [Supervision](../operations/observability.md)

| ID | Défaut | Diagnostic | Preuves | Correction | Fichiers | Tests | Statut |
|---|---|---|---|---|---|---|---|
|01|Document obsolète|Édition courante attribuée sans preuve|ConsentChange sans preuve|Valider tout le lot, distinguer ancien client|profiles/{domain,service,pg}.rs|profiles_contract, localization_postgres|Corrigé et vérifié|
|02|Révocation concurrente|Session contrôlée avant écriture|lock_available_match ignorait la famille|Vérifier la famille et les dates sous verrou dans les opérations de conversation|matches/{http,store,service}.rs, matches/pg|matches_postgres|Corrigé et vérifié|
|03|Ban|Projections et messages accessibles au partenaire|deleted_at seul|Suspendre les accès sans purger, arbitrer la lecture historique|matches/pg|matches_postgres|Décision produit nécessaire|
|04|Relais arrêté|EOF termine la tâche|stream.next|Superviser et invalider les flux|infra/redis.rs, notifications/sse.rs|redis_integration|Corrigé et vérifié|
|05|Saturation|Full seulement journalisé|try_send|Fermer hors file|infra/redis.rs|redis_integration|Corrigé et vérifié|
|06|Perte après commit|Publication directe|deliver|Outbox des invalidations|db/004_realtime.sql, notifications/delivery.rs, outbox|outbox_postgres|Corrigé et vérifié|
|07|Historique SQL|Découpe par commentaires|split_once|Empreintes et adoption contrôlée|infra/migrations.rs, db|outbox_postgres|Corrigé et vérifié|
|08|Diffusion globale|Un filtre par flux|broadcast global|Registre ciblé par utilisateur|notifications/sse.rs|sse_contract, notifications::sse|Corrigé et vérifié|
|09|Limites locales|Compose déploie une API par pile, plafond de ressources par processus|StreamAdmission 512/3|Conserver la portée locale explicite|notifications/sse.rs, compose.production.yaml|sse_contract|Non applicable|
|10|Reprise|Les événements ne sont pas un journal|Pagination par date et UUID|Relire les droits et pages utiles après reconnexion|matches/service.rs|matches_contract|Non applicable|
|11|Lease|Renouvelé uniquement au démarrage|process_event|Renouveler pendant le traitement|outbox/{worker,pg}.rs|outbox_postgres, outbox::worker|Corrigé et vérifié|
|12|Double achat|Deux lectures séparées avant paiement|purchase_allowed, apply|Opération atomique purchase_account, exclusivité commerciale à trancher|billing/stores|store_billing_postgres|Décision produit nécessaire|
|13|URL déjà signée|Fenêtre de 60 s documentée|signature S3|Conserver le délai et no-store|media/s3.rs|media::s3|Non applicable|
|14|Clé obsolète lors de la signature|Droits issus du cliché SQL|list_for_user puis signature|Revalider les clés avant signature|matches/pg/matches.rs|matches_postgres|Corrigé et vérifié|
|15|Blocages|Liste complète sans plafond|fetch_all|Curseur composé et transition|privacy/pg.rs|administration_reports_postgres|Corrigé et vérifié|
|16|Couplage SQL|Le port interprétait toutes les violations uniques|is_unique|Qualifier la collision de paire dans l’adaptateur|matches/store.rs|matches_contract|Corrigé et vérifié|
|17|Éligibilité|Divergence entre continuation et activité|lock_eligible_accounts|Partager la garde des participants|matches/pg/access.rs, identity/pg_guards.rs|matches_postgres|Corrigé et vérifié|
|18|Observabilité|Pas de distinction relais/commandes|render_snapshot|Métriques à labels constants|operations/prometheus.rs|promtool|Corrigé et vérifié|
|19|CI|Aucun workflow|tests/README.md|CI isolée|.github/workflows|commandes ci-dessous|Corrigé mais non validé à l’exécution|
|20|Langue|Déduplication par version et état|record_consents|Comparer la preuve explicite|profiles/pg.rs|localization_postgres|Corrigé et vérifié|

## Décisions et risques résiduels

- **02 et 17.** Les commandes de conversation et l’historique exigent un
  acteur dont le compte, la famille de session et la date d’expiration
  proviennent de l’identité authentifiée. La vérification sous verrou couvre
  les rejeux. Une clôture ne dépend que du compte de son auteur après contrôle
  d’appartenance. Les règles de découverte et la pause ne doivent pas empêcher
  un retrait ou une clôture. La continuation contrôle aussi les accords et les
  droits payants avant débit. Les lectures de listes et du quota ne verrouillent
  pas les sessions. Aucune annulation rétroactive des opérations engagées,
  ni garantie globale de sérialisation des appels externes avec un logout.
- **03.** L’accès du partenaire est suspendu sans détruire la conversation.
  Le maintien éventuel d’une lecture historique séparée exige une décision.
  Un ban ne suspend pas à lui seul un abonnement externe. Un téléphone déjà
  connecté peut conserver une copie. Le serveur ne peut pas la rappeler.
- **09 et 10.** Les plafonds par instance sont une protection de ressources
  adaptée à une API par pile. Une seconde instance peut accepter trois autres
  flux. Une limite commerciale globale n’est pas spécifiée. Les pages actuelles
  ne portent aucune preuve de synchronisation différentielle. Une relecture
  est nécessaire pour les expirations et suppressions. Ne promettre ni
  remise exactement une fois ni lecture incrémentale par `Last-Event-ID`.
- **12.** Un compte éligible reçoit un identifiant stable, sans créer de
  transaction commerciale en base. Deux demandes rapprochées peuvent obtenir
  le même identifiant avant tout achat. Bloquer l’autre store nécessiterait
  de définir l’exclusivité, le délai d’abandon, la reprise après paiement
  interrompu et le traitement d’un second abonnement déjà payé. La vérification
  de propriété, la restauration, l’acquittement et la réconciliation demeurent
  indépendants. Recette Apple/Google sandbox sur appareils indispensable.
- **13 et 14.** Le contrôle initial de la page est suivi d’une nouvelle lecture
  des clés encore visibles, groupée pour tous les candidats. Un remplacement,
  un retrait ou une modération déjà observables à cette lecture empêchent
  la signature de l’ancienne clé. Une révocation postérieure reste possible.
  Une URL signée peut fonctionner 60 secondes après émission, même hors de
  l’application. `private, no-store` n’efface aucune copie déjà reçue.
  Une révocation immédiate imposerait de contrôler chaque lecture au niveau
  d’une passerelle et de réexaminer les caches. Aucun changement de ce contrat
  de distribution sans exigence produit explicite.
- **01 et 20.** L’édition et la traduction présentées sont nécessaires à une
  preuve explicite. Le marqueur de preuve n’est pas une preuve de lecture
  humaine. Exiger systématiquement cette preuve impose d’abord une livraison
  mobile et une stratégie de redemande aux anciens comptes.
- **19.** Le workflow ne déploie rien. Sa première exécution GitHub, les
  avis des registres, les capacités et les durées des runners restent à vérifier.
  Les sorties locales ne valent pas validation d’un runner hébergé.

## Vérifications complémentaires

Le contrat de rejeu associe expéditeur, clé, match et contenu. La contrainte
SQL et `ON CONFLICT` sont conservés. Les tests de messages concurrents
vérifient le résultat et l’absence de texte privé dans les notifications.
Les suites `mobile_identity`, `http_contract`, `matches_contract`,
`otp_sweego_contract` et `privacy_rights_contract` couvrent notamment
la rotation, les réponses perdues, les gardes de session et `Retry-After`.
Les tests de stockage et de facturation utilisent des données fictives.
Les essais ne déclenchent pas de SMS, push ou paiements réels.

Constats additionnels traités pendant l’exécution des tests.

- Différence de représentation de `gen_random_uuid()` entre le rôle propriétaire
  et un administrateur de fixture. Le catalogue normalise uniquement la variante
  qualifiée de cette fonction et fixe le chemin de résolution des noms.
- La première publication après une coupure pouvait échouer malgré un
  abonnement sain. Seul cet envoi est réessayé une fois avec le même événement.
  Aucun rejeu automatique de l’incrément Valkey.
- Le compteur SQL de tentatives est plafonné au maximum de sa contrainte
  afin qu’une suite de crashes sans acquittement ne bloque pas tout un lot.
- Le log du migrateur utilisait un champ absent de la liste des champs admis.
  Le compteur est désormais accepté et les diagnostics techniques ciblent le
  journal configuré sans joindre le SQL, les valeurs des requêtes ni les secrets.
- Le lanceur PostgreSQL omettait la cible `postgres_compatibility` qui crée
  un schéma temporaire. Elle rejoint les fixtures administrateur isolées.
- Un test HTTP a révélé une fermeture avant `connected` lors de la destruction
  du routeur après acceptation. La réponse garde le service et le permis
  jusqu’à sa fermeture. L’arrêt explicite et la perte de génération gardent
  priorité sur le flux.
- Le formatage et Clippy ont révélé des écarts antérieurs, notamment un
  champ redondant dans le push, des types complexes et des différences de
  formatage dans des fichiers sans modification métier.

## Mesures et coût des garanties

- **Diffusion locale.** Le test `global_observers_measure_the_previous_filtering_cost`
  reproduit la diffusion globale avec 512 observateurs et 512 signaux pour
  un compte. Avec trois places pour ce compte, 509 observateurs écartent
  260 608 événements au total. Dans `targeted_fanout_isolates_lag_and_retires_idle_recipients`,
  les 509 flux hors cible ne reçoivent aucun événement. Parmi les trois
  places réservées au compte, un lecteur reçoit les 512 signaux, un autre
  accumule du retard et le troisième permis teste le plafond. Le registre est
  vide après libération des 512 places. Ce test compare les distributions
  locales. Le transport interinstances reste une diffusion Pub/Sub.
- **Relais.** Coupure du proxy TCP local, retour de Valkey puis observation de
  la reprise en 358 ms et 493 ms sur deux exécutions locales. Le test vérifie la livraison après
  reprise et la réaction à une charge invalide. Un autre scénario force la
  saturation de la file. Le délai dépend de la détection et du délai aléatoire
  de reconnexion. La sonde de la connexion d’abonnement passe toutes les 10 s.
- **PostgreSQL.** Sur 5 001 zones synthétiques après adoption, le lanceur
  relève des médianes à chaud de 0,163 ms et 0,166 ms pour les politiques de
  présence à 1 h et 24 h, avec les deux index géographiques attendus.
  Ces mesures portent sur les requêtes du scénario de migration.
- **Travail supplémentaire.** Une relecture groupée des droits de photo
  uniquement si la page contient des clés candidates. Les opérations sur les
  conversations ajoutent des verrous de compte et de famille. La lecture
  d’horloge est incluse dans celle de la famille. Une publication légale
  est vérifiée par accord positif. Les invalidations écrivent une ligne
  par destinataire. Le worker renouvelle le bail au tiers de sa durée tant
  que le traitement est en cours. Les listes de blocages lisent au plus
  101 lignes et en exposent 100 au maximum.
- Aucun gain de débit, de mémoire, de latence mobile ou de coût CPU déduit
  de ces scénarios. La contention et le débit des workers en charge réelle,
  les transferts via le tunnel et la durée de migration sur une restauration
  représentative restent à mesurer avant généralisation.

## Résultats locaux du 16 décembre 2026

| Contrôle | Résultat et périmètre |
|---|---|
| Rust 1.88.0 | Format, vérifications avec et sans fonctionnalités par défaut, Clippy toutes cibles et toutes fonctionnalités avec avertissements bloquants réussis. |
| Tests par défaut | 381 réussis, aucun échec ou test ignoré. Comprend les 263 tests de bibliothèque, HTTP et inventaire ainsi que les 6 tests du codec. |
| PostgreSQL isolé | 114 réussis sur 26 cibles, aucun échec ou test ignoré. La cible média réserve un scénario distinct au stockage objet. Base fraîche, réexécution, historique refusé si altéré, reprise d’index, rollback, migration concurrente et vérifications des droits. |
| Adoption historique | Deux passages du migrateur, conservation des données témoins, puis fixture outbox réussie. Cette fixture fait aussi partie des 114 tests. |
| Images Docker | Constructions locales API, vérificateur de stores et PostgreSQL réussies. L’image API finale `6635bbecd654` a validé la séparation des rôles sur installation neuve, réexécution et remise à zéro de la seule fixture jetable. |
| Services locaux | 4 tests Valkey et 1 test RustFS réussis. Envoi, lecture signée, politique de cache, suppression répétée. Compose dev et production avec supervision validés sur un environnement jetable. |
| Supervision | 4 configurations Prometheus valides, 28 règles, tests des alertes réussis. |
| Vérificateur d’achats | 6 tests npm réussis sur copie temporaire, sans achat réel. |
| Fichiers | Syntaxe Bash des lanceurs modifiés, YAML du workflow, diff, liens locaux modifiés et JSON contrôlés. Les deux collections Postman ont chacune 62 variables distinctes et toutes les références sont résolues. |
| Secrets | Vérification des noms de fichiers sensibles suivis et des en-têtes de clés privées. Ce contrôle ne garantit pas la détection de toutes les formes de secrets. |

Les tests de conversation mettent en attente un appel pendant une révocation,
un ban et une suppression logique. Ils vérifient aussi le refus d’une famille
étrangère ou d’un jeton expiré. Les tests de photo soumettent à la seconde
lecture une page obtenue avant modération, puis une ancienne clé après remplacement.
Deux dépôts de profils utilisant des pools distincts soumettent le même accord
et vérifient le maintien d’une preuve unique. Une édition incompatible annule
également la publication provisoire créée au début du lot. Le test outbox
reproduit la reprise d’une invalidation après expiration du bail et vérifie
que le premier worker ne peut plus la renouveler, la valider ou la replanifier.
La remise en double conserve le même identifiant et aucun contenu privé.
Les scénarios de panne PostgreSQL et Valkey sont isolés les uns des autres.

## Reproduire les validations

Exécuter depuis la racine sur un poste de test, sans secrets de production.
Voir [les prérequis](../../tests/README.md) et le [workflow](../../.github/workflows/backend.yml).
Les commandes Docker demandent l’accès au démon local. Les services de
test utilisent des ports aléatoires sur la boucle locale et des identifiants
temporaires. Pour le vérificateur des stores, utiliser une copie de travail
jetable afin de ne pas remplacer une installation existante.

```bash
rustc --version
cargo --version
pnpm --dir tools/photo-codec install --frozen-lockfile
npm --prefix services/store-verifier ci --ignore-scripts --offline
npm --prefix services/store-verifier test
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --lib --test http_contract --test route_inventory
cargo test --locked --test photo_codec
cargo test --locked --all-targets
cargo build --locked --bin db-migrate
HISTAE_ROLE_NATIVE_MIGRATOR=target/debug/db-migrate bash scripts/verify-postgres-roles.sh
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate --verify-discovery-location-upgrade --test outbox_postgres
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate
bash scripts/verify-local-services.sh
git diff --check
```

Pour la dernière construction de l’image, le contexte ne contenait que les
entrées attendues par le Dockerfile. Le contrôle des rôles a utilisé le SHA
de l’image locale. Commandes pour le reproduire sans nommer ni publier l’image.

```bash
set -o pipefail
image=$(tar -cf - Dockerfile Cargo.toml Cargo.lock LICENSE.md THIRD_PARTY_NOTICES.md \
  THIRD_PARTY_LICENSES.json src db tools/photo-codec/package.json \
  tools/photo-codec/pnpm-lock.yaml tools/photo-codec/processor.cjs \
  tools/photo-codec/LICENSE.md tools/photo-codec-runner.cjs \
  tools/photo-codec-server.cjs | docker build --quiet -) &&
  HISTAE_API_IMAGE="$image" bash scripts/verify-postgres-roles.sh
```

Le test des services lance les cibles `redis_integration` avec la fonctionnalité
`redis-integration` et le scénario S3 de `media_integration`. La CI construit
les images requises. Sur un poste sans cache npm, enlever `--offline` pour
l’installation verrouillée. Les tests qui écoutent sur la boucle locale
ont nécessité l’autorisation d’ouvrir des sockets de test.

L’exécution monolithique `cargo test --locked --all-targets --all-features`
n’a pas été lancée. Le dépôt ne fournit pas de contexte de connexion unique
qui convienne à la fois aux tests du rôle applicatif, aux fixtures qui créent
leur propre base, à la synchronisation des numéros, à Valkey et au stockage
S3. Utiliser les lanceurs isolés ci-dessus. Ne jamais donner au rôle applicatif
les privilèges de création de base pour simplifier cette commande.

Un premier passage sur PostgreSQL a détecté une signature de fonction
différente entre le migrateur et la cible média compilée pendant les
modifications. Conserver les mêmes sources et le même manifeste entre la
construction du migrateur et les tests. Le message `migration_history_mismatch`
dans la fixture outbox est déclenché volontairement par une empreinte modifiée.

Les tests npm utilisent des serveurs simulés. L’installation hors ligne a
signalé deux dépendances dépréciées, `node-domexception` et `jsrsasign`.
Elle ne constitue pas un audit des avis publiés. Les contrôles npm et pnpm
en ligne restent à exécuter dans la CI. `cargo-audit` était absent du poste.
