# Architecture du backend

Le dépôt contient un crate Rust organisé par domaine. Axum reçoit HTTP, Tokio exécute les tâches
asynchrones et SQLx donne accès à PostgreSQL. [Le contrat HTTP](../api/http-contract.md) définit les
projections, codes d’erreur et garanties de rejeu visibles par un intégrateur.

## Entrées et dépendances

`src/bin/` expose les binaires. `src/app/` charge la configuration, compose les services et supervise
les tâches. L’[assemblage API](../../src/app/api/router.rs) monte les routeurs et partage les ressources
initialisées par [resources.rs](../../src/app/api/resources.rs). Outbox et maintenance ont un
assemblage propre. [Exploitation](../operations/operations.md) décrit leur lancement.

Dans un domaine, `domain.rs` porte les types et règles locales, `service.rs` les cas d’usage,
`store.rs` le port de persistance et `pg.rs` les transactions et projections. Le transport
`http.rs` valide les entrées, applique les autorisations et traduit les erreurs en `ApiError`.
Les services dépendent des ports. Les dépôts PostgreSQL possèdent le SQL et les verrous des
transactions qu’ils exécutent.

| Modules | Responsabilité |
| --- | --- |
| `identity` | OTP et sessions mobiles/web, WebAuthn admin, protection SMS |
| `profiles`, `catalog`, `localization` | Profil, consentements, préférences, catalogues et projections traduites |
| `discovery`, `matches` | Présence, candidats, décisions, matchs, messages et échéances |
| `media`, `moderation` | Réservations d’upload, codec, stockage privé et revue |
| `billing`, `advertising` | Droits effectifs, vérification des achats et récompenses publicitaires |
| `notifications`, `outbox` | Notifications durables, livraison push et diffusion SSE |
| `privacy`, `reports`, `administration` | Droits et effacement, signalements, gestion et audit administratifs |
| `config`, `http`, `infra`, `operations`, `shared` | Configuration, middleware, adaptateurs communs, télémétrie et utilitaires |

## État et effets externes

PostgreSQL fait autorité pour l’état des comptes et des transactions métier.
[Les tables](../database/database-usage.md) et [les rôles](../database/postgres-roles.md) décrivent
le stockage. Valkey porte les quotas de requêtes et le relais des événements SSE entre processus.
Les notifications persistantes sont en base. Un client reconnecté relit les ressources concernées.

Les effets différés sont inscrits dans l’outbox dans la transaction qui les déclenche. Le worker
réclame les événements par lots et conserve les checkpoints nécessaires aux reprises. Les lectures
ou écritures concurrentes d’une même paire de comptes partagent les verrous sur lesquels reposent
la création d’un match et le blocage. Les débits de continuation et la confirmation du match sont
atomiques. Les gardes transactionnelles sont dans les dépôts propriétaires, dont
[`identity/pg_guards.rs`](../../src/identity/pg_guards.rs) pour les verrous partagés.

L’API délègue le décodage des images au [codec Node/Sharp](../../tools/photo-codec/processor.cjs)
et la vérification App Store/Google Play au [vérificateur privé](../../services/store-verifier/README.md).
Les droits effectifs sont calculés dans PostgreSQL et les objets restent dans un bucket privé.
Un transfert S3 autorisé utilise une URL signée de durée bornée.

## Cycle de vie

Le [superviseur](../../src/app/lifecycle.rs) annule les tâches sur arrêt ou échec, draine leur nettoyage
puis force la terminaison à l’échéance. L’API termine les flux SSE avant de fermer les pools. Une
sortie inattendue du worker remonte au processus qui le supervise.

Les tests unitaires restent proches des invariants. Les [tests du dépôt](../../tests/README.md)
exercent séparément les contrats HTTP et les scénarios avec PostgreSQL, Valkey ou S3.
