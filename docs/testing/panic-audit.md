# Audit des sources de panic du backend

> **Bilan historique.** Les constats, commandes et résultats ci-dessous concernent cette campagne.
> Pour une livraison actuelle, consulter les [procédures en vigueur](../README.md),
> les [tests](../../tests/README.md) et les [contrôles de déploiement](../deployment/integration.md).

L’audit compare `eb0fb14` à `933bb18`. Il couvre la bibliothèque Rust, ses huit binaires et leurs tests avec Rust 1.88.0 et Clippy 0.1.88. Les décomptes de l’audit portent sur les 289 fichiers Rust sous `src` et les 61 sous `tests` de la version corrigée. Les vérifications du refactoring ultérieur sont présentées séparément.

## Résultat et méthode de comptage

**267 lignes candidates dans 91 fichiers de production ont été traitées.** Ce décompte inclut les faux positifs que le typage ou une vérification rend désormais explicites. Une ligne avec plusieurs expressions compte une fois. Le tableau des fichiers donne les numéros dans la révision initiale pour reproduire ce décompte. Les numéros du registre des préconditions correspondent au code corrigé.

- Clippy sur la bibliothèque et les binaires avec toutes les fonctionnalités a émis initialement 178 diagnostics sur 162 lignes. On relève 112 diagnostics arithmétiques, 36 indexations, 14 découpages, 8 avertissements spécifiques aux chaînes UTF-8, 7 `unreachable!` et une division entière. La division par trois du bail était déjà à dénominateur constant.
- Un parcours syntaxique ponctuel avec `syn` a complété Clippy. Il a relevé 114 expressions d’indexation ou découpage explicites en production, dont des indices constants de tableaux et des lectures JSON déjà sans danger. Il a aussi permis de contrôler les appels de bibliothèques et les fonctions englobantes. Un second comptage des jetons Rust couvre les assertions imbriquées dans les macros. Les tests intégrés et les modules réservés aux tests ont été distingués des fonctionnalités activables en production.
- Le total est l’union des lignes signalées par Clippy, des indexations, des six conversions `Nonce::from_slice`, du `debug_assert!` OTP, des 30 utilisations des constructeurs UUID non faillibles, des 17 sites de démarrage et d’E/S de console, et de cinq appels avec préconditions vérifiées ou remplacés. Ces derniers sont les deux intervalles SSE, la liste CORS, le client HTTP de notifications et le lot SQL des réponses. Par catégorie, 111 lignes de calcul, 106 d’accès, 30 UUID, 17 de console et démarrage, 8 macros et 5 appels de bibliothèque se recoupent sur dix lignes. Le total exclut les constantes HTTP validées à la compilation et les commentaires de justification.
- Après correction, aucun des 178 diagnostics ciblés ne subsiste. Le parcours des expressions de production ne retrouve aucune indexation directe ni macro explicite de panic. Les appels indirects encadrés figurent plus bas. Les décomptes syntaxiques ne couvrent pas les expansions complètes des macros externes ni le code des dépendances.
- Aucun `unsafe`, accès `*_unchecked`, `resume_unwind`, emprunt dynamique de `RefCell`, `process::abort` ou `process::exit` trouvé dans le code de production. Les appels `JoinHandle::abort` annulent uniquement une tâche. Les binaires renvoient un `ExitCode`. Aucun recours à `catch_unwind` en production.

## Traitement des erreurs

| Domaine | Choix et résultat |
|---|---|
| HTTP, profils, catalogue et modération | Validation canonique des UUID, accès optionnels et tailles de page contrôlées avant le calcul du prochain curseur. Les échecs de validation conservent leurs erreurs métier. Les expressions régulières de modération sont compilées de façon faillible avant le service HTTP. Une erreur empêche la mise en service. |
| Authentification et OTP | Les données WebAuthn et les clés hexadécimales tronquées sont refusées. Les tailles des nonces sont garanties par les types. Un état OTP incohérent échoue avant écriture. Une erreur technique de hachage interrompt l’import de la liste de numéros. |
| Identifiants | `getrandom` déjà présent, puis construction par `uuid::Builder`. Aucune valeur de secours pour les identifiants. Les UUID v7 conservent l’ordre par processus avec verrou court, 42 bits de compteur et 32 bits aléatoires renouvelés. Échec sur horloge hors plage, compteur épuisé ou verrou empoisonné. L’ordre ne s’étend pas à plusieurs instances. |
| PostgreSQL et outbox | Propagation des erreurs au sein des transactions. Les agrégats négatifs, débordements et statuts de file inconnus échouent. Une erreur de suivi de maintenance est journalisée et laisse s’exécuter le travail, dont le résultat reste celui renvoyé. |
| Dates et quotas | Durées et échéances contrôlées, sans débordement circulaire. Un solde dépensable reste au minimum à zéro si les anciennes réservations excèdent le quota actuel. Une donnée négative est rejetée. Les compteurs de télémétrie saturent pour rester monotones. |
| Temps réel, fichiers et services externes | Vérification de la période SSE, expiration hors plage ramenée à une fermeture immédiate, absence de gigue si la fenêtre est vide. En cas de panne d’aléa pour la gigue uniquement, avertissement et maintien du délai de reconnexion. Rejet des boîtes HEIF incomplètes, expiration d’export vérifiée avant enregistrement du succès et construction faillible du client push. |
| Démarrage | `TOKIO_WORKER_THREADS` est facultatif. Une valeur explicite doit être comprise entre 1 et 256, borne choisie d’après les budgets de processus Compose. Sans variable, Tokio conserve son choix automatique. Les arguments non UTF-8 et les erreurs d’écriture sur la sortie standard donnent un échec. Un diagnostic de dernier recours sur stderr fermé ne remplace jamais le code d’échec. |

## Prévention

`Cargo.toml` interdit le code non sûr sur les cibles du paquet. `src/lib.rs` active les interdictions Clippy sous `cfg_attr(not(test), deny(...))`. La CI applique en plus la même politique à tous les binaires et conserve le contrôle général de toutes les cibles avec les avertissements en erreur.

Les règles de production sont `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::unreachable`, `clippy::todo`, `clippy::unimplemented`, `clippy::indexing_slicing`, `clippy::arithmetic_side_effects`, `clippy::string_slice`, `clippy::panic_in_result_fn`, `clippy::unwrap_in_result`, `clippy::integer_division`, `clippy::panicking_unwrap`, `clippy::fallible_impl_from`, `clippy::exit`, `clippy::print_stdout`, `clippy::print_stderr`.

Le fichier `.github/production/clippy.toml` est chargé uniquement par la commande de production de `.github/workflows/backend.yml`. Il interdit les six formes d’assertions ordinaires et de débogage, les arguments et variables d’environnement lus directement comme UTF-8, les emprunts dynamiques non faillibles, les arrêts brutaux et les constructeurs UUID et HTTP identifiés. Un programme témoin hors paquet a bien été refusé pour `assert!`, `debug_assert_eq!`, `env::args` et `env::vars`. Les tests gardent leurs assertions et restent soumis à Clippy standard avec les avertissements en erreur.

## Tests uniquement

Ces occurrences appartiennent aux cibles de test ou à leurs modules conditionnels. Les assertions portent sur des résultats attendus, les paniques explicites signalent un chemin inattendu ou exercent la supervision. Les chiffres comptent les occurrences dans le code source, indépendamment du nombre de tests exécutés.

| Expression | Avant | Après |
|---|---:|---:|
| `assert!` | 1014 | 1027 |
| `assert_eq!` | 1979 | 1999 |
| `assert_ne!` | 25 | 25 |
| `debug_assert!` | 1 | 1 |
| `expect` | 776 | 816 |
| `expect_err` | 29 | 29 |
| `panic!` | 52 | 52 |
| `unreachable!` | 160 | 160 |
| `unwrap` | 210 | 217 |
| `unwrap_err` | 26 | 26 |
| **Total des formes explicites** | **4272** | **4352** |

Quatre appels à `catch_unwind` et quatre à `resume_unwind` sont réservés aux tests PostgreSQL. Dans `tests/outbox_postgres.rs` et `tests/sms_safety_postgres.rs`, ils permettent de fermer les connexions et de nettoyer la base temporaire avant de propager l’échec initial. Ils sont comptés séparément des assertions.

Les indexations syntaxiques de tests sont comptées à part, 1 186 avant et 1 187 après. Elles incluent également les lectures de `serde_json::Value` et les tranches dont les limites sont connues. Aucune suppression de test pour contourner une vérification.

Les nouveaux scénarios vérifient les données WebAuthn/CBOR tronquées, les clés non ASCII, les signatures de fichiers HEIF incomplètes, les durées extrêmes, les crédits et compteurs invalides, une date hors limite, le modulo sans fenêtre, les minuteries SSE invalides, les UUID v7, la configuration CORS, les arguments système et le démarrage. Les suites existantes exercent notamment les pannes de livraison, de session, d’accès aux données, de transport HTTP et de reprise des tâches.

## Vérifications de l’audit initial

| Vérification locale | Résultat |
|---|---|
| `cargo fmt --all -- --check` et `git diff --check` | Réussis |
| `cargo check --locked --workspace --all-targets` | Réussi par défaut, avec `--all-features` et avec `--no-default-features` |
| `cargo clippy --locked --workspace --all-targets -- -D warnings` | Réussi par défaut et avec `--all-features` |
| Clippy de production sur `--lib --bins`, options de la CI | Réussi avec toutes les fonctionnalités et sans les fonctionnalités par défaut |
| `cargo test --locked --workspace` | 406 réussis, aucun échec ni test ignoré |
| `cargo test --locked --workspace --lib --bins --all-features` | 266 réussis |
| `cargo test --locked --workspace --lib --bins --no-default-features` | 231 réussis |
| `bash scripts/verify-local-services.sh` | Quatre tests Valkey et un test RustFS réussis, configurations Compose et règles Prometheus validées |
| `python3 scripts/verify-continuation-postgres.py` | 119 tests réussis en une seule exécution sur PostgreSQL et PostGIS isolés |

Les suites par configuration se recouvrent. Leurs totaux ne s’additionnent pas. Les tests de données utilisent des rôles et services différents. Ils ont été lancés séparément par les scripts du dépôt pour éviter tout accès à une instance existante. Les six tests HTTP initialement bloqués par le bac à sable ont réussi avec les écouteurs locaux autorisés.

La vérification PostgreSQL a utilisé `--native-migrator target/debug/db-migrate --native-maintenance target/debug/maintenance --verify-discovery-location-upgrade`. La double exécution des migrations, la conservation de la localisation, la séparation des rôles et la maintenance ont réussi. Lors de la première exécution, le scénario de publication juridique de `outbox_postgres` a reçu un HTTP 401 après un saut d’environ quatre heures dans les horodatages, au-delà de la durée maximale de la session de test. L’expiration est une hypothèse cohérente avec les horodatages. Les quatre suites `outbox_postgres`, `postgres_compatibility`, `sms_safety_postgres` et `media_integration` ont réussi sur une base neuve. La relance intégrale a ensuite validé les 26 suites dans leur ordre initial. Aucun délai ni contrôle d’authentification n’a été assoupli. Le test S3 filtré par le script PostgreSQL a été exécuté séparément sur RustFS.

## Vérifications après refactoring

Le module `src/shared/cursor.rs` conserve le format JSON encodé en base64url sans remplissage. Les limites de longueur et les erreurs HTTP restent gérées par chaque domaine.

| Curseurs | UUID | Champs JSON supplémentaires | Décimales des secondes en UTC |
|---|---|---|---|
| Administration, photos, matchs, modération et signalements | Avec tirets, versions 1 à 8, variante RFC 4122 | Acceptés | 3 à 6 |
| Événements administrateur, sessions mobiles et droits RGPD | Formats reconnus par `Uuid::parse_str`, versions 1 à 8, variante RFC 4122 | Refusés | 3 à 6 |
| Événements en échec de l’outbox | Avec tirets, toutes versions | Acceptés | 3 ou 6 |

Une comparaison ponctuelle hors dépôt avec `eb0fb14` a donné les mêmes résultats sur 3 966 entrées pour chacun des neuf décodeurs, 65 536 séquences Unicode pour le calcul des longueurs, 639 entrées de clé de téléphone et 3 200 décisions de modération. Les 170 opérations OpenAPI sont restées identiques.

La comparaison de 2 048 représentations d’UUID et de 61 440 jetons de renouvellement synthétiques a confirmé les mêmes décisions de validation. Pour les 32 jetons acceptés, l’identifiant et les octets transmis à la fonction de hachage étaient identiques. Ce contrôle différentiel porte sur l’analyse du jeton. Les tests Rust du dépôt vérifient le hachage.

Les tests permanents couvrent notamment les limites de page, les champs en double, la précision des dates, les formes d’UUID, les séparateurs dans les jetons de renouvellement, le seuil de répétition des mots et la conservation des motifs suivants. Ils vérifient aussi les compteurs des files et le traitement complet d’un lot lorsqu’une reprogrammation échoue.

| Contrôle après refactoring | Résultat |
|---|---|
| Formatage, compilation dans les trois configurations et Clippy, y compris les règles de production | Réussis sans avertissement |
| `cargo test --locked --workspace` | 412 réussis, aucun échec ni test ignoré |
| Bibliothèque et binaires avec `--all-features` puis `--no-default-features` | 272 et 237 réussis, avec recouvrement des suites |
| PostgreSQL et PostGIS temporaires, mêmes options que l’audit | 119 réussis sur 26 suites, double migration et maintenance validées |
| Services locaux | 4 tests Valkey et 1 test RustFS réussis, Compose et Prometheus validés |
| Contrat OpenAPI comparé à `eb0fb14` | 170 opérations typées, 10 tests réussis |

## Préconditions et risques résiduels

Il ne reste aucune exception explicite aux interdictions Clippy en production. Les appels suivants ont une précondition de bibliothèque ou dépendent du système. La colonne de droite donne le déclencheur et la raison pour laquelle l’appel reste nécessaire. Les lignes sont celles de la version corrigée.

| Fichier et ligne | Fonction | Condition et justification |
|---|---|---|
| `src/advertising/ssv.rs:220, 221, 222` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/app/lifecycle.rs:49` | `spawn` | Tokio exige un runtime actif pour la supervision et l’arrêt coordonné. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/app/runtime.rs:45` | `run_binary` | Un runtime imbriqué ferait échouer le démarrage. Le point d’entrée est synchrone, unique par processus et vérifie Handle::try_current avant de bloquer. |
| `src/app/runtime.rs:31` | `runtime` | Création des threads système. Le constructeur renvoie ses erreurs de pilote, mais une pénurie de threads peut interrompre Tokio dans son pool interne. Aucun constructeur de thread interne injectable. |
| `src/app/runtime.rs:24` | `runtime` | Zéro serait refusé par Tokio. NonZeroUsize et le plafond de 256 sont contrôlés avant la configuration du runtime. |
| `src/catalog/pg.rs:451` | `insert_answers` | SQLx exige un lot non vide et un nombre de paramètres représentable. Le dépôt traite le lot vide en amont et limite les lignes à 8 191 avec huit paramètres par ligne pour conserver l’insertion en lot. |
| `src/http/body.rs:28, 29` | `default` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/http/callbacks.rs:47, 48, 49` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/http/lifecycle.rs:58` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/http/router.rs:155` | `build_router` | La liste de tower-http rejette le joker. HttpState vérifie les origines avant la construction, sans ouvrir l’accès à tous les domaines. |
| `src/identity/admin/webauthn.rs:243` | `start_authentication` | Si l’initialisation de l’aléa système échoue, rand peut paniquer dans webauthn-rs-core. Cette bibliothèque lie le challenge à son état opaque et ne propose pas d’injection d’un générateur faillible. Les erreurs exposées par la bibliothèque sont propagées. |
| `src/identity/admin/webauthn.rs:226` | `start_registration` | Si l’initialisation de l’aléa système échoue, rand peut paniquer dans webauthn-rs-core. Cette bibliothèque lie le challenge à son état opaque et ne propose pas d’injection d’un générateur faillible. Les erreurs exposées par la bibliothèque sont propagées. |
| `src/infra/postgres.rs` | `connect_pool` | SQLx 0.9.1 vérifie la plage des types `time::Date` et `time::OffsetDateTime` pendant le décodage binaire. Les horodatages infinis produisent une erreur de décodage. Le test `tests/postgres_compatibility.rs` couvre les deux sentinelles et l’année 10000. Les imports externes doivent utiliser des dates finies. |
| `src/infra/postgres_locks.rs:287` | `start` | Tokio exige un runtime actif pour la propriété du verrou PostgreSQL. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/infra/postgres_locks.rs:285` | `start` | Une capacité nulle ou excessive serait refusée. La file bornée utilise une taille fixe de 1 pour libérer le verrou. |
| `src/infra/redis.rs:196` | `subscribe` | Tokio exige un runtime actif pour la lecture de la souscription Valkey. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/infra/redis.rs:201` | `subscribe` | Une période nulle ou un pilote absent ferait échouer Tokio. Période fixe de dix secondes pour la sonde Valkey. Le service active le pilote temporel. |
| `src/localization/http.rs:123` | `response_language` | Des octets invalides feraient échouer le constructeur. Le type Language ne produit que les codes ASCII fr, en, es et it. Aucun en-tête brut ne parvient au constructeur. |
| `src/media/codec.rs:151, 152` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/media/http.rs:35` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/media/http.rs:131` | `upload` | Tokio exige un runtime actif pour la finalisation après déconnexion. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/notifications/sse.rs:410` | `acquire` | Une capacité nulle ou excessive serait refusée. La file bornée utilise une taille fixe de 128 pour isoler les abonnés lents. |
| `src/notifications/sse.rs:579, 582` | `event_stream` | Une période nulle ou un pilote absent ferait échouer Tokio. Période positive et échéance représentable contrôlées avant les deux minuteries du flux. Le service active le pilote temporel. |
| `src/notifications/sse.rs:651, 652` | `mobile_event` | Axum interdit les retours à la ligne et le caractère nul dans les identifiants. UUID locaux ou prévalidés par parse_event et nom issu de MobileEventType. Le constructeur SSE n’a pas de variante faillible. |
| `src/notifications/sse.rs:636` | `server_event` | Axum interdit les retours à la ligne et le caractère nul dans les identifiants. Les noms sont les littéraux connected et heartbeat. Le constructeur SSE n’a pas de variante faillible. |
| `src/notifications/sse.rs:251` | `start` | Tokio exige un runtime actif pour le relais asynchrone. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/notifications/sse.rs:233` | `start` | Tokio refuse une capacité supérieure à MAX_PERMITS. Les limites sont des constantes internes. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/notifications/sse.rs:229` | `start` | Une capacité nulle ou excessive serait refusée. La file bornée utilise une taille fixe de 128 pour isoler les abonnés lents. |
| `src/notifications/sse.rs:239` | `start` | Une capacité nulle ou excessive serait refusée. La file bornée utilise une taille fixe de 256 pour le relais Valkey. |
| `src/notifications/sse.rs:169` | `supervise` | Une capacité nulle ou excessive serait refusée. La file bornée utilise une taille fixe de 256 pour le relais Valkey. |
| `src/operations/metrics_server.rs:54` | `start` | Tokio exige un runtime actif pour le serveur de métriques. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/privacy/export/service.rs:433` | `new` | Tokio exige un runtime actif pour le délai maximal du téléchargement. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |
| `src/privacy/export/service.rs:243` | `new` | Tokio refuse une capacité supérieure à MAX_PERMITS. La valeur est typée u8. Le sémaphore borne le travail concurrent et son constructeur ne propose pas de Result. |
| `src/privacy/export/service.rs:285` | `prepare_bounded` | Tokio exige un runtime actif pour les E/S bloquantes du spool. Appel effectué dans le service initialisé. Aucun lancement depuis le constructeur synchrone du processus. |

Les autres noms et valeurs HTTP statiques sont validés à la compilation. Les tailles de tableaux, les intervalles constants de type `time::SignedDuration`, les tailles non nulles des blocs et les noms de routes fixes sont bornés par le code. Les tests de construction du routeur et des contrats couvrent les combinaisons actuelles. Les macros JSON écrivent des objets à clés textuelles, des types sérialisables du projet et des valeurs JSON. Toute nouvelle implémentation personnalisée de sérialisation doit faire l’objet d’une revue.

Le registre vise le code applicatif et les frontières de bibliothèques identifiées. Il ne prouve aucune propriété générale sur les dépendances, les allocations, les horloges système hors plage, l’épuisement de pile ou les défaillances de l’OS. La panne de la source d’aléa et le refus de créer un thread par le système n’ont pas été simulés. Les tests utilisent des services isolés et des doublures, aucun accès aux services de production.

## Fichiers et fonctions

La dernière colonne donne les lignes candidates dans `eb0fb14`. Un tiret indique un changement de propagation, une protection supplémentaire, un commentaire ou un test. Les noms couvrent les fonctions dont le corps ou la signature a changé, y compris les fonctions supprimées et les méthodes de même nom regroupées dans un fichier. Les réglages hors Rust concernent aussi `Cargo.toml`, `.github/production/clippy.toml` et `.github/workflows/backend.yml`.

| Fichier | Fonctions concernées | Lignes initiales |
|---|---|---|
| `src/administration/http.rs` | `canonical_uuid` | 631 |
| `src/administration/metrics/pg.rs` | `metrics_impl` | 38 |
| `src/administration/pg.rs` | `lock_accounts` | 495 |
| `src/administration/photos/service.rs` | `canonical_uuid`, `list`, `reconcile` | 40, 43, 52, 79, 80, 161 |
| `src/administration/service.rs` | `matches`, `messages`, `users` | 99, 103, 284, 292, 329, 337 |
| `src/advertising/pg.rs` | `complete_on`, `create_on`, `earned_in_current_week` | 302, 308, 311 |
| `src/advertising/ssv.rs` | `fetch_keys`, `new` | 305 |
| `src/app/api/resources.rs` | `connect` | — |
| `src/app/lifecycle.rs` | `spawn` | — |
| `src/app/mod.rs` | Export des points d’entrée | — |
| `src/app/outbox.rs` | `run` | — |
| `src/app/phone_blocklist.rs` | `synchronize` | 33 |
| `src/app/runtime.rs` | `diagnostic`, `run_binary`, `runtime` | — |
| `src/billing/stores/administration/domain.rs` | `valid` | 45 |
| `src/billing/stores/administration/pg.rs` | `import_report` | 220 |
| `src/billing/stores/gateway.rs` | `call` | 96 |
| `src/billing/stores/pg.rs` | `enqueue`, `purchase_account` | 154, 368 |
| `src/bin/admin_bootstrap.rs` | `main`, `run`, `start` | 22, 38, 40 |
| `src/bin/api.rs` | `main`, `start` | 1 |
| `src/bin/contract_compare.rs` | `execute`, `main`, `start` | 7, 13, 20, 49 |
| `src/bin/db_migrate.rs` | `main`, `start` | 7, 19, 30, 36 |
| `src/bin/maintenance.rs` | `main`, `start` | 1 |
| `src/bin/outbox.rs` | `main`, `start` | 1 |
| `src/bin/phone_blocklist_sync.rs` | `main`, `start` | 6, 13 |
| `src/bin/storage_init.rs` | `main`, `start` | 12 |
| `src/casework.rs` | `my_reports`, `paginated`, `support_list`, `thread` | 264, 265, 266, 603 |
| `src/catalog/http.rs` | `catalog_error` | — |
| `src/catalog/pg.rs` | `insert_answers` | 440, 443, 444 |
| `src/catalog/service.rs` | `create_translated_question`, `create_translated_trait`, `prepare_answers` | 117, 227 |
| `src/config/play_review.rs` | `load` | 21 |
| `src/config/runtime.rs` | `workloads` | 320 |
| `src/config/validation.rs` | `duration`, `oversized_duration_is_a_configuration_error`, `phone_key_bytes` | 91 |
| `src/contract.rs` | `is_canonical_uuid_v4`, `validate_response` | 477, 483, 644, 645, 646 |
| `src/discovery/cursor.rs` | `decode`, `encode` | 56, 57, 58, 64, 92, 98, 100, 109, 113, 115 |
| `src/discovery/domain.rs` | `from_observation`, `location_boundaries_and_consent_are_checked_independently`, `preserves_required_action_order_and_profile_sex_exclusivity`, `ready_row`, `unrepresentable_location_deadline_is_not_a_valid_location` | 147, 149 |
| `src/discovery/http.rs` | `canonical_uuid` | 306 |
| `src/discovery/pg.rs` | `record_decision`, `status`, `swipe_on` | 278, 291, 339, 343, 369 |
| `src/discovery/service.rs` | `feed` | 144, 145, 146 |
| `src/http/body.rs` | `default` | — |
| `src/http/callbacks.rs` | `new` | — |
| `src/http/lifecycle.rs` | `accepts_only_rfc4122_uuid_v4_request_ids`, `apply_security_headers`, `forwarded_addresses`, `middleware`, `new`, `request_id` | 290, 476 |
| `src/http/rate_limit.rs` | `memory_increment`, `storage_key` | 124, 140, 147, 152 |
| `src/http/router.rs` | `build_router`, `normalize_cors_response`, `with_observer` | 150 |
| `src/identity/admin/http.rs` | `monitoring` | — |
| `src/identity/admin/service.rs` | `auth_events`, `issue_bootstrap` | 489, 519 |
| `src/identity/admin/webauthn.rs` | `authentication_backup_eligible`, `registration_aaguid`, `short_authenticator_data_and_malformed_cbor_are_invalid_payloads` | 534, 538, 554 |
| `src/identity/mobile/account.rs` | `verify` | 249 |
| `src/identity/mobile/http.rs` | `refresh`, `send_otp`, `sweego_webhook` | — |
| `src/identity/mobile/otp/pg.rs` | `mark_outcome_impl` | 138 |
| `src/identity/mobile/otp/requests/pg.rs` | `enqueue_locked`, `seconds_until` | 160, 212 |
| `src/identity/mobile/otp/service.rs` | `normalize_phone`, `random_uuid_v4`, `send_in` | 262, 263 |
| `src/identity/mobile/pg.rs` | `insert_session`, `random_uuid_v4` | 627 |
| `src/identity/mobile/phone_blocklist/domain.rs` | `new` | 112 |
| `src/identity/mobile/phone_blocklist/pg.rs` | `resolve_target` | 233 |
| `src/identity/mobile/phone_blocklist/pg_import.rs` | `import` | 29 |
| `src/identity/mobile/phone_blocklist/sync.rs` | `parse` | 49, 73, 75, 88 |
| `src/identity/mobile/play_review.rs` | `authorize` | 66 |
| `src/identity/mobile/service.rs` | `list_sessions` | 223 |
| `src/identity/mobile/sweego.rs` | `verify_signature` | 512 |
| `src/identity/mobile/tokens.rs` | `new_refresh_token`, `parse_refresh_token`, `random_uuid_v4` | 126 |
| `src/identity/web/http.rs` | `no_store` | — |
| `src/identity/web/pg.rs` | `challenge` | 69 |
| `src/infra/crypto.rs` | `decrypt_phone`, `encrypt_phone_with_nonce`, `hex_lower`, `open_secret`, `parse_phone_key_bytes`, `seal_secret` | 56, 58, 79, 102, 124, 126, 138, 139, 152 |
| `src/infra/postgres.rs` | `safe_code` | — |
| `src/infra/postgres_locks.rs` | `start` | — |
| `src/infra/redis.rs` | `subscribe` | — |
| `src/infra/tls.rs` | `read_certificate_bundle` | 10 |
| `src/lib.rs` | Attributs de la bibliothèque | — |
| `src/localization/http.rs` | `response_language` | — |
| `src/matches/domain.rs` | `is_archived_at`, `start_of_utc_week`, `week_starts_on_monday_in_utc` | 83, 356 |
| `src/matches/http.rs` | `canonical_uuid`, `id` | 161, 504 |
| `src/matches/pg/access.rs` | `lock_available_match` | 87 |
| `src/matches/pg/continuation.rs` | `notify_waiting`, `record` | 280 |
| `src/matches/pg/credits.rs` | `credit_balances_reject_corrupt_rows_and_never_wrap`, `debit`, `grant_advertising_credit`, `quota_on`, `remaining_credits`, `reserve` | 66, 72, 82, 83 |
| `src/matches/service.rs` | `canonical_uuid`, `list`, `messages`, `normalize_idempotency_key`, `send_message` | 182, 186, 197, 322, 332, 361, 452, 523 |
| `src/media/codec.rs` | `detect_format`, `extension`, `is_heif`, `new`, `run_remote`, `truncated_heif_boxes_and_invalid_lengths_are_rejected` | 304, 376, 404, 411, 414, 420 |
| `src/media/http.rs` | `new` | — |
| `src/media/s3.rs` | `hex`, `send_inner` | 123, 332 |
| `src/media/service.rs` | `upload_while_active`, `valid_profile_photo_key` | 126, 129, 359 |
| `src/moderation/service.rs` | `canonical_uuid`, `list` | 87, 96, 212 |
| `src/moderation/text.rs` | `analyze`, `approves_text_without_a_rule_match`, `checks_all_languages_without_trusting_a_declared_locale`, `contains_personal_contact`, `detects_the_javascript_eight_character_spam_run_without_regex_backreferences`, `has_repeated_character_run`, `javascript_regex`, `looks_like_spam`, `matches_javascript_unicode_boundaries_digits_whitespace_and_dot`, `preserves_reason_order_and_nfkd_matching`, `validate_rules` | 12, 24, 74, 181, 198 |
| `src/notifications/domain.rs` | `retention_seconds` | 290 |
| `src/notifications/enqueue.rs` | `prepare_notification` | 55 |
| `src/notifications/pg.rs` | `register_device_once` | 134 |
| `src/notifications/preferences/http.rs` | `is_valid` | 69 |
| `src/notifications/push.rs` | `google_access_token`, `new`, `send_inner` | 90, 215, 216, 264 |
| `src/notifications/sse.rs` | `acquire`, `drop`, `emit`, `event_stream`, `events`, `expiry_closes_a_stream_even_during_a_stalled_session_check`, `invalid_timer_period_is_a_controlled_error`, `jitter_never_divides_by_an_empty_window`, `mobile_event`, `reconnect_jitter`, `revocation_wins_when_a_heartbeat_is_also_ready`, `server_event`, `shutdown_closes_streams_even_during_a_stalled_session_check`, `slow_consumers_are_disconnected_when_the_bounded_buffer_lags`, `start`, `stream_closes_at_access_token_expiry`, `supervise`, `unrepresentable_expiry_closes_without_panicking` | 148, 149, 172, 304, 396, 422, 542, 545 |
| `src/operations/logging.rs` | `code_pattern`, `event_pattern`, `format_error_event`, `format_log_event`, `normalized_error_code`, `string_value_pattern`, `valid_code`, `valid_event`, `valid_string` | 111, 156, 162, 170 |
| `src/operations/maintenance.rs` | `track` | 236 |
| `src/operations/metrics.rs` | `bucket`, `record_bucket`, `record_dependency_with_error`, `record_http` | 140, 141, 163, 237 |
| `src/operations/metrics_server.rs` | `handler`, `plain`, `start` | — |
| `src/operations/prometheus.rs` | `histogram`, `render_persistent` | 494, 596 |
| `src/operations/status.rs` | `accumulate_queue`, `invalid_queue_rows_and_overflow_are_not_reported_as_success`, `percentile_upper_bound`, `snapshot`, `snapshot_impl` | 175, 177, 178, 182, 183, 184, 185, 186, 187, 304, 313, 314, 315, 316, 401, 405, 409 |
| `src/outbox/admin/service.rs` | `valid_cursor_timestamp` | 198 |
| `src/outbox/pg.rs` | `enqueue`, `requeue` | 34, 58 |
| `src/outbox/worker.rs` | `new`, `poll_once`, `process_event`, `purge_resolved`, `run_once`, `worker` | 183, 239, 240, 241, 242, 285, 330, 379, 415 |
| `src/privacy/erasure/pg.rs` | `enqueue_account_erasure` | 338 |
| `src/privacy/erasure/service.rs` | `issue`, `parse_deletion_token` | 117, 181 |
| `src/privacy/export/http.rs` | `download` | — |
| `src/privacy/export/service.rs` | `an_unpolled_download_releases_its_slot_at_the_deadline`, `create_private_directory`, `dropping_an_export_closes_its_file_and_removes_its_private_directory`, `new`, `prepare_bounded`, `prepare_in_directory`, `write` | 176, 427, 512 |
| `src/privacy/http.rs` | `canonical_uuid` | 162 |
| `src/privacy/maintenance.rs` | `run_as_leader` | 229, 230, 231, 232, 233, 234, 235, 236, 237, 238, 239, 240, 241, 242, 243, 244, 245, 246, 247, 248, 249, 250, 251, 252, 253, 254, 255, 256, 257, 258, 259, 260, 261, 262 |
| `src/privacy/pg.rs` | `blocked_users` | 127 |
| `src/privacy/rights/http.rs` | `canonical_uuid` | 381 |
| `src/privacy/rights/service.rs` | `access_logs`, `paginate`, `requests_for_admin` | 268, 304, 321 |
| `src/profiles/http.rs` | `profile_error` | — |
| `src/profiles/identity.rs` | `is_adult` | 26 |
| `src/profiles/publication.rs` | `history_page` | 452 |
| `src/profiles/service.rs` | `biography` | — |
| `src/reports/http.rs` | `canonical_uuid` | 276 |
| `src/reports/service.rs` | `create`, `list` | 83, 117, 120 |
| `src/shared/id.rs` | `exhausted_sequence_never_wraps`, `next`, `v4`, `v7`, `v7_order_survives_rollback_and_variant_boundary` | — |
| `src/shared/mod.rs` | Module des identifiants | — |
| `src/shared/text.rs` | `validator_js_length` | 15 |
| `src/shared/validation.rs` | `decode_hex_key`, `key_decoding_rejects_malformed_and_non_ascii_input` | — |
| `tests/catalog_postgres.rs` | `catalogs_preserve_order_atomic_replacement_counts_and_cascades` | — |
| `tests/discovery_contract.rs` | `status` | — |
| `tests/http_contract.rs` | `cors_rejects_wildcards_before_constructing_the_router` | — |
| `tests/matches_postgres.rs` | `advertising_rewards_reset_old_balances_without_carrying_late_proofs`, `advertising_stock_expires_at_week_reset_and_free_redemptions_stop_at_five`, `confirming_a_free_reservation_after_reset_charges_its_original_week` | — |
| `tests/outbox_postgres.rs` | `assert_stream_recovery` | — |
| `tests/process_startup.rs` | `invalid_worker_configuration_exits_without_panicking`, `non_utf8_arguments_are_rejected_without_echoing_them` | — |
| `tests/profiles_postgres.rs` | `consent_withdrawal_serializes_with_sensitive_writes_and_erases_immediately` | — |
| `tests/profiles_postgres/identity.rs` | `concurrent_initial_profiles_choose_one_identity_without_partial_overwrites`, `first_sex_entry_is_atomic_and_withdrawal_never_unlocks_it`, `identity_is_fixed_after_creation_and_admin_corrections_are_audited_and_consent_bound` | — |
