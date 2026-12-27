# Consolidation de l’API et migration 009

> **Bilan historique.** Les constats, commandes et résultats ci-dessous concernent cette campagne.
> Pour une livraison actuelle, consulter les [procédures en vigueur](../README.md),
> les [tests](../../tests/README.md) et les [contrôles de déploiement](../deployment/integration.md).

Périmètre limité au dépôt API à partir de `19632a7`. Les éditions et preuves existantes restent intactes. Les clients dashboard et Flutter ont des adaptations distinctes. LEGAL-01 est hors périmètre.

Les huit points ci-dessous sont corrigés et vérifiés sur les scénarios locaux décrits. Aucune base de production, archive réelle ni application cliente n’a été utilisée.

## Corrections et preuves de régression

| Point | Cause et changement | Vérification |
|---|---|---|
| API-01 | Des lectures séparées pouvaient laisser un like sans match. La transaction de swipe réserve la paire et le match éventuel, verrouille les comptes par UUID, stabilise le catalogue et les données de sélection, puis revalide le candidat et la session. Une seule connexion écrit la décision, les deux états et les intentions de notification. La diffusion suit le commit. | `discovery_postgres` couvre les likes simultanés, le rejeu, la pause et le retrait. `outbox_postgres/legal.rs` bloque une publication et force aussi un échec d’insertion dans l’outbox. |
| API-02 | Le bannissement ne couvrait pas toutes les identités. Sous verrou du compte, les familles mobiles, jetons de notification, sessions web et admin, challenges nominatifs et bootstrap sont invalidés. Une borne temporelle écarte les challenges anonymes antérieurs. Le débannissement purge aussi les restes d’un ancien bannissement. | `administration_reports_postgres` met en concurrence une connexion web avec le bannissement, puis contrôle le débannissement, la passkey et une autre session témoin. |
| API-03 | L’identité extraite avant attente pouvait devenir obsolète. La garde lie le rôle, la session exacte et la passkey à la requête, vérifie les échéances sous verrou avant commit et conserve les contrôles spécifiques. L’enrôlement est lié à sa session initiale. | `outbox_postgres/legal.rs` couvre la révocation concurrente pendant un renommage et un ajout. `postgres_roles.sql` vérifie les identifiants erronés sous le rôle applicatif. |
| API-04 | Les règles étaient dispersées et la consultation prolongeait l’inactivité. La garde de rôle est partagée, les comptes cibles sont verrouillés dans un ordre stable, seule l’activité explicite renouvelle la session. Les erreurs 401 ne réinitialisent plus le cookie. | `route_inventory` compare le contrat, le code, la matrice et les deux collections. `moderation_postgres` et les scénarios HTTP juridiques vérifient origine, cookie, ancienneté et expiration. |
| LEGAL-02 | Le défaut compatible s’appliquait aussi aux nouveaux documents. 009 modifie seulement le défaut. L’opération réservée au superadmin récemment authentifié compare version et mode et journalise la justification. | `postgres_roles.sql`, restauration 008 et scénarios HTTP de concurrence, de désactivation et de republication. |
| LEGAL-03 | La sélection ne contrôlait pas les deux éditions obligatoires chez le partenaire. Une vue contrôlée par les droits de l’appelant filtre les deux participants avant pagination et dans la vérification ciblée réutilisée par le swipe. | `discovery_postgres` couvre les éditions périmées, la pagination en zone dense et les exclusions. `outbox_postgres` vérifie la publication pendant un swipe. |
| LEGAL-04 | Le match projetait le sexe sans vérifier l’édition sensible. Le champ du partenaire est neutralisé en SQL, sans effacement sur simple changement d’édition. | `discovery_postgres` vérifie l’édition obsolète, le retrait et l’absence de preuve. `profiles_postgres` vérifie que la réacceptation ne restaure aucune donnée supprimée. |
| LEGAL-05 | Le catalogue complet bloquait le retrait. Un retrait isolé se fonde sur la preuve active et efface les données même sans preuve. Les accords d’un lot mixte sont tous validés avant les écritures. | `profiles_contract`, `profiles_postgres` et `outbox_postgres` couvrent le 204, le lot invalide, les effacements et l’idempotence. |

## Résultats locaux du 18 décembre 2026

| Contrôle | Résultat final |
|---|---|
| `cargo fmt --all -- --check` et `git diff --check` | Réussis |
| `cargo check --locked --all-targets` avec et sans `--no-default-features` | Deux passages réussis |
| `cargo clippy --locked --all-targets --all-features -- -D warnings` | Réussi |
| `cargo test --locked --all-targets` | 388 réussis, aucun échec ni test ignoré |
| `verify-continuation-postgres.py` | 118 réussis dans 26 suites. La branche S3 du test média est exécutée séparément. |
| Mise à niveau de la découverte et nouvelle exécution de `outbox_postgres` | Réussies, zone et horodatages préservés, index vérifiés sur 5 001 zones synthétiques |
| `verify-postgres-roles.sh` | Installation, seconde exécution et réinitialisation réussies avec l’image cible |
| `verify-migration-copy.sh` | Deux restaurations synthétiques réussies, depuis le socle historique et depuis 008. Deux passages du migrateur, registre et preuves contrôlés. |
| `verify-local-services.sh` | Compose dev et production validés, configurations et règles Prometheus validées, 4 tests Valkey et 1 test RustFS réussis |
| Vérificateur de stores et conteneurisation | 6 tests Node réussis, images Docker API et vérificateur construites |
| Inventaires | 164 couples méthode et chemin, deux collections Postman alignées, 71 opérations dans la matrice |

Les passages répétés ne sont pas additionnés. Les deux erreurs de montage des tests ont été corrigées. Le test de modération utilise le routeur HTTP complet. La simulation de panne d’outbox enregistre un appareil synthétique pour provoquer une tâche push sans contacter de fournisseur. Le scénario de restauration utilise une image source contenant le migrateur 008 et l’image cible compilée localement.

## Fichiers concernés

- Migration et privilèges dans `db/009_authorization.sql`, `src/infra/{migrations,postgres}.rs`, `tests/postgres_{job_roles,roles}.sql` et `scripts/verify-{continuation-postgres.py,migration-copy.sh}`. Les migrations 001 à 008 sont inchangées.
- Découverte dans `src/discovery/{domain,pg,service,store}.rs`, `src/matches/{service,store,pg/matches,pg/mod}.rs` et `src/app/api/router.rs`.
- Sessions et autorisations dans `src/identity/admin/{domain,guard,http,mod,pg,service,store}.rs`, `src/identity/web/pg.rs`, `src/http/router.rs`, `src/administration/{http,pg,pg/identity,pg/premium}.rs`, `src/identity/mobile/sms_safety/http.rs`, `src/billing/stores/administration.rs`, `src/casework/pg.rs` et `src/catalog/pg.rs`.
- Catalogue et consentements dans `src/profiles/{domain,http,pg,publication,service}.rs`.
- Scénarios dans `tests/{administration_reports_postgres,discovery_contract,discovery_postgres,localization_postgres,matches_contract,moderation_postgres,outbox_postgres/legal,profiles_contract,profiles_postgres,profiles_postgres/identity,route_inventory,support/discovery_fixture}.rs`.
- Documentation dans `docs/README.md`, `docs/api/{admin-permissions,http-contract,mobile-transition}.md`, `docs/database/{adoption,database,database-usage,legal-catalog}.md`, `docs/features/{administration,privacy-and-photo-security}.md`, ce rapport, `tests/README.md` et `postman/README.md`. Collections `postman/postman_collection_{en,fr}.json`.

## Intégration et exploitation

- [Matrice et contrats dashboard](../api/admin-permissions.md), y compris le renouvellement actif et les deux historiques paginés pour DASH-04. Tant que le client n’envoie pas l’activité, une session peut expirer pendant l’utilisation. Terminer tout logout avant reconnexion.
- [Transition Flutter](../api/mobile-transition.md). Le 204 exceptionnel confirme le retrait. Ne pas essayer de décoder du JSON dans ce cas. L’activation stricte sur un ancien catalogue exige d’abord la vérification des versions mobiles.
- Les comptes qui ont déjà accepté les éditions courantes n’ont rien à reconfirmer. Une édition obligatoire manquante ou obsolète exclut la découverte jusqu’à régularisation. Les conversations restent enregistrées et les contrôles d’accès habituels continuent de s’appliquer.

### Livraison depuis 008

1. Vérifier la dernière migration et conserver les résultats des lectures ci-dessous. Sauvegarder la base et tester la [restauration isolée](../database/adoption.md) sur une machine de recette avec les mêmes rôles. La fixture synthétique ne garantit pas la restaurabilité des données du serveur.
2. Prévoir une fenêtre sans écritures, arrêter les tâches, l’ancienne API et les workers, puis prendre une sauvegarde finale. Depuis 008, conserver le `.env` et les clés. Aucun import de catalogue. Ne pas exécuter le SQL à la main.
3. Après publication des changements Git, déployer depuis la racine Histae avec le script habituel. Le migrateur applique `009_authorization.sql` avant le démarrage des services.
4. Attendre la version 9, comparer les modes et preuves hors trafic, vérifier `migrate` en sortie 0, l’API et l’outbox, puis `GET /health/ready` en 200. Tester les sessions et le catalogue avant réouverture. Si le migrateur échoue, garder les écritures suspendues et diagnostiquer. Après validation de 009, un retour à 008 requiert une restauration cohérente de la sauvegarde et des images correspondantes.

```bash
cd ~/Projects/Histae &&
git -C histae-api-rust pull --ff-only origin main &&
sudo bash histae-scripts/reset-api.sh --production
```

Lectures avant et après sous le propriétaire du schéma, sans afficher de preuve individuelle.

```sql
SELECT max(version) FROM public.histae_migration;
SELECT consent_type, document_version, require_explicit
FROM public.legal_publication ORDER BY consent_type;
SELECT consent_type, count(*) AS events,
       count(*) FILTER (WHERE granted AND withdrawn_at IS NULL) AS active,
       count(*) FILTER (WHERE document_confirmed) AS confirmed
FROM public.user_consent GROUP BY consent_type ORDER BY consent_type;
```

## Limites à surveiller

Le verrouillage de la paire peut augmenter l’attente entre deux décisions concurrentes. Si la modération détient une photo, la vérification sans attente peut refuser la transaction. Surveiller les erreurs et la latence du feed et des swipes sous charge représentative. Les tests fonctionnels ne mesurent pas la capacité en production. La garde transactionnelle dépend du contexte de requête. Toute nouvelle mutation manuelle ou tâche détachée doit conserver une vérification explicite. Une réponse déjà livrée au client avant un retrait ne peut être retirée de son cache par le serveur seul.
