# Configuration

[Index](../README.md) · [Développement](development.md) · [Déploiement](../deployment/container-deployment.md)

La référence exécutée est [AppConfig](../../src/config/loader.rs), complétée par les
[validateurs](../../src/config/validation.rs). Une valeur invalide empêche le démarrage avec un code normalisé ;
les valeurs et secrets ne sont pas recopiés dans les logs.

## Chargement et priorité

### Binaires Rust sur l’hôte

Les binaires locaux lisent l’environnement du processus et peuvent charger `.env` avec `dotenvy`
en développement. Une variable déjà définie garde la priorité. Pour une exécution native avec
`ENV=production`, fournir directement les variables déclarées pour le service dans
[compose.production.yaml](../../compose.production.yaml).

`ENV` est obligatoire et accepte `development`, `production` et `test`. `ENV=development` derrière
un domaine HTTPS reste du développement, avec ses règles et fournisseurs configurés pour ce mode.

### Docker Compose

| Mécanisme | Effet |
| --- | --- |
| `--env-file .env` | Fournit les valeurs d’interpolation `${…}` des manifests. |
| `env_file: ${HISTAE_ENV_FILE:-.env}` | Injecte le fichier choisi dans les conteneurs applicatifs en développement. |
| `environment:` d’un service | Déclare les variables injectées par service en production. |

Les variables exportées du terminal peuvent remplacer les valeurs d’interpolation.
Les deux piles utilisent le fichier **`.env`** : `compose.dev.yaml` impose `ENV=development` et
`compose.production.yaml` impose `ENV=production`. Les valeurs de chaque machine doivent correspondre à
son usage (fournisseurs, domaines, certificats et secrets). En production, `.env` sert à
l’interpolation Compose. Le dashboard et le reverse proxy ont leurs
propres fichiers d'environnement. Utiliser `--env-file .env` dans toutes les commandes de l'API.

Les fichiers `.env`, `.env.*` et `.secrets/` sont ignorés par Git. Les garder en `0600`.
Les overrides dev/production sélectionnent le rôle PostgreSQL
et retirent les mots de passe des autres rôles de l'environnement applicatif.
Voir [Rôles PostgreSQL](../database/postgres-roles.md).

Après une modification, recréer les conteneurs concernés : `restart` ne recharge pas leur environnement.
Valider sans afficher les secrets avec `docker compose … config --quiet`.

<a id="configuration-locale-minimale"></a>

## Configuration locale minimale

Créer `.env` et remplacer les secrets applicatifs par des valeurs distinctes ; le préparateur génère
séparément les mots de passe de rôle PostgreSQL.
Pour chaque valeur, `openssl rand -hex 32` produit 32 octets encodés en hexadécimal. Les clés téléphone
acceptent ce format de 64 caractères ; `JWT_SECRET` exige au moins 32 octets.

```dotenv
ENV=development
PORT=8080
HISTAE_ENV_FILE=.env
HISTAE_BACKEND_NETWORK=histae-backend
HISTAE_API_BIND_IP=127.0.0.1
HISTAE_API_HOST_PORT=8080

JWT_SECRET=REPLACE_JWT_SECRET
PHONE_ENCRYPTION_KEY=REPLACE_64_HEX_CHARACTERS_ENCRYPTION
PHONE_HASH_KEY=REPLACE_64_HEX_CHARACTERS_HASH
POSTGRES_HOST=127.0.0.1
POSTGRES_PORT=5433
POSTGRES_DB=histae-dev
POSTGRES_ADMIN_PASSWORD=REPLACE_WITH_64_RANDOM_HEX_CHARACTERS
POSTGRES_MIGRATE_PASSWORD=REPLACE_WITH_OTHER_64_RANDOM_HEX_CHARACTERS
POSTGRES_APP_PASSWORD=REPLACE_WITH_ANOTHER_64_RANDOM_HEX_CHARACTERS
POSTGRES_PHONE_SYNC_PASSWORD=REPLACE_WITH_DISTINCT_64_RANDOM_HEX_CHARACTERS
POSTGRES_OUTBOX_PASSWORD=REPLACE_WITH_DISTINCT_64_RANDOM_HEX_CHARACTERS
POSTGRES_MAINTENANCE_PASSWORD=REPLACE_WITH_DISTINCT_64_RANDOM_HEX_CHARACTERS
POSTGRES_USER=histae_app
POSTGRES_PASSWORD=${POSTGRES_APP_PASSWORD}
POSTGRES_SSLMODE=disable

RATE_LIMIT_STORE=redis
REDIS_ADDR=127.0.0.1:6379
REDIS_PASSWORD=
REDIS_TLS=false
SMS_PROVIDER=disabled
PUSH_PROVIDER=disabled
OBJECT_STORAGE_ENDPOINT=http://storage.histae.localhost:8333
OBJECT_STORAGE_ACCESS_KEY=histae-dev
OBJECT_STORAGE_SECRET_KEY=histae-dev-secret-change-me
OBJECT_STORAGE_BUCKET=histae-photos

ADMIN_WEBAUTHN_ORIGIN=http://localhost:5173
ADMIN_WEBAUTHN_RP_ID=localhost
CORS_ORIGINS=http://localhost:5173
TRUST_PROXY=false
MAINTENANCE_MODE=disabled
METRICS_ENABLED=false
```

`SMS_PROVIDER=disabled` ne livre aucun SMS. Pour une connexion OTP réelle, configurer Sweego.
`python3 scripts/prepare-postgres-roles-env.py .env` prépare les mots de passe de rôle sans les afficher.
Une base dev existante doit être convertie avant recréation selon [Rôles PostgreSQL](../database/postgres-roles.md).
Les documents juridiques omis en développement reçoivent une version `development-unversioned` et des
URLs `example.invalid` ; les remplacer pour tester un parcours réaliste.

## Groupes de variables

| Sujet | Variables principales | Règles |
| --- | --- | --- |
| HTTP | `PORT`, `CORS_ORIGINS`, `TRUST_PROXY` | Origines explicites ; proxies précis en production, jamais `true`. |
| JWT | `JWT_SECRET`, `JWT_ACTIVE_KID`, `JWT_PREVIOUS_KEYS`, `JWT_ACCESS_TTL`, `JWT_REFRESH_TTL` | Clés distinctes des clés téléphone ; anciens `kid` à conserver pendant la durée de validité des tokens concernés. |
| Téléphone | `PHONE_ENCRYPTION_KEY`, `PHONE_HASH_KEY` | Deux clés de 32 octets distinctes. Leur remplacement exige une migration des données. |
| PostgreSQL | `POSTGRES_HOST`, `POSTGRES_PORT`, `POSTGRES_USER`, `POSTGRES_PASSWORD`, `POSTGRES_DB`, `POSTGRES_SSLMODE`, `POSTGRES_POOL_MAX` | Pool par processus ; TLS obligatoire en production. |
| Rôles PostgreSQL Docker | `POSTGRES_ADMIN_PASSWORD`, `POSTGRES_MIGRATE_PASSWORD`, `POSTGRES_APP_PASSWORD`, `POSTGRES_PHONE_SYNC_PASSWORD`, `POSTGRES_OUTBOX_PASSWORD`, `POSTGRES_MAINTENANCE_PASSWORD` | Six secrets hexadécimaux de 64 caractères distincts en production ; Compose fournit le bon rôle et `POSTGRES_PASSWORD` à chaque service. |
| Pool API Docker | `HISTAE_API_POSTGRES_POOL_MAX` | Défaut : 30. Compose transmet cette valeur à l’API dans `POSTGRES_POOL_MAX` ; les autres services utilisent leur `POSTGRES_POOL_MAX`. |
| Timeouts SQL | `POSTGRES_CONNECT_TIMEOUT`, `POSTGRES_IDLE_TIMEOUT`, `POSTGRES_STATEMENT_TIMEOUT`, `POSTGRES_IDLE_TRANSACTION_TIMEOUT` | Défauts : `5s`, `30s`, `15s`, `30s`. |
| Redis | `RATE_LIMIT_STORE`, `REDIS_ADDR`, `REDIS_PASSWORD`, `REDIS_DB`, `REDIS_TLS`, `REDIS_CONNECT_TIMEOUT`, `REDIS_COMMAND_TIMEOUT` | Production : store Redis, TLS et mot de passe. Adresse `hôte:port`, sans schéma. |
| S3 | `OBJECT_STORAGE_ENDPOINT`, `OBJECT_STORAGE_REGION`, `OBJECT_STORAGE_BUCKET`, `OBJECT_STORAGE_ACCESS_KEY`, `OBJECT_STORAGE_SECRET_KEY`, `OBJECT_STORAGE_FORCE_PATH_STYLE` | HTTPS et clés explicites en production ; nom accessible aux serveurs et clients pour les URLs signées. |
| OTP | `SMS_PROVIDER`, `SWEEGO_API_KEY`, `SWEEGO_SMS_SENDER_ID`, `SWEEGO_SMS_REGION`, `SWEEGO_API_URL`, `SWEEGO_TIMEOUT`, `OTP_TTL`, `OTP_RESEND_COOLDOWN`, `SWEEGO_WEBHOOK_SECRET` | Sweego obligatoire en production ; région `FR`. Renvoi : 60 s par défaut, entre 60 et 300 s et au plus `OTP_TTL`. Le worker outbox nécessite les mêmes clés téléphone/Sweego que l’API. Secret de webhook fourni par Sweego, distinct de la clé API. |
| Challenge OTP mobile | `MOBILE_OTP_REQUIRE_CHALLENGE` | Toujours obligatoire en production. En développement et en test, `true` active le contrat de production. La valeur par défaut hors production est `false`. |
| Revue Google Play | `GOOGLE_PLAY_REVIEW_ENABLED`, `GOOGLE_PLAY_REVIEW_PHONE_NUMBER`, `GOOGLE_PLAY_REVIEW_OTP`, `GOOGLE_PLAY_REVIEW_EXPIRES_AT` | Désactivée par défaut. Compte mobile distinct, numéro fictif `+3363998XXXX`, code secret de six chiffres et date de fin RFC 3339 avec fuseau obligatoire à l’activation. [Préparation et sécurité](../features/google-play-review.md). |
| AdMob | `ADVERTISING_PROVIDER`, `ADMOB_ANDROID_REWARDED_AD_UNIT`, `ADMOB_IOS_REWARDED_AD_UNIT`, `ADMOB_REWARD_ITEM` | `disabled` par défaut ou `admob` ; deux unités rewarded obligatoires si activé, unités Google de test refusées en production ; récompense 1 crédit, libellé `continuation_credit` par défaut. [Guide](../features/continuation-and-rewards.md). |
| AdMob dans le feed | `ADMOB_ANDROID_NATIVE_FEED_AD_UNIT`, `ADMOB_IOS_NATIVE_FEED_AD_UNIT` | Avec `ADVERTISING_PROVIDER=admob`, une unité native peut être renseignée par plateforme. Les unités natives doivent être distinctes entre elles et des unités rewarded. Les unités de test sont refusées en production. Laisser les deux champs vides pour proposer uniquement les vidéos récompensées. |
| Push | `PUSH_PROVIDER`, `FIREBASE_PROJECT_ID`, `FIREBASE_CLIENT_EMAIL`, `FIREBASE_PRIVATE_KEY`, `FIREBASE_TOKEN_URI`, `PUSH_TIMEOUT` | `disabled` ou `fcm` ; compte de service complet pour FCM. |
| Protection SMS | `SMS_MAX_GLOBAL_HOUR`, `SMS_MAX_GLOBAL_DAY`, `SMS_MAX_PER_PHONE_HOUR`, `SMS_MAX_PER_PHONE_DAY`, `SMS_ALERT_SPIKE_5M`, `SMS_SENDING_SUSPENDED` | Défauts : 100/heure et 500/24 h au total, 5/heure et 10/24 h par numéro, pic à 20 tentatives/5 min, arrêt `false`. Comptabilité PostgreSQL partagée et durable ; [guide](../features/sms-safety.md). |
| Admin | `ADMIN_WEBAUTHN_ORIGIN`, `ADMIN_WEBAUTHN_RP_ID`, `ADMIN_WEBAUTHN_RP_NAME`, `ADMIN_SESSION_IDLE_TTL`, `ADMIN_SESSION_ABSOLUTE_TTL`, `ADMIN_RECENT_AUTH_TTL` | Voir [Administration](../features/administration.md) ; HTTPS en production. |
| Enrôlement | `ADMIN_WEBAUTHN_CHALLENGE_TTL`, `ADMIN_WEBAUTHN_BOOTSTRAP_TTL` | Défauts : `5m` et `15m`, usage unique. |
| Maintenance/export | `MAINTENANCE_MODE`, `MATCH_MAINTENANCE_BATCH_SIZE`, `MATCH_MAINTENANCE_MAX_BATCHES`, `OUTBOX_PURGE_BATCH_SIZE`, `OUTBOX_PURGE_MAX_BATCHES`, `DATA_EXPORT_PAGE_SIZE`, `DATA_EXPORT_MAX_BYTES`, `DATA_EXPORT_MAX_CONCURRENCY`, `DATA_EXPORT_SPOOL_DIR`, `DATA_EXPORT_SPOOL_BYTES`, `DATA_EXPORT_DOWNLOAD_TIMEOUT` | Traitements bornés. Voir [stockage des exports](../deployment/api-security-controls.md#exports). |
| Codec photo | `PHOTO_CODEC_SOCKET` | Socket Unix absolu fourni par Compose et obligatoire pour l’API de production. Un lancement natif de développement peut utiliser le codec local. |
| Effacement | `ACCOUNT_DELETION_TOKEN_TTL` | Défaut `10m`, jeton à usage unique ; workflow asynchrone. |
| Métriques | `METRICS_ENABLED`, `METRICS_HOST`, `METRICS_PORT`, `METRICS_TOKEN` | Listener privé, port `9091` ; token distinct d’au moins 32 octets. La pile dev active la collecte ; préparer les secrets avec `bash scripts/prepare-observability-secrets.sh`. |

Les limites dédiées `RATE_LIMIT_*` possèdent une variable de fenêtre suffixée `_WINDOW`.
Le [contrat HTTP](../api/http-contract.md#erreurs-et-limites-de-debit) décrit les quotas et codes publics.
Les durées utilisent une unité, par exemple `5s`, `1m` ou `8h`.

### Tarifs du catalogue et achats natifs

Le catalogue initial propose Premium à **5 EUR par mois** ou **48 EUR par an**, sans période d'essai.

Free reçoit **deux crédits gratuits chaque lundi à 00:00 UTC**, sans accumulation. Il peut aussi
conserver un stock de **trois crédits publicitaires maximum**, réservations comprises, obtenu par les
récompenses lorsqu’elles sont activées. Ce stock expire chaque lundi à 00:00 UTC et revient à zéro, sans recharge automatique. Le plafond est de
**cinq continuations confirmées par personne Free et par semaine UTC** : chaque participant Free réserve
son propre crédit, débité seulement après les deux accords. Un refus ou une expiration libère la
réservation. Premium permet des continuations illimitées sans débit de crédit. Voir les
[règles de continuation et de récompenses](../features/continuation-and-rewards.md) pour le détail des réservations.

Le [catalogue SQL](../../db/002_insert_postgres.sql) initialise les tarifs d’une base neuve.

Le montant réellement facturé provient des produits et base plans configurés dans les stores.
Les SDK natifs affichent leur prix localisé ; modifier le catalogue SQL ne change pas ce prix.
L'app et le dashboard lisent les trois offres via `GET /api/plans` : `offers` contient Free,
Premium Mensuel et Premium Annuel, avec un prix, une devise et une périodicité par carte.
Les fonctionnalités et quotas sont rattachés aux deux niveaux `plans` par `plan_code`.
Le catalogue initial expose 0 EUR, 5 EUR/mois et 48 EUR/an ; les deux offres Premium héritent des
mêmes fonctionnalités, sans période d'essai. Le catalogue HTTP ne contient plus `trial_days`.
Le contrat impose `plans` et `offers` ; l'app et le dashboard rejettent une réponse sans `offers`,
sans reconstruire de cartes depuis les prix de `plans`. Une liste `offers` explicitement vide
reste vide ; aucune donnée invalide n'est remplacée par un tarif local.
Le dashboard exige aussi les quatre compteurs `subscription_offers` des métriques d'administration.
Déployer les clients et l’API avec le même contrat de catalogue. Aucun troisième niveau de droits n’est nécessaire.

Une réponse `/api/plans` qui n'a toujours pas `offers` après déploiement indique une ancienne
version de l'API en service. Vérifier les sources présentes sous `HISTAE_ROOT`, puis reconstruire
et recréer l'API et le dashboard avec `reset-api.sh --production --full` et
`reset-dashboard.sh --production --full`. Les scripts conservent les volumes.
Les offres sont calculées par le code à partir des deux plans. Voir [Achats natifs](../features/store-billing.md).

### Documents juridiques

En production, les neuf valeurs suivantes sont obligatoires :

```dotenv
TERMS_OF_SERVICE_VERSION=<version-publiee>
TERMS_OF_SERVICE_URL=<url-https>
PRIVACY_POLICY_VERSION=<version-publiee>
PRIVACY_POLICY_URL=<url-https>
SENSITIVE_DATA_CONSENT_VERSION=<version-publiee>
SENSITIVE_DATA_CONSENT_URL=<url-https>
LOCATION_CONSENT_VERSION=<version-publiee>
LOCATION_CONSENT_URL=<url-https>
LEGAL_REVIEW_REFERENCE=<reference-de-validation-reelle>
```

L’API expose ces versions et URLs pour les consentements. Une nouvelle version peut imposer une nouvelle
acceptation aux comptes existants. La présence d’une chaîne dans `LEGAL_REVIEW_REFERENCE` ne prouve pas
qu’une revue juridique/DPO a eu lieu : renseigner sa référence réelle.

Dates publiques des documents, distinctes de la date d’accord d’un utilisateur :

```dotenv
TERMS_OF_SERVICE_DOCUMENT_DATE=2026-10-26
PRIVACY_POLICY_DOCUMENT_DATE=2026-10-26
SENSITIVE_DATA_CONSENT_DOCUMENT_DATE=2026-10-26
LOCATION_CONSENT_DOCUMENT_DATE=2026-10-26
```

Ces quatre variables sont facultatives, en développement comme en production. Format strict
`YYYY-MM-DD`, date calendrier valide. Chaque date décrit la version courante requise du document,
pour toutes ses langues, et doit correspondre à la date publiée dans les documents du site.
Une valeur absente ou vide produit `document_date: null` ; l’app signale
alors que la date reste à renseigner. Aucun repli sur la date du jour ou `updated_at` du consentement.
Après modification du `.env` serveur, recréer les services qui chargent cette configuration.

### TLS et nom de variable historique

`POSTGRES_SSLMODE=disable` désactive TLS. Toute autre valeur sélectionne actuellement **VerifyFull**
dans SQLx ; utiliser explicitement `verify-full` pour éviter toute ambiguïté avec les modes de libpq.
`NODE_EXTRA_CA_CERTS` fournit le chemin du certificat racine PEM aux adaptateurs Rust PostgreSQL **et Redis**.
Ce nom est conservé pour compatibilité ; ces connexions ne passent pas par un client PostgreSQL Node.
En production Docker, le certificat est monté à `/run/secrets/postgres_ca`.

### Variables réservées à Compose

`HISTAE_API_IMAGE`, `HISTAE_API_POSTGRES_POOL_MAX`, `HISTAE_POSTGRES_IMAGE`, `HISTAE_ENV_FILE`, `HISTAE_API_BIND_IP`,
`HISTAE_API_HOST_PORT`, `HISTAE_API_DNS_SERVER`, `HISTAE_BACKEND_NETWORK`, `HISTAE_EDGE_NETWORK` et
`HISTAE_STORAGE_HOST` pilotent l’orchestration. Les overrides sont décrits dans [Déploiement](../deployment/container-deployment.md).

Pour le réglage actuel des pools Docker :

```dotenv
POSTGRES_POOL_MAX=20
HISTAE_API_POSTGRES_POOL_MAX=30
```

`POSTGRES_POOL_MAX` borne le pool de chaque processus qui le reçoit, notamment outbox et maintenance.
Compose remplace cette valeur uniquement pour le service API par `HISTAE_API_POSTGRES_POOL_MAX`.
L’API reçoit donc `POSTGRES_POOL_MAX=30` dans son conteneur. Hors Compose, le binaire Rust lit
`POSTGRES_POOL_MAX` directement ; il ne lit pas `HISTAE_API_POSTGRES_POOL_MAX`.

## Vérifier une configuration

Sur l’hôte :

```bash
cargo run --locked --bin api -- --check-config
MAINTENANCE_MODE=worker cargo run --locked --bin outbox -- --check-config
MAINTENANCE_MODE=worker cargo run --locked --bin maintenance -- --check-config
```

Ces contrôles valident les valeurs, sans prouver la connectivité ni les fournisseurs. Les outils
`admin-bootstrap`, `db-migrate`, `storage-init` et `contract-compare` ont leurs propres arguments ; ne pas
leur ajouter arbitrairement `--check-config`.

### Crédits Free et publicités

Le fournisseur est laissé désactivé dans le `.env` local. Les identifiants de test Android/iOS y sont présents pour préparer une intégration, avec le libellé `continuation_credit`. Les publicités nécessitent la configuration AdMob SSV, les choix UMP et le parcours mobile décrits dans le [guide](../features/continuation-and-rewards.md). Aucun secret AdMob partagé n’est requis. Les clés ECDSA sont téléchargées uniquement depuis l’URL HTTPS officielle Google, qui n’est pas configurable.

Le catalogue SQL utilise encore `subscription_plan.weekly_continuation_limit` comme allocation de crédits gratuits (2 pour Free, `NULL` pour Premium). La projection HTTP distingue cette allocation dans `weekly_included_credits` du plafond `weekly_continuation_limit` de 5 continuations Free confirmées. Le wallet et les verrous font autorité pour les réservations et débits. Les paramètres de pool PostgreSQL restent inchangés.

## URL des documents traduits

Les langues API sont `fr`, `en`, `es`, `it`. Pour les URL juridiques Histae, les chemins localisés sont
sélectionnés automatiquement. Pour un hébergement personnalisé, les suffixes `_EN`, `_ES`, `_IT` sont
acceptés sur `TERMS_OF_SERVICE_URL`, `PRIVACY_POLICY_URL`, `SENSITIVE_DATA_CONSENT_URL` et
`LOCATION_CONSENT_URL` (douze valeurs facultatives, HTTPS en production). Sans traduction configurée,
l’URL française est conservée et `document_language` vaut `fr`.
Les versions et `LEGAL_REVIEW_REFERENCE` gardent leurs exigences existantes.
Voir [Internationalisation](../api/internationalization.md) pour la préférence du compte, les appareils et les consentements.

## Achats natifs et session du site

Voir [la liste des nouvelles variables, leurs valeurs par défaut et leur activation](../features/store-billing.md#configuration-et-activation).
Les secrets Apple/Google sont réservés au service privé.
`WEB_ACCOUNT_ORIGIN` contrôle uniquement la session du site pour les données personnelles.
Cette configuration est indépendante de l’activation des achats natifs : elle reste utilisée quand
`APP_STORE_ENABLED=false` et `GOOGLE_PLAY_ENABLED=false`. Aucune clé de paiement n’est nécessaire
pour accéder au parcours RGPD du site. L’origine doit être exacte (schéma, hôte et port éventuel,
sans chemin, identifiants, query ni fragment) ; HTTPS est obligatoire en production.
Les limites `RATE_LIMIT_BILLING*` s’appliquent aux achats et aux callbacks des stores.

## Synchronisation des numéros SMS publics

`POSTGRES_PHONE_SYNC_PASSWORD` est le quatrième mot de passe PostgreSQL, indépendant des autres
(64 caractères hexadécimaux aléatoires). Il sert uniquement au rôle `histae_phone_sync`.
Le [préparateur des rôles](../database/postgres-roles.md) le génère sans modifier les secrets existants.
Le job `phone-blocklist-sync` reçoit ce secret et `PHONE_HASH_KEY`, sans charger le `.env` complet.
La clé HMAC doit être identique à celle de l’API et stable entre les déploiements.
Voir le [guide des listes et exceptions](../features/phone-blocklist.md) pour le premier import et le timer.
