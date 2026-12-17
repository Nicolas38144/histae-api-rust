# Déploiement Docker

| Fichiers Compose | Usage |
| --- | --- |
| `compose.yaml` + `compose.dev.yaml` | Développement. API et dépendances publiées sur loopback, outils de supervision privés. |
| Dev + `compose.proxy.yaml` | Développement avec proxy déjà raccordé aux réseaux externes edge et monitoring. |
| `compose.yaml` + `compose.production.yaml` | Production. Réseaux externes backend et edge, stockage et dépendances TLS, aucun port hôte publié. |
| Production + `compose.production-observability.yaml` | Production avec listener métriques privé et outils intégrés. |
| Dev + `compose.load-test.yaml` | Instance temporaire et Valkey séparé pour [la charge de test](../testing/load-testing.md). |

Compose utilise `.env` pour l’interpolation. Les valeurs réellement injectées par service sont
décrites dans [Configuration](../development/configuration.md#chargement-et-priorité).
Valider avec `config --quiet` pour éviter d’afficher les secrets.

<a id="developpement-local"></a>

## Développement

Suivre le [démarrage local](../development/development.md). Dans cette topologie, l’API écoute
par défaut sur `127.0.0.1:8080`. L’hôte accède à PostgreSQL sur `127.0.0.1:${POSTGRES_PORT:-5433}`,
à Valkey sur `127.0.0.1:6379` et à RustFS sur `127.0.0.1:8333`. Les conteneurs
utilisent `postgres:5432`, `valkey:6379` et l’alias S3 `storage.histae.localhost`.
Le mode natif requiert que ce dernier nom résolve vers loopback sur l’hôte.

<a id="acces-lan"></a>

Pour tester HTTP depuis un autre appareil, définir `HISTAE_API_BIND_IP` sur l’IP LAN du serveur,
`HISTAE_API_HOST_PORT` sur le port souhaité, puis recréer `api`. Autoriser au pare-feu
uniquement les appareils de test. L’origine WebAuthn distante requiert HTTPS. Les URLs S3
locales continuent de viser le stockage loopback. Pour tester une URL photo depuis un autre
appareil, utiliser un stockage signé accessible depuis cet appareil et l’API.

<a id="developpement-derriere-cloudflare-et-le-reverse-proxy"></a>

## Raccordement à un proxy

Pour l’override dev `compose.proxy.yaml`, fournir les réseaux externes
`${HISTAE_EDGE_NETWORK:-histae-edge}` et `${HISTAE_MONITORING_NETWORK:-histae-monitoring}`.
Le proxy rejoint edge et joint `http://histae-api-dev:8080`. En production, la cible API est
`http://histae-api-production:8080`. Le proxy d’entrée doit construire `X-Forwarded-For`
à partir des adresses vérifiées sur son propre ingress. L’API lit cette chaîne de droite à gauche
tant que le pair courant appartient à `TRUST_PROXY`. Les manifests proxy dev et production fixent les
pairs approuvés à `172.30.0.3/32,172.30.0.4/32`. Réserver ces adresses aux proxys concernés.
Pour une autre topologie, remplacer cette liste dans un override local et confirmer l’IP effective
dans les diagnostics avant d’ouvrir le trafic.

Routage attendu à la frontière HTTP

- Transmettre les chemins `/api/*` sans réécriture du corps ou des paramètres signés des webhooks.
- Pour WebAuthn et les sessions web, conserver l’origine HTTPS configurée et les cookies du client.
  Reporter les origines exactes dans `ADMIN_WEBAUTHN_ORIGIN`, `WEB_ACCOUNT_ORIGIN` et, si nécessaire,
  `CORS_ORIGINS`. L’[API documente l’authentification](../api/http-contract.md#conventions-communes).
- Pour `GET /api/users/me/events`, laisser circuler le flux SSE et vérifier sa réception à travers le proxy.
- Conserver les protections et l’absence de cache des réponses authentifiées et des photos signées.
  Garder les ports PostgreSQL, Valkey et métriques privés.

<a id="verifier-caddy-et-le-tunnel"></a>

Vérifier `/health/ready` depuis le réseau edge, puis `/api/legal/documents` via l’origine externe. Tester les refus
d’accès et les parcours WebAuthn ou web depuis les origines effectivement servies. Voir
[Supervision](../operations/observability.md) pour le raccordement des outils opérateur.

## Production

Choisir un nom de base et une étiquette d’image API propres au déploiement. Préparer `.env`
avec les [variables requises](../development/configuration.md) et les [secrets](production-secrets.md).
Le runtime de production exige notamment Valkey TLS avec mot de passe, PostgreSQL TLS, Sweego,
les clés JWT/téléphone, les documents juridiques HTTPS, l’origine WebAuthn et le socket du codec.
Le [manifest](../../compose.production.yaml) fixe les paramètres par service.

Créer les deux réseaux externes du manifest avant le premier démarrage. Backend relie les
services applicatifs et PostgreSQL. Edge relie l’API et la passerelle publique S3 à l’ingress.
Choisir un sous-réseau edge sans conflit et compatible avec les IP du proxy indiquées ci-dessus.
L’override de supervision exige en plus un réseau monitoring privé.

Exemple avec les noms par défaut, pour des réseaux qui n’existent pas encore. Le
sous-réseau edge doit être libre sur l’hôte.

```bash
sudo docker network create histae-backend
sudo docker network create --subnet 172.30.0.0/24 histae-edge
```

<a id="certificats-et-stockage"></a>

Le nom DNS `HISTAE_STORAGE_HOST` doit être le même dans les URLs signées et le SNI TLS.
Dans Compose, il résout vers `storage-internal` pour l’API et les workers. Côté client,
l’ingress doit transmettre ce domaine et la requête signée vers `storage-gateway:443` sur
edge, avec validation du certificat pour ce nom. La passerelle publique accepte les
`GET` et `HEAD` présignés d’objets. Les écritures passent par la passerelle interne.
Les deux joignent RustFS via le réseau backend S3 interne. Le service RustFS et son administration
restent sur ce réseau privé. Voir [certificats et initialisation du bucket](production-secrets.md).

```bash
PROD=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml)
sudo python3 scripts/prepare-rustfs-secrets.py .secrets
"${PROD[@]}" config --quiet
"${PROD[@]}" build api postgres store-verifier
"${PROD[@]}" up -d --wait
"${PROD[@]}" ps --all
"${PROD[@]}" exec -T api node -e "fetch('http://127.0.0.1:8080/health/ready').then(r=>{if(!r.ok)process.exit(1)}).catch(()=>process.exit(1))"
```

Au premier démarrage, `rustfs-init` initialise le bucket et l’identité applicative. Ensuite,
`storage-init` vérifie le bucket à travers la passerelle TLS avec cette identité.
`migrate` et `storage-init` doivent sortir avec succès pour que l’API puisse démarrer.
Ces services ponctuels peuvent apparaître en état `Exited (0)`. Le healthcheck de l’API
sonde liveness. Readiness vérifie les dépendances requises par le runtime.
Avant ouverture du trafic, [publier les quatre éditions légales](../database/adoption.md#publication-des-éditions-par-le-propriétaire).
Le healthcheck ne valide pas cette décision. Exécuter un
[premier import des numéros publics](../features/phone-blocklist.md#installation-et-mise-à-jour)
avant d’ouvrir les envois OTP, puis configurer [les jobs périodiques](../operations/operations.md#maintenance-reguliere).

<a id="mise-a-jour"></a>

## Mise à jour et reprise

1. Identifier la version, vérifier la [compatibilité du schéma](../database/database.md#base-existante)
   et sauvegarder PostgreSQL et les objets privés. Suivre la [recette sur copie](../database/adoption.md#recette-puis-livraison).
   En cas de refus, arrêter la livraison et préparer une migration additionnelle.
   Conserver les migrations publiées et leurs empreintes.
2. Construire ou charger les images de cette livraison. Suspendre les jobs périodiques pendant la
   mise à jour et éviter de faire tourner ensemble des workers de versions incompatibles.
3. Exécuter `config --quiet`, relancer la pile avec les manifests de l’environnement et vérifier
   `migrate`, `storage-init`, readiness et la santé du worker. Une modification de `.env` requiert
   la recréation des services qui chargent ces valeurs.
4. Vérifier les quatre éditions publiées pour chaque instance avant de reprendre le trafic et les jobs. Vérifier les parcours concernés et la collecte privée. Un retour à une ancienne
   image exige la compatibilité avec le schéma et les effets déjà enregistrés.

Conserver les volumes pour une mise à jour normale. Les déploiements livrés ici sont mono-hôte.
Tester la [restauration](../database/database.md#sauvegarde-et-restauration) et le comportement de la
livraison réelle avant de s’appuyer sur les données ou fournisseurs de production.

## Passage de 005 à 006 sur une pile existante

Depuis le dépôt de l’API, après livraison du commit sur `main`, garder le même
terminal Bash. Vérifier la [recette sur copie](../database/adoption.md#recette-puis-livraison)
et les sauvegardes des objets et secrets avant l’intervention. Cet exemple suppose
la pile de production déjà démarrée avec supervision et ses dépendances saines.
Arrêter au premier échec. Aucun nouveau paramètre d’environnement. Ne pas appliquer
en plus le patch du dépôt dashboard.

```bash
cd ~/Projects/Histae/histae-api-rust
git pull --ff-only origin main
PROD=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml)
"${PROD[@]}" config --quiet
"${PROD[@]}" ps
sudo docker inspect --format '{{.Image}}' "$("${PROD[@]}" ps -q api)"
"${PROD[@]}" exec -T postgres sh -ec 'exec psql -X -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"' <<'SQL'
SELECT version, checksum FROM public.histae_migration ORDER BY version;
SELECT consent_type, document_version, require_explicit FROM public.legal_publication ORDER BY consent_type;
SQL
"${PROD[@]}" build api
```

Conserver l’identifiant de l’image précédente. Vérifier le registre 1, 3, 4, 5
et les quatre versions par rapport au catalogue de chaque instance. En cas de
divergence, interrompre la livraison. L’API, le migrateur et le worker partagent
l’image construite. Fermer le trafic et suspendre les autres producteurs d’écritures.
Si les timers du dépôt histae-scripts sont installés, mémoriser uniquement les
timers actifs et les suspendre. Attendre la fin des services déjà lancés avant
la sauvegarde. Conserver le même terminal.

```bash
TIMERS=()
for task in histae-maintenance histae-phone-blocklist; do
  if sudo systemctl is-active --quiet "$task.timer"; then
    TIMERS+=("$task.timer")
  fi
done
if (( ${#TIMERS[@]} )); then sudo systemctl stop "${TIMERS[@]}"; fi
sudo systemctl show -p Id -p ActiveState histae-maintenance.service histae-phone-blocklist.service
```

Vérifier que les services sont inactifs et qu’aucune autre tâche n’écrit en base.
Choisir un répertoire privé chiffré hors du dépôt
pour l’archive. Exécuter le bloc suivant dans un sous-shell Bash.

```bash
(
  set -euo pipefail
  umask 077
  BACKUP=$(mktemp "$HOME/histae-before-006-XXXXXXXX.dump")
  printf 'Archive %s\n' "$BACKUP"
  "${PROD[@]}" stop api outbox-worker
  "${PROD[@]}" exec -T postgres sh -ec 'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > "$BACKUP"
  "${PROD[@]}" exec -T postgres pg_restore --list < "$BACKUP" >/dev/null
  sha256sum "$BACKUP"
)
```

Sécuriser la sauvegarde et sa somme hors de l’hôte. Après validation, migrer
avec le service dédié et vérifier le résultat.

```bash
"${PROD[@]}" run --rm --no-deps -T migrate &&
"${PROD[@]}" exec -T postgres sh -ec 'exec psql -X -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"' <<'SQL'
SELECT version, checksum FROM public.histae_migration ORDER BY version;
SELECT consent_type, document_version, document_date, managed, require_explicit
FROM public.legal_publication ORDER BY consent_type;
SELECT count(*) FROM public.legal_publication_history WHERE published_at IS NOT NULL;
SQL
```

Attendre 1, 3, 4, 5, 6, les anciennes lignes inchangées avec `managed=false`
et zéro publication attribuée lors de la première migration. Les dates initiales
proviennent de la configuration. Si nécessaire, [initialiser les lignes absentes](../database/adoption.md#publication-des-éditions-par-le-propriétaire).
Démarrer tous les nouveaux processus avant toute publication.

```bash
"${PROD[@]}" up -d --no-deps --no-build --wait --wait-timeout 180 api outbox-worker &&
"${PROD[@]}" exec -T api node -e '
(async () => {
  for (const path of ["/health/live", "/health/ready", "/api/legal/documents"]) {
    for (const language of path.startsWith("/api/") ? ["fr","en","es","it"] : ["fr"]) {
      const r = await fetch("http://127.0.0.1:8080"+path, {headers: {"Accept-Language":language}});
      if (!r.ok) throw Error(path+" HTTP "+r.status);
      const data = await r.json();
      if (path.startsWith("/api/") && data.documents?.length !== 4) throw Error("Catalogue incomplet");
      console.log(path, language, data);
    }
  }
})().catch(err => {console.error(err); process.exitCode = 1})' &&
"${PROD[@]}" ps api outbox-worker
```

Comparer versions, dates et URL aux valeurs attendues, y compris via le proxy.
Vérifier que le proxy ne met pas en cache le catalogue. Rouvrir ensuite le trafic
et réactiver les tâches précédemment suspendues.

```bash
if (( ${#TIMERS[@]} )); then sudo systemctl start "${TIMERS[@]}"; fi
```

Une [publication ultérieure](../database/adoption.md#changer-une-édition-depuis-le-dashboard)
ne nécessite aucune de ces commandes.

En cas d’erreur, garder le trafic fermé et les tâches suspendues. Vérifier le
registre et les logs avant de reprendre. Après validation de 006, privilégier
un correctif compatible avec 006. Une restauration exceptionnelle se prépare
sur une autre cible avec l’image correspondante et réconciliation des écritures.
Ne jamais supprimer une ligne du registre pour forcer un retour à 005.

## Renommer le service Compose en Valkey

Depuis la racine du dépôt à jour sur l’hôte de production, utiliser les mêmes fichiers Compose et
le même nom de projet que la pile existante. L’exemple inclut la supervision. Le conteneur
`histae-api-production-valkey-1` reçoit l’alias DNS privé `redis`. L’API et le worker continuent
à utiliser `redis:6379` et vérifient le certificat émis pour `DNS:redis`. Réutiliser le dossier
`.secrets/redis/`, la CA et `VALKEY_PASSWORD` existants.

Si le `.env` utilise encore `REDIS_*`, renommer les clés en conservant leurs valeurs. Remplacer
`RATE_LIMIT_STORE=redis` par `RATE_LIMIT_STORE=valkey` si la ligne existe. Vérifier que l’image API
déployée lit déjà `VALKEY_*` et accepte `RATE_LIMIT_STORE=valkey`. Si une mise à jour des binaires est
nécessaire, construire l’image API avant la coupure, avec la même pile Compose.

```bash
sed -i -E 's/^([[:blank:]]*(export[[:blank:]]+)?)REDIS_/\1VALKEY_/' .env
sed -i 's/^RATE_LIMIT_STORE=redis$/RATE_LIMIT_STORE=valkey/' .env
```

Télécharger Valkey et vérifier le certificat ainsi que l’accès du compte `valkey` à la clé TLS
avant le créneau de bascule.

```bash
PROD=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml)
"${PROD[@]}" config --quiet &&
"${PROD[@]}" pull valkey &&
"${PROD[@]}" run --rm --no-deps -T --user valkey:valkey --entrypoint /bin/sh valkey -ec \
  'test -r /etc/valkey/tls/server.key &&
   openssl verify -purpose sslserver -verify_hostname redis -CAfile /run/secrets/postgres_ca \
     -untrusted /etc/valkey/tls/server.crt /etc/valkey/tls/server.crt'
```

Valkey démarre avec un dossier `/data` en mémoire. Les fenêtres de limitation en cours repartent
à zéro et les événements SSE pendant la coupure peuvent être manqués. Les budgets SMS
et les tâches outbox restent en PostgreSQL. Prévoir un créneau court. Arrêter l’ancien conteneur
avant de démarrer le nouveau pour réserver le nom DNS `redis` à une seule instance.

```bash
"${PROD[@]}" stop api outbox-worker &&
sudo docker stop histae-api-production-redis-1 &&
"${PROD[@]}" up -d --no-deps --wait --wait-timeout 120 valkey &&
"${PROD[@]}" up -d --no-build --no-deps --wait --wait-timeout 120 api outbox-worker &&
"${PROD[@]}" ps valkey api outbox-worker &&
"${PROD[@]}" exec -T api node -e 'fetch("http://127.0.0.1:8080/health/ready", { signal: AbortSignal.timeout(10000) }).then(async r => { console.log(await r.text()); if (!r.ok) process.exitCode = 1; }).catch(() => { process.exitCode = 1; })'
```

Vérifier ensuite `/api/legal/documents` via le proxy, puis la réception d’un événement mobile SSE.
Après validation, `sudo docker rm histae-api-production-redis-1` retire l’ancien conteneur arrêté.
Pour revenir en arrière tant qu’il est conservé, arrêter l’API, le worker et `valkey`. Reprendre le
manifeste précédent, puis démarrer l’ancien service `redis` avant l’API et le worker. Utiliser les
binaires et variables attendus par la version de retour.

## Validation de la livraison

Exécuter les [tests pertinents](../../tests/README.md) et identifier les images livrées.
Contrôler le chemin TLS, les IP transférées, les rôles PostgreSQL et l’état des index.
Vérifier la confidentialité du bucket, un upload et la lecture d’une photo présignée.
Vérifier l’enrôlement WebAuthn depuis le navigateur cible ainsi que le rejet des requêtes hors origine.
Pour chaque fournisseur activé, valider au moins un parcours complet et un échec attendu sur sa cible
de test. Après un OTP `202`, vérifier le traitement par le worker et le retour Sweego.
Pour Apple et Google Play, inclure achat, restauration et notification authentifiée.
Vérifier aussi les timers, la réception des alertes et la sauvegarde hors hôte.
Pour une nouvelle capacité annoncée, mesurer débit, latences par route, erreurs, ressources
et retards de traitement avec [les scénarios k6](../testing/load-testing.md).
