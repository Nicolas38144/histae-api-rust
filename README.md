# Histae API Rust

L’API Histae gère l’identité, la découverte, les conversations, les droits Premium et l’administration.
Elle utilise Axum, Tokio et SQLx. PostgreSQL conserve l’état métier et l’outbox. Valkey assure les quotas
distribués et le relais SSE. Les photos sont stockées dans un bucket S3 privé.

## Démarrer

La pile de développement s’exécute avec Docker Compose. Préparer l’environnement sur Debian 13,
puis suivre les commandes de démarrage et le smoke test du [guide local](docs/development/development.md).
L’API écoute par défaut sur `http://127.0.0.1:8080`.

| Besoin | Point d’entrée |
| --- | --- |
| Vérifier les contrats et la livraison de l’API | [Intégration et ordre de livraison](docs/deployment/integration.md) |
| Publier les textes avant les premières inscriptions | [Catalogue juridique](docs/database/legal-catalog.md) |
| Configurer l’API et ses dépendances | [Configuration](docs/development/configuration.md) |
| Intégrer un client HTTP | [Contrat HTTP](docs/api/http-contract.md) et [collections Postman](postman/README.md) |
| Modifier ou tester le backend | [Architecture](docs/development/architecture.md) et [tests](tests/README.md) |
| Déployer et maintenir la pile | [Déploiement](docs/deployment/container-deployment.md) et [exploitation](docs/operations/operations.md) |
| Gérer ou restaurer PostgreSQL | [Schéma et sauvegardes](docs/database/database.md) |

Une fois la pile démarrée, vérifier `curl -fsS http://127.0.0.1:8080/health/ready`.
Sur une installation neuve, la disponibilité technique peut précéder l’ouverture des inscriptions.
Vérifier séparément que `GET /api/legal/documents` fournit les quatre documents nécessaires.

L’[index documentaire](docs/README.md) donne accès aux guides de domaine et aux runbooks.

## Source access and licensing

Copyright © 2026 Nicolas GERMANI. Original Histae code is proprietary. The
[source-access terms](LICENSE.md) govern inspection and security audits. Third-party components
retain their own licenses. See [Third-party notices](THIRD_PARTY_NOTICES.md).
