# Consolidation finale Histae — 19 décembre 2026

Rapport des modifications réalisées et de la recette avant production. Les contrôles locaux utilisent des données synthétiques. Aucun déploiement, aucune migration de production et aucune commande Git n'ont été exécutés.

## 1. État de départ

Les dépôts sont voisins sous `Histae/`. Révisions présentes au début de l'intervention, lues dans les journaux locaux de HEAD. Les changements réalisés n'ont pas encore de SHA de livraison.

| Composant | Version et révision initiale |
| --- | --- |
| histae-api-rust | API 0.1.0, Rust 1.88, `0ba1b42ca8ff139f73e5eea0e049cd9482e0bed3` |
| histae-app | 1.0.21+21, Flutter 3.47.8, Dart 3.13, `cf0dabc74701195c76290cc89736f1f92a551a75` |
| histae-dashboard | 1.0.0, React / TypeScript, pnpm 12.11.2, `72e30345ce6b26f48eb02426d184f667a0f9ed3b` |
| histae-site | Next 16, pnpm 12.10.1, `89fdcb586ffa6084525bd145d77092443037c047` |

L'API disposait déjà des deux consentements obligatoires, des vérifications transactionnelles de session et de publication, des filtres d'éligibilité, de la neutralisation des données sensibles retirées et d'une correction administrative de l'identité. Le dashboard gérait déjà les générations de session, les brouillons et les contrôles passifs. Le contrat textuel HTTP et les collections Postman étaient comparés aux routes Rust. Les six documents du site étaient accessibles en quatre langues avec des URL génériques.

## 2. Bilan des constats

| Référence | Statut | Motif |
| --- | --- | --- |
| APP-01 | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | Quatre combinaisons facultatives testées sur Flutter. Intégration serveur à exécuter. |
| APP-02 | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | Verrou durable, révision, première saisie ciblée. Tests Flutter et SQL isolé réussis. |
| APP-03 | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | Bio indépendante. Tests Flutter réussis, Rust à valider. |
| APP-04 | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | Reprise après conflit et conservation de la session sur Flutter. |
| LEGAL-01 | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | 24 textes archivés, registre SQL et publication conditionnelle. Recette réelle et revue juridique requises. |
| HTTP 204 | CORRIGÉ ET VALIDÉ | Traitement client et tests spécifiques réussis. Le scénario réel PostgreSQL reste dans la recette ARCH-02. |
| DASH multi-onglets | CORRIGÉ ET VALIDÉ | Tests de reprise, échéance renouvelée, réponse tardive, verrouillage et masquage réussis. |
| ARCH-01 | PARTIELLEMENT CORRIGÉ | 166 opérations recensées et structurées. Certains champs dynamiques de l’export et la vérification exhaustive des clients restent à compléter. |
| ARCH-02 | PARTIELLEMENT CORRIGÉ | Scénarios HTTP/SQL ajoutés et fixtures communes. La pile complète n'a pas été exécutée localement. |
| CI/CD | CORRIGÉ MAIS VALIDATION INCOMPLÈTE | Workflows et recette épinglée ajoutés. GitHub Actions reste à exécuter. |

### APP-01 — consentements facultatifs

Flutter exigeait les quatre choix et un sexe dans le brouillon. L'étape de profil précédait la présentation des documents. Maintenant, l'inscription commence par les documents. CGU et avis de confidentialité sont requis. Données sensibles et localisation sont des choix indépendants et facultatifs. Le sexe et les préférences sont collectés après un choix positif pour les données sensibles. Le brouillon correspondant est purgé après un refus. Le téléphone puis la validation serveur finalisent la création.

Les règles existantes de l'API protègent encore les écritures et la découverte selon les consentements courants. Le compte, les paramètres, la confidentialité, l'assistance et l'effacement restent accessibles selon les autorisations ordinaires.

Fichiers Flutter dans `lib/features/registration/` (controller, draft, page, steps, repository), traductions `lib/core/l10n/`, `test/registration_test.dart` et `docs/product-flows.md`. Tests des quatre combinaisons facultatives, des choix obligatoires, de navigation et de reprise réussis. Tester sur une pile isolée avec OTP synthétique, PostgreSQL et découverte.

### APP-02 — sexe verrouillé et réactivation

L'ancienne API comparait les champs d'identité sur le profil complet. Après effacement du sexe, une première saisie différée ne pouvait pas être distinguée d'une valeur supprimée.

La migration 010 ajoute `sex_locked` et `identity_revision` sur `user_profile`. Tous les profils historiques sont verrouillés par prudence, y compris si leur sexe est nul. Un nouveau profil sans sexe commence déverrouillé. Un trigger verrouille la première valeur renseignée et conserve le verrou après mise à null. Il change la révision opaque uniquement pour une modification d'identité. Aucune ancienne valeur sensible, empreinte ou copie de récupération n'est stockée.

L'opération `PATCH /api/users/me/profile/sex` exécute une mise à jour ciblée conditionnée à `sex IS NULL AND NOT sex_locked` dans la transaction de session et de consentement. Flutter relit ensuite le profil et oriente un profil verrouillé sans sexe vers le support. La correction administrative existante reste l'unique moyen de réactiver un sexe déjà effacé. Elle contrôle acteur et cible, session récente via le guard transactionnel existant, consentement actuel, motif et audit. Elle exige maintenant la révision de la fiche consultée. Une correction concurrente ou un effacement d'identité casse cette révision. La preuve de l'identité antérieure dépend d'une vérification humaine légitime du dossier.

Fichiers API `db/010_profile_lock.sql`, `src/profiles/{domain,store,pg,service,http}.rs`, `src/administration/{domain,pg,service,http}.rs` et les sous-modules `identity.rs`, `src/infra/migrations.rs`, `tests/profiles_postgres/identity.rs` et `tests/profiles_contract.rs`. Flutter `profile_models.dart`, `profile_repository.dart`, `profile_controller.dart`, `identity_editor.dart`, l10n, `test/profile_widget_test.dart` et fixture commune. Dashboard `src/api/{admin,types,client}.ts`, `features/users/identity-correction-button.tsx`, fixtures et tests.

Test Flutter de première saisie et verrouillage après relecture réussi. Exécution SQL en mémoire sur des profils historiques et nouveaux réussie. Tests PostgreSQL complets ajoutés pour la concurrence, le retrait, la réacceptation et la correction obsolète. Exécuter ces tests en CI ou sur une pile isolée.

### APP-03 — biographie indépendante

L'éditeur envoyait l'identité complète, y compris les champs sensibles inchangés. Une correction intervenant pendant l'édition risquait de faire échouer la bio. Le nouveau `PATCH /api/users/me/profile/bio` exige le seul champ `bio` (chaîne ou null, null efface), rejette tout autre champ et modifie uniquement la bio et sa modération. Réutilisation des validations et de la modération existantes. La session et les consentements obligatoires restent vérifiés dans la transaction.

Flutter envoie ce seul champ pour un profil existant et relit le profil. Le flux de création complet reste disponible. L'édition de bio fonctionne aussi lorsque le sexe est verrouillé et absent.

Fichiers API `src/profiles/`, `tests/profiles_contract.rs` et `tests/profiles_postgres/identity.rs`. Flutter `lib/features/profile/`, `test/discovery_test.dart`, `test/profile_widget_test.dart` et fixture de profil. Tests Flutter de bio ciblée, correction reçue pendant une bio et découverte réussis. Le test Rust des champs manquants et supplémentaires reste à exécuter.

### APP-04 — publication pendant l'inscription

L'API possédait déjà une comparaison de version et de langue avant mutation et un verrou de publication. Flutter gérait le conflit du PUT mais la reprise après une étape dépendante pouvait rester bloquée.

La reprise reconnaît les conflits et le rejet des prérequis, relit la session et le catalogue une fois, invalide les choix devenus obsolètes et revient à leur présentation. Les étapes déjà enregistrées sont conservées lorsque les données et consentements le permettent. Les préférences sensibles sont purgées si l'autorisation devient incertaine. Une écriture ambiguë du profil est rapprochée de l'identité actuellement stockée. Une nouvelle décision positive exige une confirmation explicite. Les limites de débit et l'identité propriétaire restent contrôlées.

Fichiers Flutter `registration_controller.dart`, `registration_page.dart`, `registration_test.dart`, `registration_legal_repository.dart`. `tests/outbox_postgres/legal.rs` contient un cycle Axum/PostgreSQL avec publication, autorisation devenue obsolète, refus de modification et confirmation d'une nouvelle édition. Tests Flutter de conflit, changement de langue, perte de réponse et contrôle de preuve réussis. Exécuter le scénario serveur et tester l'inscription avec le vrai client.


### LEGAL-01 — éditions authentifiables

Les textes disposaient d'une URL générique éditable. Le système de version et de références existait sans archive authentifiée. Le site conserve six éditions dans quatre langues, 24 sources Markdown copiées sans modification du contenu juridique. Chaque traduction a une URL de type `/{locale}/legal/{document}/{version}/`. L'empreinte complète SHA-256 couvre le Markdown UTF-8 canonique avec fins de lignes LF, BOM initial éventuel retiré, toutes les autres données textuelles conservées. L'identifiant de version est dérivé de la liste ordonnée des quatre empreintes et du document. La page affiche le hash et garde des métadonnées noindex et une URL canonique propre. L'archive est exclue du sitemap.

La migration 011 crée `legal_translation`, registre en lecture seule pour le rôle applicatif. Elle fixe le chemin par type, version et langue et protège les lignes existantes. La fonction de publication requiert quatre traductions après les contrôles de session, d'autorisation, de concurrence et d'ancienne version. Les modes `require_explicit` existants restent identiques. Les références administratives et les preuves historiques sont conservées.

Le dashboard affiche les candidats, les quatre URL et leurs empreintes, et exige la confirmation explicite existante avant publication. Flutter contrôle les métadonnées des nouvelles éditions. L'utilisateur affiche le texte via le navigateur.

Site `docs/legal/editions/`, `scripts/legal-archive.mjs`, `app/[lang]/legal/[document]/[version]/page.tsx`, audit SEO, tests et build. API `db/011_legal_archive.sql`, `db/editions.json`, `src/profiles/{legal,publication,pg,store,domain,service}.rs`. Dashboard `src/pages/LegalDocuments.tsx`, `src/api/legal-documents.ts`, traductions et tests. Flutter `consent_state.dart` et `registration_legal_repository.dart`.

6 archives / 24 traductions validées, export de 80 pages localisées, tests de changement de version et d'altération réussis. Les requêtes Playwright d'export vérifient les 24 URL et les 404 de versions inconnues. Le moteur PostgreSQL en mémoire a vérifié l'immutabilité, les droits, la version inconnue et la conservation du mode.

Les anciens textes non authentifiables gardent la référence et l'URL de configuration existantes, aucun hash ne leur est associé. Le dashboard les signale. L'application contrôle les métadonnées fournies pour les nouveaux documents, sans prétendre avoir vérifié une lecture humaine ni calculer le hash de la réponse HTML.

Les sources initiales contiennent des mentions en cours de validation juridique. Leur archivage ne constitue aucune publication applicable. Faire vérifier l'éditeur, le responsable de traitement, les pratiques de conservation et les traductions par le responsable compétent. Vérifier les URL sur le site effectivement déployé avant sélection.

### HTTP 204

Le serveur renvoyait déjà 204 uniquement pour un lot de retraits validés et durablement enregistrés suivi d'une relecture impossible. Le client exigeait 200 et assimilait ce résultat à une réponse inconnue.

Flutter reconnaît le statut exact sans JSON uniquement pour des retraits, invalide sa révision de consentement et ses ressources, annule les requêtes dépendantes et relit l'état une fois. En cas d'échec ou d'état contradictoire il conserve une représentation restrictive et informe du retrait enregistré. Aucun retrait n'est rejoué automatiquement. Un 204 pour un lot positif ou mixte reste invalide. Les preuves individuelles des réponses 200 restent systématiquement contrôlées.

Fichiers Flutter `lib/features/auth/application/session_controller.dart`, `privacy_strings.dart` et traductions, `test/consent_contract_test.dart`. Tests de 204, relecture impossible, état contradictoire, acceptation/mixte et preuve positive réussis. Le scénario réel est ajouté à `tests/outbox_postgres/legal.rs` et nécessite la recette complète.

### DASH multi-onglets

Une échéance serveur mise en cache pouvait être expirée dans un onglet alors qu'un autre avait renouvelé sa session. Une réponse passive tardive pouvait écraser l'échéance renouvelée. `syncSession(true)` autorise la vérification passive après l'ancienne échéance, avec masquage des informations. Les ressources et actions restent soumises au délai. L'échéance confirmée reçue via BroadcastChannel pendant une lecture est conservée pour la même identité et génération. Le serveur reste décisif pour toute révocation et les limites d'inactivité locales sont maintenues.

Fichiers `src/auth/{session,useAdminSession}.ts`, `src/api/client.ts` et `tests/components/session-lifecycle.spec.tsx`. Les tests de reprise, expiration réelle, BroadcastChannel, génération, masquage et non-renouvellement passif passent. Les tests de brouillon légal et d'identité ont aussi été exécutés. Essai manuel de deux onglets réels avec suspension du navigateur à réaliser en recette.

### ARCH-01 — contrat commun

L'inventaire textuel et les tests Rust préexistants étaient complets au niveau des routes. Ajout d'un contrat OpenAPI 3.1 interne généré par `scripts/openapi-contract.py` depuis le tableau du contrat et les modèles explicites de `docs/api/openapi-models.json`. Les 166 opérations recensées disposent de schémas explicites, notamment pour l’authentification, les profils, les consentements, la découverte, les messages, les notifications, les sessions, l’assistance, la modération, les commandes d’administration et la supervision.

`tests/route_inventory.rs` contrôle l'égalité des opérations avec Rust, OpenAPI, Postman et le texte. Le générateur détecte la dérive, les suppressions, les changements de propriétés, de types, d'enums, de paramètres obligatoires et de réponses documentées lorsqu'un contrat antérieur est fourni. Une rupture volontaire exige une version majeure et une note de transition.

`tests/contract/shared-profiles.json` et les deux copies des clients (`tests-contract.json`) contiennent des exemples synthétiques. Le validateur API contrôle leurs modèles. Les deux clients exécutent leurs parseurs réels et certaines réponses invalides contre ces fixtures.

Vérification locale du contrat et des fixtures communes réussie, document OpenAPI 3.1 validé par un validateur indépendant. Limites explicites. Les 166 opérations ont un modèle de requête et de réponse lorsqu’un corps est présent. Certains objets dynamiques et les enregistrements bruts de l’export des données personnelles sont décrits par leur enveloppe. Le flux SSE déclare également les huit types de messages et leurs charges utiles dans `x-sse-events`. Le schéma n’est pas généré directement depuis les types Rust. Une vérification exhaustive des structures Rust et des parseurs clients, notamment des erreurs et des événements SSE, reste nécessaire pour terminer ARCH-01.

### ARCH-02 — intégrations et concurrence

Les fixtures Rust existantes couvrent déjà PostgreSQL isolé, les transactions de publication, les swipes, les protections d'accès, les révocations et la reprise SSE. La suite `outbox_postgres/legal.rs` a été étendue aux éditions archivées synthétiques, à un catalogue incomplet, au HTTP 204 sur un vrai routeur Axum raccordé à la base de test, à la publication concurrente, à une écriture devenue interdite puis à une confirmation explicite HTTP du nouveau document. `profiles_postgres/identity.rs` inclut la première saisie concurrente et le verrou après retrait.

`tests/migration_archive_smoke.mjs` contrôle 010/011 dans un moteur PostgreSQL en mémoire avec tables synthétiques. Ce contrôle a réussi. Les vérifications croisées exécutées comparent les textes et empreintes entre site et API, les trois copies des fixtures, les parseurs, les URL de l'export et les scénarios client.

La recette de bout en bout requise au paragraphe 11 de la mission reste partielle. L'API Rust complète, PostgreSQL/PostGIS, les dépendances (Valkey, stockage, notifications et services auxiliaires) et les clients réels ensemble doivent être démarrés sur une pile de recette synthétique. Les tests de concurrence PostgreSQL ont été exécutés séparément le 20 décembre.

### CI/CD

Le workflow API `backend.yml` contrôle maintenant le fichier OpenAPI généré et le contrat de la révision précédente de PR ou de push. Il conserve les tests Rust, PostgreSQL, services et répétition de restauration existants. Le workflow site `.github/workflows/site.yml` vérifie le manifeste précédent, les archives, le lockfile, les tests, le build et les dépendances. Les workflows des clients exécutent les nouveaux tests via leurs suites existantes.

`.github/workflows/release-contracts.yml` est une recette déclenchée manuellement depuis le dépôt API, sur son SHA courant et les trois SHA complets fournis. La recette exécute aussi les scénarios de profil et de publication sur deux bases PostgreSQL/PostGIS isolées, puis compare les fixtures et les parseurs des clients. Les dépôts sont chargés en lecture seule. Si l'un est privé, configurer un accès de lecture explicitement autorisé avant utilisation. Aucun jeton supplémentaire n'a été créé. Les YAML ont été analysés localement. Aucune exécution GitHub Actions n'a été déclenchée.


## 3. Migrations et contrats

| Migration | Transformation |
| --- | --- |
| `010_profile_lock.sql` | Deux colonnes et un trigger. Profils historiques verrouillés, révision UUID aléatoire. Profils nouveaux sans sexe déverrouillés. Aucun changement de valeur du sexe. |
| `011_legal_archive.sql` | Registre, contraintes et trigger d'immutabilité. 16 traductions pour les quatre types de consentement. Mise à jour de la fonction administrative de publication. Aucune décision juridique ni preuve utilisateur créée. |

Les migrations 001 à 009 restent inchangées. Le registre de migration doit contenir 1, 3, 4, 5, 6, 7, 8, 9, 10 et 11. Le script de vérification d'une copie a été adapté à ce registre. La procédure de restauration doit tester les images anciennes et nouvelles avec leur schéma compatible.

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
| `PUT /api/users/me/consents` | Le contrat HTTP 204 existant est pris en charge par Flutter. |

### Compatibilité des anciens clients

Les anciens mobiles peuvent continuer à soumettre le profil complet et les consentements selon les paramètres existants. Ils peuvent cependant continuer à imposer quatre choix ou ne pas proposer la première saisie différée. Les bénéfices des nouveaux parcours nécessitent le nouveau client. Un nouveau mobile contre une ancienne API traite l'absence de `sex_locked` comme verrouillée, et ne peut pas employer les deux nouveaux endpoints. L'ordre API puis mobile est donc nécessaire.

L'ancien dashboard ne transmet pas la révision d'identité et reçoit une erreur sur cette correction. Mettre à jour le dashboard après l'API. Le nouveau dashboard refuse une publication quand il ne dispose d'aucune édition archivée et ne propose pas de correction sans révision.

Le passage d'une édition légale peut rendre des consentements obsolètes. Les modes stricts existants restent en vigueur. Évaluer les versions mobiles encore utilisées avant une publication ou une modification du mode. Le passage à 011 n'effectue aucune nouvelle publication.

## 4. Résultats effectivement obtenus

### Vérification complémentaire du 20 décembre 2026 sous Linux

Ces résultats concernent les quatre dépôts après synchronisation et corrections locales. Les tests utilisent des données synthétiques et des services isolés.

| Contrôle | Résultat |
| --- | --- |
| API Rust | Formatage, compilation avec et sans fonctionnalités par défaut, Clippy toutes fonctionnalités avec avertissements bloquants, 391 tests et compilation Docker en mode release réussis. |
| Base de données | 119 tests PostgreSQL/PostGIS réussis. La vérification complémentaire de la migration géographique a préservé la ligne initiale et ses horodatages. Vérification des rôles sur installation neuve, seconde exécution et réinitialisation. Accès applicatif en lecture seule aux traductions juridiques. |
| Restauration | Passage du schéma initial puis de la version 009 à 011 sur deux copies distinctes. Les deux essais ont conservé le profil historique, les preuves et les comptages des 69 tables contrôlées. Registre et révisions stables au second passage. |
| Services | Configurations Compose et règles Prometheus validées. Quatre tests Valkey et un test RustFS réussis. |
| Contrats | 166 opérations OpenAPI, dix tests du générateur et comparaison des données partagées entre les quatre dépôts réussis. |
| Dashboard | TypeScript, ESLint, build Vite, 247 tests Vitest et trois scénarios Playwright avec API simulée réussis. Vite signale la taille du module principal. |
| Site | TypeScript, lint, build et export réussis. Sept tests Node et onze tests Playwright réussis, dont le contrôle des 24 traductions archivées. |
| Flutter | Les quatre catalogues contiennent chacun 1 028 clés avec des paramètres concordants. Les tests de reprise après échec de synchronisation et de conservation des choix facultatifs restent à exécuter avec Flutter. |

### Vérifications initiales du 19 décembre 2026 avant les corrections locales

| Contrôle | Résultat |
| --- | --- |
| Flutter, analyse Dart de `lib test` | Aucun problème. |
| Flutter, suite complète `flutter test --no-pub` via le SDK | **581 tests réussis** après les corrections. |
| Flutter, formatage des fichiers modifiés et traductions | Exécuté. |
| Dashboard, TypeScript, ESLint, build Vite | Réussis. Build avec avertissement de taille du chunk principal. |
| Dashboard, suite complète avant le dernier ajustement i18n | 244 réussites, 1 échec dû à deux textes JSX non localisés. Textes corrigés. |
| Dashboard, suites ciblées après correction i18n | 34 tests réussis (textes UI, documents légaux et identité), 17 autres tests (sessions et fixture commune) réussis. Puis 29 tests réussis après renforcement de la validation des chemins d’archive. Dernière exécution complète après toutes les corrections : 246 tests sur 46 fichiers, tous réussis (Vitest directement, pool threads). |
| Site, TypeScript et ESLint | Réussis. |
| Site, Next build + postbuild | 80 pages localisées, 28 URLs sitemap, zéro erreur et zéro avertissement SEO. CSP générée pour 84 HTML. |
| Site, registre et tests Node | 6 archives, 24 traductions et 7 tests Node réussis. |
| Site, tests Playwright unitaires | 6 réussites. |
| Site, tests Playwright sur export | 3 cas affichés réussis (CSP, URL retirées, 24 traductions archivées avec 404 inconnues). Arrêt manuel du runner à la fin de ses tests en raison d'une fermeture du serveur de test qui n'aboutissait pas sur Windows. |
| OpenAPI | Génération et contrôle inter-dépôts réussis. Validation indépendante OpenAPI 3.1 réussie. 10 tests de dérive, de compatibilité et de fixtures réussis, dont le retrait d’un événement SSE. |
| YAML / SQL | Syntaxe des trois workflows et nouvelles migrations validée par des analyseurs indépendants. |
| PostgreSQL en mémoire, PGlite 0.3.14 | `tests/migration_archive_smoke.mjs` réussi. Tables et données synthétiques minimales, verrou, révision, droits du registre, immutabilité et contrôles de publication. |
| Rust, formatage | `cargo fmt --all -- --check` réussi. |
| Rust, compilation | `cargo check --locked --all-targets` tenté avec Rust 1.88 téléchargé dans un répertoire temporaire. Blocage `link.exe not found`. |
| Rust, clippy, tests, intégration, restauration complète, build Docker | À exécuter sur un hôte équipé. Docker, PostgreSQL/PostGIS natifs et les outils de compilation C++ sont absents de l'environnement local. |
| Android release AAB, iOS release, Playwright WebAuthn navigateur, audits réseau des dépendances | À vérifier dans les environnements CI ciblés et sur appareils de recette. |
| GitHub Actions | Workflows modifiés et syntaxe contrôlée. Pas de résultat de workflow. |

Les contrôles ont utilisé les dépendances locales déjà présentes, sans modifier les lockfiles de livraison. Les tests SQL et HTTP ajoutés côté API sont synthétiques. Les secrets, jetons et données de production n'ont pas été utilisés.

## 5. Contrôles de non-régression et risques résiduels

- API-01 à API-04, LEGAL-02 à LEGAL-05. Les verrous de compte/session/publication, filtres de découverte, mécanismes de bannissement, révocations et preuve de consentement préexistants restent utilisés. La régression SQL/HTTP complète est une condition d'autorisation de déploiement.
- DASH-01 à DASH-05. Les générations, Web Locks, masquage de l'interface et séparation entre référence interne et publication restent utilisés. Vérifications locales ciblées réussies. Tester avec deux véritables onglets et le serveur de recette, y compris une suspension ordinateur.
- Application. La suite de 581 tests contient les protections de reconnexion SSE, récupération 429, changement de compte, preuves HTTP 200 et réponses obsolètes existantes. Ces tests utilisent des clients HTTP simulés.
- Les profils historiques nuls dont l'historique est inconnu sont verrouillés. L'assistance devra traiter individuellement les cas de réactivation autorisée.
- Les anciennes versions légales génériques ne peuvent pas devenir des archives vérifiées par simple ajout d'un hash. Réunir une copie fiable de chaque édition et traduction historique avant toute éventuelle reprise de métadonnées.
- La comparaison exhaustive des modèles OpenAPI avec les types Rust et les parseurs, le détail des enregistrements de l’export et la recette intégrale multi-services constituent les principaux travaux techniques restants d’architecture.
- Vérifier le retrait pendant une découverte, un swipe, un match ou une réauthentification concurrente sur la pile isolée. Vérifier les effets des suppressions dans les projections et les sessions existantes.
- La publication est un acte juridique et opérationnel. L'approbation des textes, des traductions et des pratiques effectivement appliquées exige une validation humaine.


## 6. Commandes de recette avant production

Les commandes suivantes ciblent exclusivement un environnement de développement ou de recette synthétique. Vérifier les SHA de livraison et les configurations avant d'exécuter les scripts existants. Les commandes de Docker/restauration sont destinées à l'hôte de recette. 

### API

```bash
cargo fmt --all -- --check
cargo check --locked --all-targets
cargo check --locked --all-targets --no-default-features
cargo clippy --locked --all-targets --all-features -- -D warnings
cargo test --locked --all-targets
python3 scripts/openapi-contract.py
python3 scripts/openapi-contract.py --workspace ..
docker build -t histae-postgres:18.7-postgis3.7.0 docker/postgres
cargo build --locked --bin db-migrate
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate
python3 scripts/verify-continuation-postgres.py --native-migrator target/debug/db-migrate --verify-discovery-location-upgrade --test outbox_postgres
bash scripts/verify-local-services.sh
docker build -t histae-api:ci .
docker build -t histae-store-verifier:ci services/store-verifier
HISTAE_API_IMAGE=histae-api:ci bash scripts/verify-postgres-roles.sh
```

Répéter la copie et la restauration avec `scripts/verify-migration-copy.sh`, une archive synthétique ou une copie de la sauvegarde autorisée, et les identifiants complets des images locales. Voir [adoption](../database/adoption.md). Vérifier un passage 009 vers 011 et l'installation vide. Les migrations précédentes sont contrôlées par leurs checksums. Les deux répétitions synthétiques du 20 décembre sont décrites en section 4.

Contrôle SQL complémentaire facultatif, portable, sans toucher à une base existante.

```bash
npm install --prefix /tmp/histae-pglite-check --ignore-scripts --no-audit @electric-sql/pglite@0.3.14
node tests/migration_archive_smoke.mjs /tmp/histae-pglite-check/node_modules/@electric-sql/pglite/dist/index.js
```

### Application

```bash
flutter pub get --enforce-lockfile
dart format --output=none --set-exit-if-changed lib test tool
flutter analyze --no-pub --fatal-infos --fatal-warnings
flutter test --no-pub
flutter build appbundle --release --no-pub
flutter build ios --release --no-codesign --no-pub
```

Les builds release utilisent une configuration et des identifiants de recette appropriés, iOS se construit sous macOS. Tester les quatre choix d'inscription sur appareil et le parcours de support après retrait.

### Dashboard

```bash
pnpm install --frozen-lockfile
pnpm run typecheck
pnpm run lint
VITE_API_URL=/api pnpm run build
pnpm test
pnpm exec playwright install chromium
pnpm run test:webauthn
pnpm run security:audit
```

### Site

```bash
pnpm install --frozen-lockfile
pnpm run legal:check
pnpm run typecheck
pnpm run lint
pnpm run build
pnpm run test:unit
pnpm exec playwright test --config=playwright.export.config.ts
pnpm run seo:check
docker build -t histae-site:validation .
```

Vérifier sur la pile de recette le Caddyfile du site, les en-têtes et les URLs du manifeste. Contrôler une archive antérieure après ajout d'une nouvelle édition synthétique.

### Recette inter-dépôts

Sélectionner les quatre commits SHA complets de la livraison une fois les modifications enregistrées dans chacun des dépôts. Déclencher le workflow `Pinned release contracts` sur le commit API avec les trois autres SHA. Conserver les références exactes et les résultats des CI de chaque composant.

Sur une pile dédiée, effectuer successivement les opérations suivantes avec des comptes fictifs.

1. Publier les éditions synthétiques, effectuer l'inscription avec puis sans les choix facultatifs et comparer les preuves enregistrées aux versions et langues présentées.
2. Compléter le profil différé, tenter deux saisies simultanées du sexe, vérifier la découverte et la localisation.
3. Retirer le consentement sensible et contrôler la suppression des données, des préférences et l'invalidation de la découverte. Réaccepter et vérifier l'impossibilité de réécrire soi-même le champ verrouillé. Traiter un dossier de correction administrateur avec contrôle et audit.
4. Publier une seconde édition pendant une inscription et pendant un swipe. Vérifier les erreurs, le nouveau choix explicite, l'ancienne édition et la conservation des références internes sans nouveau consentement.
5. Couper la relecture du catalogue après un retrait, vérifier 204, simuler le réseau, les 429 et les reconnexions SSE.
6. Revalider deux onglets du dashboard, une réponse passive en retard, la révocation d'une session, le bannissement, la rétrogradation, les modifications concurrentes et l'absence de modification après perte de droits.

## 7. Ordre de déploiement recommandé

1. Obtenir les résultats de toutes les recettes ci-dessus. Identifier les versions exactes des images et des quatre dépôts. Archiver les textes réellement applicables s'ils sont disponibles et vérifiables.
2. Sauvegarder la base PostgreSQL, le registre des migrations, les éléments nécessaires à la restauration des clés et du stockage et les images actuellement déployées. Vérifier la restauration sur une copie isolée. Prévoir une fenêtre sans écritures pour la bascule et la restauration.
3. Déployer le site avec son archive, après validation du build. Vérifier chaque URL de l'édition envisagée et son empreinte. Les textes applicables restent déterminés par le catalogue serveur.
4. Appliquer le migrateur normal de l'API vers 011 sur la base de la livraison approuvée. Contrôler le registre, les droits, les comptages, les consentements et modes. Démarrer l'API et vérifier santé, endpoints et garde des anciennes données.
5. Déployer le dashboard compatible. Vérifier les sessions, l'édition d'identité, les audits et les candidats légaux en lecture.
6. Distribuer la nouvelle application. Vérifier ses transactions sur la pile prévue et la compatibilité des versions mobiles encore utilisées.
7. Après accord juridique et technique, sélectionner et publier explicitement les éditions applicables depuis le dashboard. Vérifier les nouvelles preuves et le retour des fonctionnalités autorisées.

Arrêter la bascule si une migration, un contrôle d'intégrité, une URL archivée ou une autorisation échoue. Ne pas utiliser une ancienne image d'API en supposant qu'elle acceptera le nouveau registre. Si une restauration est nécessaire, préserver d'abord les éventuelles nouvelles opérations et preuves, puis restaurer la base et les images compatibles selon le plan vérifié sur copie. Un retour à des URL génériques pour une édition déjà archivée peut invalider la correspondance de ses preuves.

## 8. Checklist de livraison

- [ ] API Rust compilée et clippy sans erreur.
- [ ] Migrations sur base vide et copie représentative, conservation des preuves et modes, restauration vérifiée.
- [ ] Tests PostgreSQL/PostGIS, Valkey et services, recettes HTTP et d'intégration exécutées.
- [x] Flutter, analyse et suite de tests locale.
- [ ] Flutter, AAB, iOS, appareils et recette inter-dépôts.
- [x] Dashboard, TypeScript, lint, build et suite complète de 246 tests.
- [ ] Dashboard, authentification WebAuthn navigateur réelle et recette sur la pile.
- [x] Site, archive, TypeScript, lint, build et audit statique.
- [ ] Site, recette HTTP sur Caddy et contrôle des documents légaux effectivement servis.
- [x] Contrat OpenAPI et fixtures synchronisés pour les opérations structurées.
- [x] Couverture structurée des 166 opérations HTTP.
- [ ] Comparaison exhaustive des modèles avec Rust et les clients, détails de l’export et validation du protocole SSE.
- [ ] CI des quatre commits exacts et recette `Pinned release contracts`.
- [ ] Validation juridique humaine des éditions, de la procédure d'assistance et des textes applicables.
- [ ] Validation explicite du déploiement final.
