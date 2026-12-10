# Secrets et certificats de production

Sur l’hôte, garder `.env` en `0600` et `.secrets/` en `0700`. Dans Compose, `.env` sert
à l’interpolation. Les [services](../../compose.production.yaml) reçoivent uniquement leurs
variables et fichiers déclarés. Valider le rendu avec `docker compose … config --quiet`.
Les clés et identifiants réels sont à conserver dans un gestionnaire de secrets.

| Secret ou fichier | Préparation et usage |
| --- | --- |
| `JWT_SECRET`, `PHONE_ENCRYPTION_KEY`, `PHONE_HASH_KEY` | Trois secrets distincts. Voir [Configuration](../development/configuration.md#groupes-de-variables). La rotation des clés téléphone demande une migration des données. |
| `POSTGRES_*_PASSWORD` | Six valeurs indépendantes. [Préparateur et rôles](../database/postgres-roles.md#mots-de-passe-dans-le-fichier-denvironnement). |
| `VALKEY_PASSWORD` | Mot de passe propre à Valkey, commun au serveur et à ses clients autorisés. |
| Clés S3 et `.secrets/seaweedfs/s3.json` | Même identité d’exécution dans `.env` et SeaweedFS. Droits bornés au bucket. |
| Sweego, FCM, Apple, Google | [SMS](../features/sms-safety.md), [push](../features/push-notifications.md) et [stores](../features/store-billing.md#configuration-et-activation). Les clés privées des stores sont réservées au vérificateur. |
| Fichiers de supervision | `bash scripts/prepare-observability-secrets.sh` prépare token et mot de passe de secours. [Supervision](../operations/observability.md). |

Pour une première installation, préparer dans `.env` le nom de base `POSTGRES_DB`,
le domaine `HISTAE_STORAGE_HOST`, `OBJECT_STORAGE_BUCKET` et les clés S3. Générer chaque
secret local avec un appel distinct à `openssl rand -hex 32`. Lancer le préparateur des rôles
pour créer les six secrets PostgreSQL. Pour les SMS, configurer `SMS_PROVIDER=sweego`,
`SWEEGO_API_KEY` et `SWEEGO_SMS_SENDER_ID`. Renseigner `ADMIN_WEBAUTHN_ORIGIN` et les
[versions et URL juridiques](../development/configuration.md#documents-juridiques).
Compose fixe les hôtes et les modes TLS des dépendances.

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

Configurer l’identité d’exécution dans `.secrets/seaweedfs/s3.json`. Remplacer les clés
d’exemple et le nom du bucket par les valeurs de `.env`.

```json
{
  "identities": [{
    "name": "histae",
    "credentials": [{
      "accessKey": "REPLACE_OBJECT_STORAGE_ACCESS_KEY",
      "secretKey": "REPLACE_OBJECT_STORAGE_SECRET_KEY"
    }],
    "actions": ["Read:histae-photos", "Write:histae-photos"]
  }]
}
```

Le JSON doit être lisible par SeaweedFS sous son montage de secret. Le fichier sur l’hôte peut
être en `0444` sous les dossiers privés `.secrets/` et `.secrets/seaweedfs/` en `0700`.
Pour changer les clés, coordonner le JSON de SeaweedFS et l’environnement des consommateurs.

## Initialiser le bucket privé

Sur un volume neuf, ajouter temporairement une seconde identité dans `s3.json` avec des clés
distinctes et `Read:<bucket>`, `Admin:<bucket>`. Démarrer le stockage après avoir
préparé les réseaux et images du [déploiement](container-deployment.md#production).
Injecter les clés temporaires par l’environnement, à partir du terminal Docker autorisé.

```bash
PROD=(docker compose --env-file .env -f compose.yaml -f compose.production.yaml)
"${PROD[@]}" build api
"${PROD[@]}" up -d --wait --force-recreate object-storage storage-internal
(
  read -rs -p 'Clé d’accès S3 temporaire : ' OBJECT_STORAGE_ACCESS_KEY && printf '\n' &&
  read -rs -p 'Clé secrète S3 temporaire : ' OBJECT_STORAGE_SECRET_KEY && printf '\n' &&
  export OBJECT_STORAGE_ACCESS_KEY OBJECT_STORAGE_SECRET_KEY &&
  "${PROD[@]}" run --rm --no-deps -e OBJECT_STORAGE_ACCESS_KEY -e OBJECT_STORAGE_SECRET_KEY storage-init --create
)
```

Retirer l’identité temporaire dès la fin de la tentative, y compris en cas d’échec.
Recréer SeaweedFS puis vérifier le bucket avec l’identité d’exécution.

```bash
"${PROD[@]}" up -d --wait --force-recreate object-storage
"${PROD[@]}" run --rm --no-deps storage-init
```
