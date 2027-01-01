# Mesurer la charge de l’API

Réserver une pile isolée avec des données synthétiques, des fournisseurs désactivés et des
clés de test. Conserver les protections d’authentification, les quotas et les contrôles d’accès.

## Sécurité pendant une charge indépendante

Vérifier la révocation et les exclusions de découverte avec `discovery_postgres` puis
les statuts HTTP avec `discovery_contract`. Couvrir les zones denses et peu peuplées,
les pages vides et la reprise par curseur. Utiliser les [tests PostgreSQL isolés](../../tests/README.md#postgresql-isolé).

Pour comparer deux révisions, conserver la même topologie et la même distribution de données.
Mesurer débit, erreurs, p95 et p99 des routes, consommation CPU, files, attentes du pool
et plans PostgreSQL. Consigner séparément les résultats à froid et après échauffement.
Voir [Performance SQL](../database/sql-performance.md) et [Supervision](../operations/observability.md).
