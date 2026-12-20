# Documentation Histae API

| Sujet | Guide |
| --- | --- |
| Lancer une instance locale | [Développement](development/development.md), [configuration](development/configuration.md) |
| Intégrer HTTP | [Contrat](api/http-contract.md), [langues](api/internationalization.md), [Postman](../postman/README.md) |
| Fiabilité et déploiement | [Consolidation finale](development/consolidation-finale.md), [Consolidation 009](development/consolidation-009.md), [audit des 20 points](development/backend-audit.md), [adoption SQL](database/adoption.md), [textes juridiques 012](database/legal-content-012.md), [transition Flutter](api/mobile-transition.md) |
| Comprendre le code | [Architecture](development/architecture.md), [tests](../tests/README.md) |
| Exploiter PostgreSQL | [Schéma et restauration](database/database.md), [tables](database/database-usage.md), [rôles](database/postgres-roles.md), [performance SQL](database/sql-performance.md) |
| Déployer et exploiter | [Docker](deployment/container-deployment.md), [secrets](deployment/production-secrets.md), [maintenance](operations/operations.md), [supervision](operations/observability.md) |
| Mesurer la capacité | [Tests de charge](testing/load-testing.md) |

## Domaines et fournisseurs

- [Administration et WebAuthn](features/administration.md), [permissions et intégration du dashboard](api/admin-permissions.md), [rotation des sessions mobiles](features/refresh-recovery.md)
- [Protection SMS Sweego](features/sms-safety.md), [numéros publics](features/phone-blocklist.md), [accès de revue Google Play](features/google-play-review.md)
- [Photos et localisation](features/privacy-and-photo-security.md), [notifications](features/push-notifications.md)
- [Continuations et AdMob](features/continuation-and-rewards.md), [achats App Store et Google Play](features/store-billing.md)

Le contrat HTTP définit ce qu’un client peut observer et les conditions d’accès. Les guides
d’architecture, de données et d’exploitation décrivent les mécanismes internes. Les commandes Bash
s’exécutent depuis la racine du dépôt sauf indication contraire. Les valeurs d’exemple sont à remplacer
par celles de l’environnement ciblé.
