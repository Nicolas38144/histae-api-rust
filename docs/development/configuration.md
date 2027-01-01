# Configuration de l’API

[`src/config/`](../../src/config/mod.rs) charge et valide l’environnement par binaire.
Un paramètre invalide empêche le démarrage et produit un code de configuration.
Les logs excluent les valeurs des secrets.

## Chargement et priorité

`ENV` accepte `development`, `test` ou `production`. En exécution native, une
variable déjà définie dans le processus garde la priorité sur `.env`. Lorsque
`ENV=production` est fourni au processus, l’API ne charge pas `.env` via dotenv.

Avec Compose, `--env-file .env` alimente l’interpolation. Les variables exportées dans le
shell priment sur ce fichier. En dev, `HISTAE_ENV_FILE` sélectionne le fichier injecté par
`env_file`, avec `.env` par défaut. Les blocs `environment` imposent des overrides,
et les services de production reçoivent uniquement les variables qu’ils déclarent.
Recréer les services concernés après une modification. Utiliser `config --quiet`
pour contrôler l’interpolation et garder `.env` en `0600`.

<a id="configuration-locale-minimale"></a>

## Configuration locale minimale

Créer `.env`. Générer les trois secrets indiqués avec trois appels séparés à
`openssl rand -hex 32`. Les valeurs ci-dessous visent Compose dev et un éventuel lancement
natif sur le même hôte.

```dotenv
ENV=development
JWT_SECRET=REPLACE_JWT_SECRET
PHONE_ENCRYPTION_KEY=REPLACE_PHONE_ENCRYPTION_KEY
PHONE_HASH_KEY=REPLACE_PHONE_HASH_KEY
POSTGRES_HOST=127.0.0.1
POSTGRES_PORT=5433
POSTGRES_DB=histae-dev
POSTGRES_SSLMODE=disable
RATE_LIMIT_STORE=valkey
VALKEY_ADDR=127.0.0.1:6379
VALKEY_TLS=false
SMS_PROVIDER=disabled
PUSH_PROVIDER=disabled
OBJECT_STORAGE_ENDPOINT=http://storage.histae.localhost:8333
OBJECT_STORAGE_ACCESS_KEY=histae-dev
OBJECT_STORAGE_SECRET_KEY=REPLACE_LOCAL_S3_SECRET
OBJECT_STORAGE_BUCKET=histae-photos
ADMIN_WEBAUTHN_ORIGIN=http://localhost:5173
ADMIN_WEBAUTHN_RP_ID=localhost
CORS_ORIGINS=http://localhost:5173
TRUST_PROXY=false
MAINTENANCE_MODE=disabled
```

`python3 scripts/prepare-postgres-roles-env.py .env` complète les six mots de
passe PostgreSQL et la connexion de l’API native. Les URL juridiques omises en développement utilisent des URL de test.
Voir la suite du [démarrage](development.md#démarrer-avec-compose).

## Groupes de variables

| Sujet | Variables principales | Règles |
| --- | --- | --- |
| HTTP | `PORT`, `CORS_ORIGINS`, `TRUST_PROXY` | Origines explicites ; proxies précis en production, jamais `true`. |
| JWT | `JWT_SECRET`, `JWT_ACTIVE_KID`, `JWT_PREVIOUS_KEYS`, `JWT_ACCESS_TTL`, `JWT_REFRESH_TTL` | Clés distinctes des clés téléphone ; anciens `kid` à conserver pendant la durée de validité des tokens concernés. |
| Curseur du feed | `DISCOVERY_CURSOR_KEY` ou `DISCOVERY_CURSOR_KEY_FILE` | Une seule source, 64 caractères hexadécimaux aléatoires. En production, Compose [monte le fichier](../deployment/production-secrets.md#clé-des-curseurs). En dev et test, l’absence des deux crée une clé par démarrage et par processus. |
| Téléphone | `PHONE_ENCRYPTION_KEY`, `PHONE_HASH_KEY` | Deux clés de 32 octets distinctes. Leur remplacement exige une migration des données. |
| PostgreSQL | `POSTGRES_HOST`, `POSTGRES_PORT`, `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `POSTGRES_SSLMODE`, `POSTGRES_POOL_MAX` | Pool principal limité à 12 par processus. TLS obligatoire en production. |
| Rôles PostgreSQL Docker | `POSTGRES_ADMIN_PASSWORD`, `POSTGRES_MIGRATE_PASSWORD`, `POSTGRES_APP_PASSWORD`, `POSTGRES_PHONE_SYNC_PASSWORD`, `POSTGRES_OUTBOX_PASSWORD`, `POSTGRES_MAINTENANCE_PASSWORD` | Six secrets hexadécimaux de 64 caractères distincts en production ; Compose fournit le bon rôle et `POSTGRES_PASSWORD` à chaque service. |
| Pool API Docker | `HISTAE_API_POSTGRES_POOL_MAX` | Défaut et plafond effectif de 12. Compose transmet la valeur à l’API dans `POSTGRES_POOL_MAX`. Voir le [budget par processus](../database/database.md#dimensionner-postgresql-avant-réplication) avant toute réplication. |
| Timeouts SQL | `POSTGRES_CONNECT_TIMEOUT`, `POSTGRES_IDLE_TIMEOUT`, `POSTGRES_STATEMENT_TIMEOUT`, `POSTGRES_IDLE_TRANSACTION_TIMEOUT` | Défauts : `5s`, `30s`, `15s`, `30s`. |
| Valkey | `RATE_LIMIT_STORE`, `VALKEY_ADDR`, `VALKEY_PASSWORD`, `VALKEY_DB`, `VALKEY_TLS`, `VALKEY_CONNECT_TIMEOUT`, `VALKEY_COMMAND_TIMEOUT` | En production, `RATE_LIMIT_STORE=valkey` active la limitation distribuée avec TLS et mot de passe. Adresse `hôte:port`, sans schéma. |
| S3 | `OBJECT_STORAGE_ENDPOINT`, `OBJECT_STORAGE_REGION`, `OBJECT_STORAGE_BUCKET`, `OBJECT_STORAGE_ACCESS_KEY`, `OBJECT_STORAGE_SECRET_KEY`, `OBJECT_STORAGE_FORCE_PATH_STYLE` | HTTPS et clés explicites en production ; nom accessible aux serveurs et clients pour les URLs signées. |
| OTP | `SMS_PROVIDER`, `SWEEGO_API_KEY`, `SWEEGO_SMS_SENDER_ID`, `SWEEGO_SMS_REGION`, `SWEEGO_API_URL`, `SWEEGO_TIMEOUT`, `OTP_TTL`, `OTP_RESEND_COOLDOWN`, `SWEEGO_WEBHOOK_SECRET` | Sweego obligatoire en production ; région `FR`. Renvoi : 60 s par défaut, entre 60 et 300 s et au plus `OTP_TTL`. Le worker outbox nécessite les mêmes clés téléphone/Sweego que l’API. Secret de webhook fourni par Sweego, distinct de la clé API. |
| Challenge OTP mobile | `MOBILE_OTP_REQUIRE_CHALLENGE` | Toujours obligatoire en production. En développement et en test, `true` active le contrat de production. La valeur par défaut hors production est `false`. |
| Revue Google Play | `GOOGLE_PLAY_REVIEW_ENABLED`, `GOOGLE_PLAY_REVIEW_PHONE_NUMBER`, `GOOGLE_PLAY_REVIEW_OTP`, `GOOGLE_PLAY_REVIEW_EXPIRES_AT` | Désactivée par défaut. Compte mobile distinct, numéro fictif `+3363998XXXX`, code secret de six chiffres et date de fin RFC 3339 avec fuseau obligatoire à l’activation. [Préparation et sécurité](../features/google-play-review.md). |
| Durées de localisation | `LOCATION_FRESHNESS_TTL`, `DISCOVERY_LOCATION_TTL`, `DISCOVERY_LOCATION_RETENTION_TTL` | `1h`, `24h`, `24h` par défaut. Les durées sont positives, en secondes entières, et vérifient fraîcheur ≤ découverte ≤ conservation ≤ 24 h. L’API et la maintenance doivent recevoir les mêmes valeurs. |
| AdMob | `ADVERTISING_PROVIDER`, `ADMOB_ANDROID_REWARDED_AD_UNIT`, `ADMOB_IOS_REWARDED_AD_UNIT`, `ADMOB_REWARD_ITEM` | `disabled` par défaut ou `admob` ; deux unités de récompense obligatoires si activé, unités Google de test refusées en production ; libellé `continuation_credit` par défaut. [Guide](../features/continuation-and-rewards.md). |
| AdMob dans le feed | `ADMOB_ANDROID_NATIVE_FEED_AD_UNIT`, `ADMOB_IOS_NATIVE_FEED_AD_UNIT` | Avec `ADVERTISING_PROVIDER=admob`, une unité native peut être renseignée par plateforme. Les unités natives doivent être distinctes entre elles et des unités de récompense. Les unités de test sont refusées en production. Laisser les deux champs vides pour proposer uniquement les vidéos récompensées. |
| Push | `PUSH_PROVIDER`, `FIREBASE_PROJECT_ID`, `FIREBASE_CLIENT_EMAIL`, `FIREBASE_PRIVATE_KEY`, `FIREBASE_TOKEN_URI`, `PUSH_TIMEOUT` | `disabled` ou `fcm` ; compte de service complet pour FCM. |
| Protection SMS | `SMS_MAX_GLOBAL_HOUR`, `SMS_MAX_GLOBAL_DAY`, `SMS_MAX_PER_PHONE_HOUR`, `SMS_MAX_PER_PHONE_DAY`, `SMS_ALERT_SPIKE_5M`, `SMS_SENDING_SUSPENDED` | Défauts : 100/heure et 500/24 h au total, 5/heure et 10/24 h par numéro, pic à 20 tentatives/5 min, arrêt `false`. Comptabilité PostgreSQL partagée et durable ; [guide](../features/sms-safety.md). |
| Admin | `ADMIN_WEBAUTHN_ORIGIN`, `ADMIN_WEBAUTHN_RP_ID`, `ADMIN_WEBAUTHN_RP_NAME`, `ADMIN_SESSION_IDLE_TTL`, `ADMIN_SESSION_ABSOLUTE_TTL`, `ADMIN_RECENT_AUTH_TTL` | Voir [Administration](../features/administration.md) ; HTTPS en production. |
| Enrôlement | `ADMIN_WEBAUTHN_CHALLENGE_TTL`, `ADMIN_WEBAUTHN_BOOTSTRAP_TTL` | Défauts : `5m` et `15m`, usage unique. |
| Maintenance/export | `MAINTENANCE_MODE`, `MATCH_MAINTENANCE_BATCH_SIZE`, `MATCH_MAINTENANCE_MAX_BATCHES`, `OUTBOX_PURGE_BATCH_SIZE`, `OUTBOX_PURGE_MAX_BATCHES`, `DATA_EXPORT_PAGE_SIZE`, `DATA_EXPORT_MAX_BYTES`, `DATA_EXPORT_MAX_CONCURRENCY`, `DATA_EXPORT_SPOOL_DIR`, `DATA_EXPORT_SPOOL_BYTES`, `DATA_EXPORT_PREPARE_TIMEOUT`, `DATA_EXPORT_INCLUDE_PHOTO`, `DATA_EXPORT_DOWNLOAD_TIMEOUT` | Traitements bornés. Voir [stockage des exports](../features/privacy-and-photo-security.md#exports). |
| Codec photo | `PHOTO_CODEC_SOCKET` | Socket Unix absolu fourni par Compose et obligatoire pour l’API de production. Un lancement natif de développement peut utiliser le codec local. |
| Effacement | `ACCOUNT_DELETION_TOKEN_TTL` | Défaut `10m`, jeton à usage unique ; workflow asynchrone. |
| Métriques | `METRICS_ENABLED`, `METRICS_HOST`, `METRICS_PORT`, `METRICS_TOKEN` | Listener privé, port `9091` ; token distinct d’au moins 32 octets. La pile dev active la collecte ; préparer les secrets avec `bash scripts/prepare-observability-secrets.sh`. |

Les limites dédiées `RATE_LIMIT_*` possèdent une variable de fenêtre suffixée `_WINDOW`.
Le [contrat HTTP](../api/http-contract.md#erreurs-et-limites-de-debit) décrit les quotas et codes publics.
Les durées utilisent une unité, par exemple `5s`, `1m` ou `8h`.


### Documents juridiques

En production, les quatre URL de base sont obligatoires en HTTPS.

```dotenv
TERMS_OF_SERVICE_URL=https://www.histae.com/fr/legal/terms-of-use/
PRIVACY_POLICY_URL=https://www.histae.com/fr/legal/privacy-policy/
SENSITIVE_DATA_CONSENT_URL=https://www.histae.com/fr/legal/sensitive-data-consent/
LOCATION_CONSENT_URL=https://www.histae.com/fr/legal/location-consent/
```

Les URL traduites restent facultatives, voir [Internationalisation](../api/internationalization.md#documents-et-consentements).
Depuis 007, PostgreSQL est la seule source des versions, dates et références
de validation. Depuis [012](../database/legal-content-012.md), les textes sont
également en base. Les adresses de base servent encore aux versions historiques
sans empreinte. Les éditions archivées possèdent une URL immuable par langue.
Les fiches de l’interface d’administration et les historiques utilisent les lectures SQL de la migration 013.
Aucune variable de version, de date ou d’empreinte n’est à ajouter. Voir la
[configuration des clients](../deployment/integration.md#repères-par-client).

### TLS et variables Compose

`POSTGRES_SSLMODE=disable` désactive TLS hors production. Le mode pris en charge
pour les autres valeurs est VerifyFull. Utiliser `verify-full` pour rendre ce choix explicite.
`NODE_EXTRA_CA_CERTS` fournit la CA PEM aux clients Rust PostgreSQL et Valkey. Le
[manifest de production](../../compose.production.yaml) monte ce fichier à
`/run/secrets/postgres_ca`.

`HISTAE_API_IMAGE`, `HISTAE_POSTGRES_IMAGE`, `HISTAE_ENV_FILE`,
`HISTAE_API_BIND_IP`, `HISTAE_API_HOST_PORT`, `HISTAE_API_DNS_SERVER`,
`HISTAE_BACKEND_NETWORK`, `HISTAE_EDGE_NETWORK` et `HISTAE_STORAGE_HOST`
servent à l’orchestration Compose.

### Achats, session web et synchronisation SMS

Les variables Apple/Google et le TLS du vérificateur sont détaillés dans le
[guide des stores](../features/store-billing.md#configuration-et-activation).
`WEB_ACCOUNT_ORIGIN` est indépendante de leur activation. Elle désigne une origine
exacte, sans chemin, identifiant, query ou fragment, en HTTPS en production.

`phone-blocklist-sync` charge sa connexion via le rôle `histae_phone_sync` avec
`POSTGRES_PHONE_SYNC_PASSWORD` dans Compose. Il reçoit la même `PHONE_HASH_KEY`
que l’API, sans les identifiants Sweego. Voir [le job](../features/phone-blocklist.md).

## Vérifier une configuration

```bash
cargo run --locked --bin api -- --check-config
MAINTENANCE_MODE=worker cargo run --locked --bin outbox -- --check-config
MAINTENANCE_MODE=worker cargo run --locked --bin maintenance -- --check-config
```

Ces commandes valident la configuration chargée. En production, la vérification de l’API exige
des chemins absolus pour `DATA_EXPORT_SPOOL_DIR` et `PHOTO_CODEC_SOCKET`. L’accès au
répertoire et la disponibilité du codec restent à vérifier au démarrage. Tester la connectivité et les fournisseurs
sur [une pile démarrée](../../tests/README.md#vérifications-sur-une-pile-démarrée).
