# Rôles PostgreSQL

[Index](../README.md) · [Configuration](../development/configuration.md) · [Déploiement](../deployment/container-deployment.md)

Les rôles PostgreSQL sont indépendants des rôles métier `user`, `admin` et `superadmin` de Histae.

| Rôle PostgreSQL | Services | Permissions |
| --- | --- | --- |
| `histae_admin` | PostgreSQL et administration manuelle | Superuser ; initialise les rôles et les extensions |
| `histae_migrate` | `migrate` | Propriétaire du schéma `public` et des objets applicatifs ; aucun privilège superuser, création de base ou de rôle |
| `histae_phone_sync` | `phone-blocklist-sync` | Lecture des quatre tables de politique ; insertion des empreintes et mise à jour des observations et statuts ; aucun accès aux comptes ou aux décisions manuelles |
| `histae_app` | API | DML applicatif, séquences et fonctions métier |
| `histae_outbox` | Outbox de production | Traitement de la file et accès ciblés pour les photos, les SMS, les notifications push, les achats et les effacements déjà acceptés |
| `histae_maintenance` | Maintenance dev et production | Échéances de conversations, rappels et nettoyage photo. La rétention et la planification des réconciliations passent par des fonctions SQL bornées |

Le migrateur crée les tables et fonctions ; leurs privilèges par défaut donnent les accès nécessaires à
l'application, y compris pour les futurs objets. Les objets des extensions restent possédés par
l'administrateur. `spatial_ref_sys` est accessible en lecture seulement. L'application n'a aucun droit
`CREATE`, `TEMPORARY`, `TRUNCATE`, `TRIGGER` ou `REFERENCES`, ni appartenance aux rôles privilégiés.
Les rôles des jobs reçoivent des droits explicites dans le schéma initial. Les fonctions
`SECURITY DEFINER` accessibles aux jobs vérifient la portée des opérations, utilisent un
`search_path` fixe et réservent leur exécution aux rôles concernés. Le développement natif et
Compose dev continuent à utiliser `histae_app` pour les jobs.

Cette séparation limite les capacités SQL du processus applicatif. Les autorisations entre utilisateurs
restent vérifiées par l'API ; `histae_app` dispose des données nécessaires à tous ses parcours métier.

## Mots de passe dans le fichier d'environnement

Le fichier `.env` de production contient six mots de passe indépendants.

```dotenv
POSTGRES_ADMIN_PASSWORD=<64-caracteres-hexadecimaux-aleatoires>
POSTGRES_MIGRATE_PASSWORD=<64-autres-caracteres-hexadecimaux-aleatoires>
POSTGRES_APP_PASSWORD=<64-autres-caracteres-hexadecimaux-aleatoires>
POSTGRES_PHONE_SYNC_PASSWORD=<64-autres-caracteres-hexadecimaux-aleatoires>
POSTGRES_OUTBOX_PASSWORD=<64-autres-caracteres-hexadecimaux-aleatoires>
POSTGRES_MAINTENANCE_PASSWORD=<64-autres-caracteres-hexadecimaux-aleatoires>
```

Chaque valeur doit être différente, générée avec 32 octets aléatoires. Pour préparer le fichier sans
afficher les secrets ni remplacer ceux déjà configurés :

```bash
python3 scripts/prepare-postgres-roles-env.py .env
```

Le fichier doit déjà exister. Le script conserve les autres réglages, remplace les placeholders de mots
de passe PostgreSQL, refuse les doublons ou valeurs invalides et écrit le fichier en `0600`.
Il configure aussi l'accès natif avec `POSTGRES_USER=histae_app` et
`POSTGRES_PASSWORD=${POSTGRES_APP_PASSWORD}`.

En production, chaque client reçoit son propre identifiant sous `POSTGRES_USER` et son mot de passe
sous `POSTGRES_PASSWORD`. PostgreSQL reçoit les six mots de passe pour l’initialisation du cluster.
Compose lit `.env` sur l’hôte et injecte uniquement les variables déclarées par service. En
développement, Compose et les binaires natifs peuvent charger le fichier d’environnement partagé.

Le fichier réel est ignoré par Git et exclu des images. Conserver ses permissions en `0600` et
utiliser `docker compose config --quiet` pour valider la configuration.

## Installation neuve

L'entrypoint PostgreSQL exécute [init-roles.sh](../../docker/postgres/init-roles.sh) uniquement sur un volume
vide. Il applique [000_bootstrap_postgres.sql](../../db/000_bootstrap_postgres.sql) comme administrateur.
Le mode `install` crée les rôles, prépare les extensions et attribue les permissions.
Le mode `access` rétablit les permissions après un `DROP SCHEMA`. Il prépare les rôles de synchronisation
et de jobs si nécessaire. Un mot de passe explicitement fourni active la connexion du rôle correspondant.
Le bootstrap refuse les rôles de jobs privilégiés ou membres d’un autre rôle.

Le schéma [001_schema_postgres.sql](../../db/001_schema_postgres.sql) est ensuite exécuté par le migrateur
limité. Fusionner ces deux étapes imposerait au migrateur les droits d'administration du cluster ;
les commandes psql du bootstrap ne sont pas compatibles avec l'exécution SQLx du schéma.
Les mots de passe sont lus par psql via son environnement, jamais ses arguments ; les diagnostics SQL
du bootstrap sont masqués pour éviter d'exposer un mot de passe interpolé.
Le service `migrate` installe ensuite le schéma et le catalogue avec `histae_migrate`, avant le démarrage de
l'API et de l'outbox. Aucun compte fictif n'est créé.

Pour démarrer une installation neuve, suivre [Développement](../development/development.md)
ou [Production](../deployment/container-deployment.md#production). Les six mots de passe
sont préparés avec la même commande. En développement, l’outbox utilise `histae_app`.
La maintenance utilise `histae_maintenance` avec `POSTGRES_MAINTENANCE_PASSWORD`.
La migration 014 réserve la planification des achats à ce rôle parmi les clients applicatifs.
Sur un volume dev plus ancien, préparer les mots de passe, recréer le conteneur PostgreSQL
en conservant le volume puis [réappliquer les droits](#réappliquer-les-droits-sur-un-volume-existant)
avec le tableau de commandes `DEV` du guide local à la place de `PROD`.
L’entrypoint d’initialisation se limite aux volumes neufs.

## Exécution native et tests

L'API native utilise `histae_app` grâce aux valeurs préparées dans `.env`. Pour migrer avec le bon compte,
utiliser le service dédié, même lorsque l'API est exécutée sur l'hôte :

```bash
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml run --rm --no-deps migrate
```

Les fixtures des tests d'intégration existants créent des schémas ou bases temporaires : elles nécessitent
des identifiants administrateur de **développement**, distincts de ceux de l'API. Ne pas élargir les droits
de `histae_app` pour les faire passer. Le test dédié ci-dessous vérifie directement le rôle applicatif.

<a id="verifier-la-separation"></a>

## Vérifier la séparation

Avec les images PostgreSQL et API compilées localement :

```bash
sudo bash scripts/verify-postgres-roles.sh
```

`HISTAE_POSTGRES_IMAGE` et `HISTAE_API_IMAGE` permettent de sélectionner les images de la livraison.
Le script crée un PostgreSQL sans réseau externe et sans volume persistant, utilise le vrai migrateur
deux fois, puis vérifie les droits présents et futurs, les refus DDL et inter-rôles, PostGIS, les
triggers et l’effacement. Il vérifie aussi un reset de schéma suivi du rétablissement des permissions et
d'une nouvelle migration. Cette reprise réactive le rôle de maintenance après un passage en
`NOLOGIN` sans mot de passe, comme sur une ancienne base dev. Il supprime son conteneur et ses fichiers temporaires, même après échec.
Il ne teste pas TLS ni l'ensemble des routes HTTP ou fournisseurs ; ces validations restent requises
sur la livraison réelle. Il n'accède pas à la base dev en service.

Le script `verify-continuation-postgres.py` exécute également les refus inter-rôles. Ses fixtures
utilisent les rôles dédiés pour tester l’effacement, les rappels push, les achats et le contrôle
des envois SMS. L’option `--native-maintenance target/debug/maintenance` lance le binaire compilé
localement avec les seuls paramètres du job. Il vérifie aussi la poursuite des autres tâches
quand le droit de planifier les achats est temporairement retiré.

### Contrôle sur la pile déployée

Dans Compose, une API doit annoncer `histae_app` et le migrateur `histae_migrate` sans afficher de mot de passe :

```bash
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml exec -T api printenv POSTGRES_USER
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml exec -T postgres \
  psql -X -U histae_admin -d histae-dev -c \
  "SELECT rolname, rolsuper, rolcreatedb, rolcreaterole FROM pg_roles WHERE rolname LIKE 'histae_%'"
```

En production, sélectionner ses manifests/env et remplacer `histae-dev` par la base configurée.
La rotation des mots de passe nécessite des commandes SQL coordonnées puis la recréation des clients ;
le préparateur de `.env` conserve les mots de passe existants et ne réalise pas une rotation SQL.


## Réappliquer les droits sur un volume existant

Le mode `access` concerne un cluster déjà séparé avec `histae_admin`, `histae_migrate`
et `histae_app`. Préparer une sauvegarde et vérifier que le conteneur PostgreSQL porte
les variables `HISTAE_BOOTSTRAP_*_PASSWORD` correspondant à la configuration en service.
Lorsque `.env` a été modifié, les variables du conteneur restent anciennes jusqu’à sa recréation.
Pour une base avec un rôle unique, préparer une conversion explicite sur une copie.

Avec `PROD` défini comme dans le [déploiement](../deployment/container-deployment.md#production),
exécuter le bootstrap en tant qu’administrateur PostgreSQL.

```bash
"${PROD[@]}" exec -T postgres sh -ec '
  psql -X -v ON_ERROR_STOP=1 -v bootstrap_mode=access -U "$POSTGRES_USER" -d "$POSTGRES_DB" >/dev/null 2>&1
' <<'SQL'
SET log_statement = 'none';
SET log_min_error_statement = 'panic';
\getenv phone_sync_password HISTAE_BOOTSTRAP_PHONE_SYNC_PASSWORD
\getenv outbox_password HISTAE_BOOTSTRAP_OUTBOX_PASSWORD
\getenv maintenance_password HISTAE_BOOTSTRAP_MAINTENANCE_PASSWORD
\i /etc/histae/db/000_bootstrap_postgres.sql
SQL
```

Ce mode rétablit les droits et met à niveau les extensions. Il active les rôles de jobs
pour lesquels un mot de passe non vide est fourni. Vérifier le code de sortie. Les commandes
de bootstrap masquent les diagnostics susceptibles de contenir les valeurs interpolées.
Recréer les clients concernés si les paramètres de connexion ont changé.
