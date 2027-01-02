# Secrets et certificats de production

Sur l’hôte, garder `.env` en `0600` et `.secrets/` en `0700`. Dans Compose, `.env` sert
à l’interpolation. Les [services](../../compose.production.yaml) reçoivent uniquement leurs
variables et fichiers déclarés. Valider le rendu avec `docker compose … config --quiet`.
Les clés et identifiants réels sont à conserver dans un gestionnaire de secrets.

| Secret ou fichier | Préparation et usage |
| --- | --- |
| `JWT_SECRET`, `PHONE_ENCRYPTION_KEY`, `PHONE_HASH_KEY` | Trois secrets distincts. Voir [Configuration](../development/configuration.md#groupes-de-variables). La rotation des clés téléphone demande une migration des données. |
| `.secrets/discovery_cursor_key` | Clé dédiée à la pagination du feed, [à générer avant la première bascule](#clé-des-curseurs). |
| `POSTGRES_*_PASSWORD` | Six valeurs indépendantes. [Préparateur et rôles](../database/postgres-roles.md#mots-de-passe-dans-le-fichier-denvironnement). |
| `VALKEY_PASSWORD` | Mot de passe propre à Valkey, commun au serveur et à ses clients autorisés. |
| Clés S3 `OBJECT_STORAGE_ACCESS_KEY` et `OBJECT_STORAGE_SECRET_KEY` | Identité applicative RustFS avec droits bornés au bucket. Conserver les valeurs du `.env` pendant la migration. |
| `.secrets/rustfs/root-access-key` et `root-secret-key` | Identité racine distincte, lue par RustFS et le bootstrap uniquement. |
| Sweego, FCM, Apple, Google | [SMS](../features/sms-safety.md), [push](../features/push-notifications.md) et [stores](../features/store-billing.md#configuration-et-activation). Les clés privées des stores sont réservées au vérificateur. |
| Fichiers de supervision | `bash scripts/prepare-observability-secrets.sh` prépare token et mot de passe de secours. [Supervision](../operations/observability.md). |

Pour une première installation, préparer dans `.env` le nom de base `POSTGRES_DB`,
le domaine `HISTAE_STORAGE_HOST`, `OBJECT_STORAGE_BUCKET` et les clés S3. Générer chaque
secret local avec un appel distinct à `openssl rand -hex 32`. Lancer le préparateur des rôles
pour créer les six secrets PostgreSQL. Pour les SMS, configurer `SMS_PROVIDER=sweego`,
`SWEEGO_API_KEY` et `SWEEGO_SMS_SENDER_ID`. Renseigner `ADMIN_WEBAUTHN_ORIGIN` et les
[URL juridiques](../development/configuration.md#documents-juridiques).
Compose fixe les hôtes et les modes TLS des dépendances.

## Clé des curseurs

Avant le premier déploiement, exécuter une seule fois depuis la racine du dépôt. La commande refuse d’écraser un fichier existant et suppose le mapping UID/GID du Compose fourni.

```bash
sudo sh -ec '
  umask 077
  mkdir -p .secrets
  set -C
  openssl rand -hex 32 > .secrets/discovery_cursor_key
  chown root:1000 .secrets/discovery_cursor_key
  chmod 0440 .secrets/discovery_cursor_key
'
```

Compose définit `DISCOVERY_CURSOR_KEY_FILE=/run/secrets/discovery_cursor_key` pour l’API uniquement. Ne rien ajouter au `.env` de cette pile. Hors Compose, fournir le fichier ou `DISCOVERY_CURSOR_KEY` directement. Utiliser une valeur indépendante de toutes les autres clés et identique sur chaque réplique. Le processus refuse une clé absente en production, une double configuration ou une valeur invalide.

La première bascule et chaque rotation de cette clé invalident les curseurs encore en circulation (15 minutes au maximum). Remplacer le fichier puis recréer ensemble les instances HTTP. En cas de `400 invalid_cursor`, reprendre la pagination sans curseur. Les sessions restent valides. La rotation JWT n’exige plus de changement de clé de découverte.

En production, les clés JWT, téléphone et le token de métriques activé refusent les exemples commençant par `REPLACE_` et les valeurs contenant moins de huit octets distincts après normalisation. La clé de découverte exige douze octets distincts. Ces contrôles ne prouvent pas le caractère aléatoire. En cas de rejet d’une clé téléphone existante, préparer une migration dédiée avant toute rotation.

## TLS interne

Faire émettre deux certificats serveur par une CA privée, avec les SAN DNS `postgres` et
`redis`. Installer `server.crt` et `server.key` dans `.secrets/postgres/` et
`.secrets/redis/` respectivement. Placer la CA publique dans `.secrets/postgres/ca.crt`.
Les clients PostgreSQL et Valkey de production utilisent cette CA et valident le nom du serveur.
Le service `valkey` utilise l’alias DNS privé `redis` pour cette validation.
Garder la clé privée de la CA hors de l’hôte de service.

Les dossiers bind-mountés doivent être traversables par l’utilisateur du conteneur. Utiliser
`0644` pour les certificats publics et `0640` pour les clés privées détenues par root avec
le groupe du service. Déterminer le groupe effectif de PostgreSQL et Valkey dans l’image
déployée. Pour PostgreSQL une clé détenue par son utilisateur en `0600` convient aussi.
Restreindre le dossier parent `.secrets/` sur l’hôte.

```bash
openssl verify -CAfile .secrets/postgres/ca.crt -verify_hostname postgres .secrets/postgres/server.crt
openssl verify -CAfile .secrets/postgres/ca.crt -verify_hostname redis .secrets/redis/server.crt
```

Le service `store-verifier` utilise une CA dédiée et un certificat `DNS:store-verifier`.
Le [script local](../../scripts/prepare-store-verifier-tls.sh) crée les fichiers d’une installation
neuve et refuse un répertoire existant.

```bash
bash scripts/prepare-store-verifier-tls.sh
```

Installer `ca.crt`, `server.crt` et `server.key` dans `.secrets/store-verifier/`.
La clé serveur doit être lisible par l’UID 1000, par exemple `root:1000` en `0640`.
Les conteneurs clients montent le certificat de CA. Le contrôle de santé utilise le SAN
du certificat serveur, y compris si les deux fournisseurs d’achats sont désactivés.
Planifier la rotation avant expiration. Lors d’un changement de CA, distribuer d’abord les
ancres nécessaires aux clients pour couvrir le basculement.

## TLS et identité S3

Installer la chaîne de certificats HTTPS et la clé correspondant à `HISTAE_STORAGE_HOST`
dans `.secrets/storage-gateway/server.crt` et `.secrets/storage-gateway/server.key`.
Les deux passerelles Caddy lisent ces fichiers. Leur UID/GID est `101:101`. Utiliser
`root:101` en `0640` pour la clé et `0644` pour la chaîne publique. Prévoir le
renouvellement et le rechargement des deux passerelles.

Si le certificat est copié depuis le répertoire d’un gestionnaire de certificats, son renouvellement
ne remplace pas les copies montées. Après une émission réussie, réinstaller la chaîne et la clé,
rétablir les permissions, puis recharger ou recréer `storage-internal` et `storage-gateway`.
Vérifier la lecture d’un objet depuis l’API et l’ouverture d’une URL présignée depuis un client.
Conserver les URL signées hors des journaux de diagnostic.

Les deux passerelles Caddy joignent RustFS sur le réseau interne `storage-backend`.
La passerelle publique accepte les lectures présignées de `profile-photos/`. La passerelle
interne transmet les opérations `HEAD`, `PUT` et `DELETE` du bucket configuré.
Pour les exports avec photo, elle transmet aussi les requêtes `GET` sous
`profile-photos/` avec un en-tête `Authorization` de type AWS SigV4.
RustFS vérifie la signature et les droits. Les lectures anonymes et le listage du bucket
restent interdits sur cette passerelle.

## Initialiser le bucket privé

La pile prépare le bucket avec `rustfs-init`, qui applique une politique privée et une identité
applicative bornée au bucket. La vérification `storage-init` utilise cette identité via la
passerelle interne HTTPS. La console RustFS est désactivée et son port S3 reste privé.

Les clés racine sont générées une seule fois sous `.secrets/rustfs/`. Préserver et sauvegarder
ce couple avec le volume RustFS. Le script refuse un couple partiel. Le compte applicatif
conserve les valeurs `OBJECT_STORAGE_ACCESS_KEY` et `OBJECT_STORAGE_SECRET_KEY` du `.env`.

```bash
sudo python3 scripts/prepare-rustfs-secrets.py .secrets
```

Sur une installation neuve, le démarrage ordinaire exécute les deux services d’initialisation.
