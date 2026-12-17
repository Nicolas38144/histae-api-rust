# Tests de charge avec k6

Préparer la [pile de développement](../development/development.md#démarrer-avec-compose)
et [5 000 profils fictifs](../development/development.md#charger-des-donnees-fictives).
Exécuter les commandes Bash depuis la racine du dépôt. Installer k6 sur le générateur
suivant [son guide d’installation](https://grafana.com/docs/k6/latest/set-up/install-k6/).
Le générateur lit des routes mobiles authentifiées avec des sessions synthétiques temporaires.
Les scripts exigent une base dev dédiée. Les chiffres caractérisent la topologie mesurée.

## API temporaire locale

Depuis la racine, avec une pile dev saine et les données fictives déjà créées :

```bash
install -d -m 700 .load-test
```

[compose.load-test.yaml](../../compose.load-test.yaml) ajoute `load-api` et `load-valkey` au projet dev.
L’API est publiée uniquement sur `127.0.0.1:18081`, ses métriques authentifiées sur
`127.0.0.1:19091`. Elle hérite du durcissement, des limites CPU/RAM et de `nofile` de l’API principale,
avec un pool de 30. L’instance Valkey, la clé JWT et le jeton de métriques sont distincts.
La base et le stockage dev sont partagés : les outils limitent leurs modifications aux UUID fictifs.

Préparer le fichier privé depuis l’environnement du conteneur dev existant. Ce code refuse une
autre cible et un fichier existant ; les versions légales sont lues uniquement sur les comptes fictifs
actifs, sans modifier leurs consentements. Il refuse des versions ambiguës. Depuis 006, les éditions gérées dans
PostgreSQL priment sur ces valeurs. Le script de création des comptes fictifs
utilise les éditions effectives. Si une nouvelle édition est publiée après la
préparation, renouveler les données de test sur une pile isolée avant de mesurer.

```bash
sudo python3 - <<'PY'
import json, os, secrets, subprocess
from pathlib import Path

api, pg = json.loads(subprocess.check_output([
    'docker', 'inspect', 'histae-rust-dev-api-1', 'histae-rust-dev-postgres-1'
], text=True))
env = dict(x.split('=', 1) for x in api['Config']['Env'])
database = dict(x.split('=', 1) for x in pg['Config']['Env'])
assert env['ENV'] == 'development' and database['POSTGRES_DB'] == 'histae-dev'
assert all(c['Config']['Labels']['com.docker.compose.project'] == 'histae-rust-dev'
           for c in [api, pg])
sql = """SELECT consent_type, document_version
FROM user_consent c JOIN user_account a ON a.user_id=c.user_id
WHERE c.granted AND c.withdrawn_at IS NULL AND a.role='user'
  AND a.deleted_at IS NULL AND NOT a.is_banned
  AND a.user_id IN (
    SELECT uuid_generate_v5('2fc9a04d-bca3-4fa7-b6a1-a27736103699'::uuid,
                           'histae-load-user-' || i)
    FROM generate_series(1,10000) i
  )
GROUP BY 1,2"""
rows = subprocess.check_output([
    'docker', 'exec', pg['Id'], 'psql', '-X', '-qAt', '-F', '\t',
    '-v', 'ON_ERROR_STOP=1', '-U', database['POSTGRES_USER'],
    '-d', database['POSTGRES_DB'], '-c', sql
], text=True)
versions = {}
for row in rows.splitlines():
    kind, version = row.split('\t')
    assert kind not in versions, 'Ambiguous synthetic consent versions'
    versions[kind] = version
mapping = {
    'terms_of_service_acceptance': 'TERMS_OF_SERVICE_VERSION',
    'privacy_notice_acknowledgement': 'PRIVACY_POLICY_VERSION',
    'sensitive_data_consent': 'SENSITIVE_DATA_CONSENT_VERSION',
    'location_consent': 'LOCATION_CONSENT_VERSION',
}
assert set(versions) == set(mapping)
for key in list(env):
    if key.startswith(('JWT_', 'SWEEGO_', 'APP_STORE_', 'GOOGLE_PLAY_', 'STORE_VERIFIER_', 'FIREBASE_')):
        del env[key]
env.update(JWT_SECRET=secrets.token_hex(32), JWT_ACTIVE_KID='load-validation',
           JWT_ACCESS_TTL='60m', JWT_REFRESH_TTL='168h',
           SMS_PROVIDER='disabled', PUSH_PROVIDER='disabled', ADVERTISING_PROVIDER='disabled',
           APP_STORE_ENABLED='false', GOOGLE_PLAY_ENABLED='false',
           METRICS_ENABLED='true', METRICS_HOST='0.0.0.0',
           METRICS_TOKEN=secrets.token_hex(32), RATE_LIMIT_GLOBAL='120000',
           RATE_LIMIT_GLOBAL_WINDOW='1m', MAINTENANCE_MODE='disabled')
env.update({mapping[k]: v for k, v in versions.items()})
assert all('\n' not in v and '\r' not in v for v in env.values())
path = Path('.load-test/runtime.env')
with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as target:
    target.write(''.join(f'{k}={v}\n' for k, v in sorted(env.items())))
print('Private development load environment created.')
PY

sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml \
  -f compose.load-test.yaml config --quiet
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml \
  -f compose.load-test.yaml up -d --no-deps --wait load-valkey load-api
sudo python3 scripts/prepare-dev-load-test.py 5000 --api-service load-api \
  --compose-file compose.load-test.yaml --fixture .load-test/accounts.json
sudo chown "$(id -u):$(id -g)" .load-test/accounts.json
```

Le limiteur global élevé ne concerne que l’API temporaire. Les quotas individuels restent actifs.
Les sessions sont valides une heure. Recréer la fixture avec le même script après son nettoyage
si elle ne couvre plus la durée de la prochaine exécution.

## Répétitions et paliers

Lancer le smoke à 1 requête/s pendant 20 secondes et vérifier les quatre lectures de démarrage.
Le mélange en charge appelle le feed, les matchs et les messages. `WORKLOAD=feed` limite le
trafic mesuré au feed.

```bash
BASE_URL=http://127.0.0.1:18081 PROFILE=smoke \
k6 run --no-usage-report --summary-export=.load-test/smoke.json scripts/load-test.js
```

`PROFILE=capacity` monte par paliers à 10, 25 et 50 requêtes/s, puis à `TARGET_RPS`
pendant cinq minutes. `PROFILE=soak` maintient la cible pendant `SOAK_MINUTES`
(30 par défaut, 45 au maximum). Adapter le débit au matériel et répéter avec des noms
de sortie distincts. Exemple de maintien de cinq minutes à 300 requêtes/s

```bash
BASE_URL=http://127.0.0.1:18081 PROFILE=soak SOAK_MINUTES=5 \
TARGET_RPS=300 PREALLOCATED_VUS=1000 P95_MS=750 P99_MS=1000 \
k6 run --no-usage-report --summary-export=.load-test/confirm-300-1.json \
  scripts/load-test.js
```

La valeur par défaut de `ACCOUNTS_FILE` convient au dossier ci-dessus. Les clés ne sont jamais
passées en arguments. Pour la montée, changer uniquement `TARGET_RPS` et le nom de sortie,
sans augmenter le pool, les timeouts ou les ressources entre les paliers.

Les seuils du scénario incluent 750 ms au p95, 1 000 ms au p99, zéro itération perdue,
zéro `429`, zéro challenge Cloudflare et zéro réponse métier invalide. Les délais de latence
s’appliquent globalement et par route mesurée. Par défaut, certains seuils interrompent l’essai
après leur délai d’évaluation. `ABORT_ON_THRESHOLD_FAILURE=false` conserve le verdict final et
laisse tourner le scénario. Surveiller alors les conteneurs et interrompre une exécution en cas
de redémarrage, d’OOM ou d’état `unhealthy`.

## Sécurité pendant une charge indépendante

Réserver les 500 premiers comptes pour les contrôles et retirer ceux-ci du fichier de charge :

```bash
python3 - <<'PY'
import json, os
from pathlib import Path
fixture = json.loads(Path('.load-test/accounts.json').read_text())
fixture['accounts'] = fixture['accounts'][500:]
with os.fdopen(os.open('.load-test/security-background.json',
                      os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), 'w') as target:
    json.dump(fixture, target)
PY
```

Dans un terminal, démarrer le mélange habituel à **100 RPS**, deux minutes de maintien :

```bash
BASE_URL=http://127.0.0.1:18081 PROFILE=soak SOAK_MINUTES=2 \
TARGET_RPS=100 PREALLOCATED_VUS=1000 \
ACCOUNTS_FILE="$PWD/.load-test/security-background.json" \
k6 run --no-usage-report --summary-export=.load-test/security-background-summary.json \
  scripts/load-test.js
```

Pendant le maintien, dans un autre terminal :

```bash
sudo python3 scripts/check-dev-load-security.py \
  --fixture .load-test/accounts.json --compose-file compose.load-test.yaml \
  --output .load-test/security-results.json
```

Les 13 cas émettent chacun 16 requêtes avec huit workers : cookie admin requis malgré un Bearer
mobile, signature falsifiée, conversation étrangère, bannissement, versions/retraits de consentements,
blocage dans les deux sens et révocation de session. Les candidats étaient visibles avant leur
exclusion ; le blocage exige aussi une visibilité initiale réciproque. Les contrôles commencent après
la réponse de mutation ou le commit SQL, sans supposer l’annulation d’une réponse déjà en cours.

Les retraits de consentement, blocs et révocation empruntent les routes existantes. Le bannissement
et l’ancienne version sont injectés comme fixtures SQL : cela ne valide pas le parcours admin de
bannissement. La suppression du sexe/préférences ou de la présence après retrait est incluse dans
la restauration vérifiée. La famille de session temporaire testée reste révoquée jusqu’au nettoyage.

Un snapshot privé permet la réparation si le processus est interrompu :

```bash
sudo python3 scripts/check-dev-load-security.py \
  --fixture .load-test/accounts.json --compose-file compose.load-test.yaml \
  --output .load-test/security-results.json --restore
```

Les erreurs attendues ne font pas partie du taux d’erreur du benchmark positif. Un `401` après
révocation ou `409 discovery_not_ready` après retrait constitue ici le résultat attendu.

## Variantes du feed

Chaque variante réserve 200 lecteurs fictifs et restaure ses modifications avant la suivante :

| Variante | Données préparées | Assertion supplémentaire |
| --- | --- | --- |
| `dense-1km` | Rayon du lecteur de 1 km dans la population dense existante | Page non vide, distance dans le rayon |
| `large-radius-500km` | Rayon du lecteur de 500 km, population toujours concentrée | Page non vide ; ce cas ne simule pas une population répartie sur 500 km |
| `sparse-empty` | 200 lecteurs à des positions espacées de plus de 50 km | Page vide et curseur nul, attendus explicitement |
| `deep-page-21` | Vingt pages de 20 profils préparées par lecteur | Aucun doublon avec les 400 profils précédents |
| `heavy-exclusions` | Environ 90 % des comptes fictifs bannis temporairement, lecteurs conservés | Chaque profil retourné appartient à la liste des comptes non bannis et non supprimés |

Exemple pour le premier cas :

```bash
sudo python3 scripts/prepare-dev-feed-variant.py \
  --fixture .load-test/accounts.json --compose-file compose.load-test.yaml \
  --variant dense-1km --output .load-test/feed-variant.json
sudo chown "$(id -u):$(id -g)" .load-test/feed-variant.json

BASE_URL=http://127.0.0.1:18081 ACCOUNTS_FILE="$PWD/.load-test/feed-variant.json" \
VARIANT_RPS=50 VARIANT_SECONDS=60 VARIANT_VUS=100 \
k6 run --no-usage-report --summary-export=.load-test/dense-1km-summary.json \
  scripts/load-test-feed-variants.js

sudo python3 scripts/prepare-dev-feed-variant.py \
  --fixture .load-test/accounts.json --compose-file compose.load-test.yaml \
  --output .load-test/feed-variant.json --restore
```

Répéter avec les autres noms après restauration. Celle-ci doit être exécutée même si k6 échoue.
Le fichier `.snapshot.json` ne doit pas être supprimé avant une restauration réussie.
Les anciennes valeurs de préférences, coordonnées, fraîcheur et timestamps sont comparées après
restauration. La préparation de la page 21 émet 4 000 lectures supplémentaires, hors mesure de charge.

## Collecte et interprétation

Conserver image, version PostgreSQL, ressources, pool, VU, durées et nombre de comptes. Pour les pics,
enregistrer à la seconde le pool, les états d’attente SQL et les deltas `cpu.stat` des cgroups.
Les compteurs `nr_throttled/nr_periods` décrivent la limitation CPU du conteneur ; la CPU Docker seule
ne donne pas la cause d’une requête lente. Observer aussi la fréquence/température CPU et la pression
de scheduling de l’hôte partagé, sans changer son governor au milieu d’une comparaison.

Recouper l’intervalle d’une réponse lente avec ces relevés et les snapshots `pg_stat_statements`.
Une coïncidence n’attribue pas toute la latence à un mécanisme unique. Le compteur d’exécution SQL
ne fournit pas de percentile et inclut les attentes. Publier les agrégats sans tokens, coordonnées
individuelles ou texte SQL contenant des données personnelles.

## Générateur distant et ingress

Sur un générateur séparé, copier uniquement la fixture à expiration courte par un canal privé,
en mode `0600`. Un tunnel SSH redirige son loopback vers l’instance de charge du serveur de test.

```bash
ssh -N -o ExitOnForwardFailure=yes -L 18081:127.0.0.1:18081 load-user@load-server.example.test
```

Utiliser la même URL loopback, le même script et le chemin absolu de la copie dans `ACCOUNTS_FILE`.
Pour comparer l’ingress, créer un nom d’hôte et un tunnel réservés à cette instance de test,
puis relancer avec `BASE_URL` vers ce nom HTTPS. Vérifier le routage, la conservation de
`Cache-Control: no-store` et les en-têtes de sécurité avant le palier. Le scénario distingue les
`429`, les `5xx` et les réponses portant `Cf-Mitigated: challenge`. Consulter les événements de
l’ingress par hôte et IP de test si une protection intervient. Nettoyer le tunnel, le nom
d’hôte et les règles temporaires après la campagne. Voir [raccordement au proxy](../deployment/container-deployment.md#raccordement-à-un-proxy).

## Nettoyage

Restaurer d’abord les éventuels snapshots de sécurité/variantes, puis :

```bash
sudo python3 scripts/prepare-dev-load-test.py --cleanup --api-service load-api \
  --compose-file compose.load-test.yaml --fixture .load-test/accounts.json
sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml \
  -f compose.load-test.yaml rm --stop --force -v load-api load-valkey
rm -f -- .load-test/security-background.json
sudo rm -- .load-test/runtime.env
```

Retirer aussi les copies éventuelles de jetons et le rôle SQL temporaire si un rôle dédié a été créé.
Garder les agrégats et vérifier la restauration des données de test. Vérifier la santé de la
pile habituelle avec `bash scripts/smoke-api.sh`.
