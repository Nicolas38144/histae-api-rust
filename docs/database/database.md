# Base de données PostgreSQL

[Index](../README.md) · [Déploiement](../deployment/container-deployment.md) · [Performance SQL](sql-performance.md)

## Fichiers et responsabilité du migrateur

| Fichier | Usage |
| --- | --- |
| [000_bootstrap_postgres.sql](../../db/000_bootstrap_postgres.sql) | Rôles, extensions et permissions administratives |
| [001_schema_postgres.sql](../../db/001_schema_postgres.sql) | Tables, contraintes, index, vues et droits sur les relations |
| [002_trigger_postgres.sql](../../db/002_trigger_postgres.sql) | Déclencheurs sur les tables et [inventaire des effets](triggers.md) |
| [003_function_postgres.sql](../../db/003_function_postgres.sql) | Fonctions SQL et PL/pgSQL, y compris les fonctions de trigger et leurs droits |
| [004_insert_postgres.sql](../../db/004_insert_postgres.sql) | Données initiales et données de démonstration facultatives |
| [005_legal_seed.json](../../db/005_legal_seed.json) | Six éditions juridiques en quatre langues intégrées à 004 par le migrateur |
| [017_integrity.sql](../../db/017_integrity.sql) | Mise à niveau des bases 016 uniquement, complétée par les sections de 003 et 002 délimitées par `-- @end-017` |
| [baseline_catalog.sql](../../db/baseline_catalog.sql) | Requête de contrôle des empreintes du schéma neuf avant validation de la transaction |
| [migrations.rs](../../src/infra/migrations.rs) | Initialisation ou contrôle du schéma PostgreSQL |
| [query_indexes.rs](../../src/infra/query_indexes.rs) | Réparation des index manquants ou invalides |
| [drop_postgres.sql](../../db/drop_postgres.sql) | Suppression manuelle du schéma de test |

Les numéros des fichiers regroupent les objets par type. Utiliser `db-migrate` pour respecter
les dépendances entre eux. Il installe les validateurs de 003 avant les tables de 001, puis
les autres fonctions, les vues qui les utilisent, les triggers et les données. Les repères
`-- @application` et `-- @views` séparent ces étapes. Les clés étrangères circulaires de
`legal_document` vers `legal_edition` sont ajoutées dès que les deux tables existent.

Pour les textes et les décisions,
les [tables juridiques](database-usage.md) et le [guide du catalogue](legal-catalog.md) détaillent le
rôle des éditions, des preuves et des historiques. Sur une installation existante, contrôler le registre
avant de choisir la [procédure de reprise](adoption.md).

### Identifiants des événements

Les messages, notifications et événements outbox utilisent des UUID v7 par défaut. Les références de
livraison push partagent l’identifiant de leur événement outbox. La pagination et la rétention utilisent
les horodatages métier. Les comptes, matchs, sessions et challenges gardent des identifiants v4,
et les identifiants du catalogue sont déterministes.

### Base vide

Sur un volume neuf, l’entrypoint PostgreSQL applique les rôles, extensions et permissions.
Le service `migrate` exécute ensuite le schéma et le catalogue dans une transaction avec le rôle
`histae_migrate` et `histae.seed_fake_users=off`. Le schéma initial définit les identifiants de challenge,
les compteurs et les index qui séparent les parcours OTP.

### Base existante

`db-migrate` vérifie le schéma de référence et répare les index manquants ou invalides avec
`CONCURRENTLY`. Un verrou consultatif sérialise ses exécutions. Un redéploiement conserve les données
et le catalogue de la base.

La cible est la version **017**. Le migrateur conserve les 15 lignes historiques ou la
ligne consolidée 016 et ajoute une ligne 017. Une base neuve reçoit directement une ligne 017.
Pour une base sans registre ou antérieure à 016, utiliser d’abord le [migrateur historique
sur copie](adoption.md). Ne jamais exécuter les fichiers consolidés sur une base peuplée.

- La [migration 017](../../db/017_integrity.sql) fixe les deux participants du match et
  contrôle l’initiateur, les états, les messages et les réservations. Les clés étrangères
  composées vérifient le propriétaire des photos, réponses, envois et abonnements boutique.
  La modération d’une bio doit viser le même compte. La suppression d’une photo conserve
  la demande d’envoi en vidant uniquement sa référence. Un abonnement anonymisé conserve
  sa référence au compte boutique. Les coordonnées sont absentes ensemble ou bornées
  à ±90° et ±180°. Une position fraîche exige les deux coordonnées.
  Prévoir une [fenêtre de maintenance et un contrôle préalable](adoption.md#préparer-la-migration-017).

- La [migration 014](../../db/003_function_postgres.sql) ajoute `failed_count` aux statuts et
  remplace la fonction de planification sans argument par une fonction à deux booléens.
  Parmi les rôles d’exécution, seul `histae_maintenance` peut l’appeler.
- La [migration 015](../../db/003_function_postgres.sql) protège les décisions de découverte
  renouvelées pendant une purge et autorise l’état `retryable` après un échec du stockage.
  Les photos publiées et les durées de rétention restent inchangées.
- La [migration 016](../../db/003_function_postgres.sql) protège les abonnements et les
  marqueurs de bannissement renouvelés pendant une purge. La maintenance ignore les lignes
  verrouillées et réévalue leur échéance lors d’une passe ultérieure. Les seuils de rétention,
  les permissions et le format des compteurs restent identiques.

Les tables de protection SMS conservent les décisions et la comptabilité d’envoi. Lors d’une restauration,
conserver les tables de blocage téléphonique avec leur `PHONE_HASH_KEY`. Voir les [rôles](postgres-roles.md)
et la [politique de blocage](../features/phone-blocklist.md).

### PostGIS

Les images dev et production utilisent [PostgreSQL 18 et PostGIS](../../docker/postgres/Dockerfile).
Les versions précises et vérifications des bibliothèques sont épinglées dans l’image.
L’administrateur initialise les extensions. Après mise à niveau de l’image, utiliser le
[bootstrap en mode access](postgres-roles.md#réappliquer-les-droits-sur-un-volume-existant)
pour mettre à jour leurs définitions SQL. Une restauration contenant PostGIS exige une
image compatible. Les volumes, la version majeure et `PGDATA` doivent correspondre à la livraison.

## Exécuter le migrateur

Sur l’hôte, avec la configuration locale et les dépendances prêtes :

```bash
cargo run --locked --bin db-migrate
```

Dans Docker dev déjà démarré :

```bash
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml run --rm --no-deps migrate
```

Ajouter `-f compose.proxy.yaml` si utilisé. En production, sélectionner `.env` et
`compose.production.yaml`. Le conteneur utilise le SQL **embarqué dans son image** : reconstruire ou
charger l’image de livraison avant la migration. Voir la [procédure de mise à jour](../deployment/container-deployment.md#mise-a-jour).
Le log `postgres_migration_completed` indique `processed_count=1` à l’initialisation et
`processed_count=0` après le contrôle d’une base peuplée.

## Connexions et droits

Les connexions SQLx ont des délais de connexion, de requête et de transaction inactive.
[La configuration Rust](../../src/config/database.rs) limite chaque pool principal à 12 connexions,
en natif comme sous Compose. Une valeur de `POSTGRES_POOL_MAX` entre 1 et 11 réduit le plafond.
Une valeur absente ou vide donne 12. Les anciennes valeurs de 13 à 200 restent acceptées et
sont ramenées à 12. Toute valeur non numérique ou hors de la plage 1 à 200 est refusée.
Compose transmet `HISTAE_API_POSTGRES_POOL_MAX` à l’API sous le nom `POSTGRES_POOL_MAX`.
Les workers utilisent directement `POSTGRES_POOL_MAX`.

### Dimensionner PostgreSQL avant réplication

Le [serveur](../../docker/postgres/postgresql.conf) a 100 places dont trois réservées au superutilisateur.
Les pools ouvrent leurs connexions à la demande. Pour rester dans les 97 places ordinaires,
additionner leurs plafonds sur **tous les processus simultanés**, remplacements compris.

| Processus | Plafond par exemplaire | Détail |
| --- | ---: | --- |
| API | 16 | 12 + 4 de verrous |
| Outbox | 16 | 12 + 4 de verrous |
| Maintenance | 12 | Pool principal partagé entre les tâches |
| Synchronisation téléphonique | 2 | Borne interne |
| Migration | 1 | Le pool DDL se ferme avant l’initialisation de la clé |
| Enrôlement administrateur | 1 | Une opération séquentielle |
| Autres clients | 5 | Hypothèse pour les sessions d’exploitation, sondes et imprévus |

Avec un exemplaire de chaque tâche auxiliaire et cinq places pour les autres clients,
le pic vaut `16 × nombre d’API + 37`.

| API simultanées | Pic ordinaire | Places libres sur 97 |
| ---: | ---: | ---: |
| 1 | 53 | 44 |
| 2 | 69 | 28 |
| 3 | 85 | 12 |
| 4 | 101 | Dépassement de 4 |

```sh
# Trois API par défaut
python3 scripts/check-postgres-budget.py
# Exemple avec deux API, huit autres clients et des pools réduits
python3 scripts/check-postgres-budget.py --api 2 --api-pool 10 --worker-pool 8 --other 8
```

Le calculateur lit le fichier serveur du dépôt, sans accès à la base ni au fichier `.env`.
Un dépassement renvoie le code 1. Les options `--api-pool` et `--worker-pool` simulent des
plafonds **effectifs**, même ceux d’anciens binaires. Ajuster `--outbox`, `--maintenance`
et `--other` aux effectifs réels. Vérifier les paramètres `max_connections`,
`superuser_reserved_connections` et `reserved_connections` si la base diffère du serveur fourni.

**Mise à niveau.** Actualiser les workers et remplacer la première API avant de passer à trois.
Une ancienne API à 34 connexions et deux nouvelles à 16 demanderaient encore 103 places avec
les nouveaux workers. Vérifier la métrique `histae_postgres_pool_max_connections` sur chaque API.
À trois instances, attendre la fermeture des pools d’une instance avant de démarrer sa remplaçante.
Compter aussi toute API de charge partageant la base. Le [test local](../../tests/README.md#postgresql-isolé)
vérifie la capacité en connexions. Mesurer séparément en recette les attentes des pools, les
latences, les erreurs, les verrous et l’espace des exports par instance.

Les verrous advisory exigent des sessions PostgreSQL stables : un pooler en mode transaction ne peut pas
remplacer directement cette connexion de session.

La configuration production utilise `verify-full` et une CA PEM. Les piles dev et production séparent
`histae_admin`, `histae_migrate` et `histae_app`. Le bootstrap installe les extensions comme administrateur ;
le migrateur crée les objets applicatifs et leurs privilèges futurs. Voir [Rôles PostgreSQL](postgres-roles.md)
pour les mots de passe de rôle dans `.env`, l'installation neuve et la conversion d'une base dev existante.
Changer les variables d'initialisation sur un volume existant ne change pas ses rôles.

## Statistiques SQL

Les piles Docker dev et production préchargent `pg_stat_statements` avec `compute_query_id=auto`.
Le script d’initialisation installe l’extension dans les nouvelles bases. Sur un volume existant,
recréer PostgreSQL puis appliquer explicitement le script : l’entrypoint ne rejoue pas l’initialisation.
La [procédure et les requêtes de profilage](sql-performance.md#pg-stat-statements)
décrivent cette mise à jour. Les statistiques sont propres au serveur et à la base ; elles ne remplacent
pas les percentiles HTTP ni les observations de CPU, verrous et I/O sous charge.

<a id="sauvegarde-et-restauration"></a>

## Sauvegarde et restauration

Un volume protège contre la recréation du conteneur, pas contre la perte du disque ou sa suppression.
Ne pas copier arbitrairement les fichiers d’un PostgreSQL actif. Utiliser `pg_dump` ou une sauvegarde physique
PostgreSQL adaptée à la politique de reprise.

### Vérification locale déjà fournie

```bash
bash scripts/verify-dev-backup-restore.sh
```

Le script accepte uniquement le conteneur `histae-rust-dev-postgres-1` et la base `histae-dev` par défaut.
Il effectue un dump au format custom, restaure dans une base temporaire, compare les colonnes du schéma
public et le nombre de tables, puis supprime base temporaire et archive. Le rôle doit pouvoir créer une base.
Il choisit Docker direct ou `sudo` selon l’accès disponible.

Le message `Development backup/restore verification passed (...)` confirme cette restauration technique.
Le script ne conserve pas de sauvegarde, ne compare pas toutes les données et ne teste pas la reprise du S3,
des certificats ou des fournisseurs.

### Sauvegarde conservée

Sélectionner la pile ; exemple production depuis la racine du dépôt :

```bash
COMPOSE=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml)
umask 077
mkdir -p "$HOME/histae-backups"
backup_file="$HOME/histae-backups/postgres-$(date -u +%Y%m%dT%H%M%SZ).dump"
"${COMPOSE[@]}" exec -T postgres sh -c \
  'exec pg_dump -U "$POSTGRES_USER" -d "$POSTGRES_DB" -Fc' > "$backup_file"
```

Vérifier le code de sortie de `pg_dump` et conserver une copie chiffrée hors machine. Sauvegarder
les objets du bucket et la configuration secrète nécessaires à leur accès, ainsi que les clés
servant à relire les données PostgreSQL. Le dump contient les données et le schéma de la base
sélectionnée. Archiver séparément la procédure de restitution des rôles et certificats.

### Tester la restauration

Démarrer un serveur PostgreSQL isolé avec l’image compatible, les extensions disponibles et
les [rôles](postgres-roles.md) déjà provisionnés. Définir `RESTORE` comme la commande Compose
de cette pile isolée. Créer une base de vérification vide, puis restaurer le dump comme administrateur.
La restauration s’arrête au premier échec et conserve les propriétaires définis dans l’archive.

```bash
"${RESTORE[@]}" exec -T postgres sh -ec '
  createdb -U "$POSTGRES_USER" --template=template0 histae_restore_check
  exec pg_restore --exit-on-error --single-transaction -U "$POSTGRES_USER" -d histae_restore_check
' < "$backup_file"
```

Comparer les tables, les contraintes et les données attendues. Pour tester l’API,
la raccorder à cette base, à un Valkey isolé et à une copie privée du bucket.
Restaurer les clés correspondant aux données, garder les fournisseurs externes hors du
parcours et vérifier le migrateur, readiness et une lecture photo autorisée. Les tâches
outbox du dump restent en attente jusqu’au démarrage d’un worker.

## Supprimer les données

Pour les comptes fictifs, utiliser [la purge dev](../development/development.md#charger-des-donnees-fictives).
`db/drop_postgres.sql` est un reset manuel de `public` sur une base de test.
Il supprime notamment les objets des extensions dans ce schéma. Les rôles et les
objets S3 doivent être gérés indépendamment. Avant un reset, isoler la cible et arrêter
les consommateurs et jobs qui y écrivent. Réappliquer ensuite le
[bootstrap access](postgres-roles.md#réappliquer-les-droits-sur-un-volume-existant)
puis le migrateur.

Le [registre des tables](database-usage.md) décrit les projections et leurs dépôts Rust.
Les durées métier et effets sur les clients figurent dans le [contrat HTTP](../api/http-contract.md).
