# Documentation Histae API

[Accueil](../README.md) · [Intégration des quatre projets](deployment/integration.md) · [Diagnostic](operations/operations.md#diagnostiquer-une-indisponibilité)

Les commandes partent de la racine de `histae-api-rust`, sauf mention contraire.
Utiliser une cible isolée pour les essais qui écrivent des données.

## Installer et livrer

| Objectif | Point de départ |
| --- | --- |
| Premier démarrage local | [Développement](development/development.md) et [configuration](development/configuration.md) |
| Première installation de production | [Docker et réseaux](deployment/container-deployment.md), [secrets et certificats](deployment/production-secrets.md), [rôles PostgreSQL](database/postgres-roles.md) |
| Ouvrir les inscriptions | [Premier superadmin](features/administration.md), [catalogue et premières publications](database/legal-catalog.md) |
| Mettre à jour une base existante | [Choisir la procédure](database/adoption.md), [cas particulier de la base 011](database/legal-content-012.md) |
| Restaurer ou comprendre les données | [Schéma et sauvegardes](database/database.md), [tables](database/database-usage.md), [performance SQL](database/sql-performance.md) |
| Assurer le suivi après livraison | [Maintenance et outbox](operations/operations.md), [supervision et alertes](operations/observability.md) |

## Intégrer un client

- [Contrat HTTP](api/http-contract.md) pour les entrées, les réponses et le traitement des erreurs.
- [Vérification des 170 routes](api/route-checks.md) pour les accès, les statuts attendus et les contrôles locaux.
- [Collections Postman](../postman/README.md) pour tester les routes en français ou en anglais.
- [Flutter](api/mobile-transition.md), [langues](api/internationalization.md) et [rotation des sessions](features/refresh-recovery.md)
  pour gérer les décisions, une reconnexion et les changements de version.
- [Administration et WebAuthn](features/administration.md) et [droits par route](api/admin-permissions.md)
  pour les écrans du dashboard.
- [Lecture des textes](api/http-contract.md#édition-et-lecture-des-textes-juridiques) pour le site et le mobile.
  Le [catalogue](database/legal-catalog.md) explique la différence entre les éditions et les décisions.

## Fonctionnalités et fournisseurs

| Domaine | Guides |
| --- | --- |
| Connexion | [Protection SMS Sweego](features/sms-safety.md), [numéros publics](features/phone-blocklist.md), [revue Google Play](features/google-play-review.md) |
| Vie privée | [Photos et localisation](features/privacy-and-photo-security.md), [notifications](features/push-notifications.md) |
| Crédits et achats | [Continuations et AdMob](features/continuation-and-rewards.md), [App Store et Google Play](features/store-billing.md), [vérificateur](../services/store-verifier/README.md) |

## Modifier et vérifier le backend

Lire l’[architecture](development/architecture.md), puis sélectionner les [tests](../tests/README.md)
du domaine modifié. Pour mesurer la capacité, utiliser les [scénarios de charge](testing/load-testing.md).

## Bilans historiques

Les bilans décrivent les révisions et environnements de leurs campagnes. Pour une livraison actuelle,
utiliser les procédures ci-dessus et consigner de nouveaux résultats.

- [Consolidation 009](development/consolidation-009.md) et [bilan de décembre](development/consolidation-finale.md)
- [Consolidation STAT-01 à STAT-10 et preuves de validation](development/audit-stat.md)
- [Audit du backend](development/backend-audit.md) et [audit des sources de panic](testing/panic-audit.md)
