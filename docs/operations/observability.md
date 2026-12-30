# Supervision et runbooks

[Index](../README.md) · [Exploitation](operations.md) · [Performance SQL](../database/sql-performance.md)

Ce guide couvre l’export Prometheus privé de l’API, la pile locale Prometheus/Alertmanager/Grafana, les seuils
initiaux et la conduite à tenir. Les seuils sont des points de départ à recalibrer avec des mesures de charge
sur la topologie déployée. Ils ne doivent jamais introduire un label utilisateur, un identifiant métier ou une donnée personnelle.

## Architecture et sécurité

L’API ouvre, uniquement lorsque `METRICS_ENABLED=true`, un second serveur HTTP dédié sur `METRICS_HOST:METRICS_PORT`.
Il ne fait pas partie du contrat `/api`, n’accepte que `GET /metrics` et exige `Authorization: Bearer …`. Le secret
`METRICS_TOKEN` fait au moins 32 octets, est distinct des clés JWT/téléphone et n’est ni journalisé ni exposé dans
les métriques. Une collecte PostgreSQL en échec laisse disponibles les compteurs mémoire et publie
`histae_metrics_collection_success 0`.

Les métriques HTTP utilisent les modèles de route enregistrés et un ensemble fermé de méthodes.
Les méthodes d’extension portent le label `OTHER`. Les chemins inconnus et les méthodes refusées
pour un chemin sont regroupés sous `route="<unmatched>"`. Les compteurs `401`, `403`, `429` et `5xx`
restent disponibles pour les routes enregistrées et pour ce regroupement.

Le serveur applicatif principal ne publie aucun endpoint Prometheus. En développement Docker, les métriques
sont activées automatiquement sur `api:9091`, sans publication du port sur l’hôte.
Les outils utilisent des volumes persistants et des réseaux privés. Leurs plafonds mémoire cumulés sont de
1,5 Gio ; Prometheus conserve au plus 15 jours ou 2 Go de séries. Les logs Docker sont bornés à cinq fichiers de 10 Mo.

Par défaut, Compose conserve les alertes dans Prometheus et Alertmanager sans notification externe.
Le [webhook facultatif](#webhook-privé) permet de prévenir un relais privé. Ne jamais publier le
port 9091 dans Cloudflare ni sur Internet.

<a id="supervision-integree-au-developpement"></a>


## Supervision intégrée au développement

```bash
bash scripts/prepare-observability-secrets.sh
OBS=(sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml)
"${OBS[@]}" up -d --wait
"${OBS[@]}" exec -T prometheus promtool check config /etc/prometheus/prometheus.yml
"${OBS[@]}" exec -T prometheus promtool test rules /etc/prometheus/alerts.test.yml
```

Le script prépare `.secrets/histae_metrics_token` à partir de `METRICS_TOKEN`
et crée le mot de passe de secours Grafana s’il manque. Le token est partagé par
l’API et Prometheus. Un secret fichier modifié doit être rechargé par les deux services.
Les interfaces de cette pile restent privées. Pour les ouvrir sur loopback sans proxy,
utiliser la topologie autonome ci-dessous.

<a id="supervision-integree-a-la-production"></a>

## Supervision intégrée à la production

Ajouter [compose.production-observability.yaml](../../compose.production-observability.yaml)
aux manifests API et fournir le réseau privé `${HISTAE_MONITORING_NETWORK:-histae-monitoring}`.
Prometheus résout les enregistrements DNS A de `api` toutes les 15 secondes et collecte
le port 9091 de chaque adresse. Vérifier une cible `up{job="histae-api"}` par réplique
dans Prometheus. Une cible en échec ou la disparition de toutes les cibles déclenche
l’alerte après sa temporisation. Une baisse du nombre de répliques encore joignables
nécessite de comparer ce nombre à l’effectif prévu. Les services sont joignables depuis le réseau monitoring
par les alias `histae-production-prometheus`, `histae-production-alertmanager` et
`histae-production-grafana`. L’override dev `compose.proxy.yaml` fournit les alias
`histae-dev-*` pour le même type d’intégration.

Pour intégrer un proxy d’administration, exposer les préfixes
`/monitoring/prometheus/`, `/monitoring/alertmanager/` et `/monitoring/grafana/` sur
l’origine admin. Pour chaque requête, appeler `GET /api/admin/auth/monitoring` avec le cookie
de session superadmin, la méthode et l’URI d’origine dans `X-Forwarded-Method` et
`X-Forwarded-Uri`, et l’en-tête `Origin` du client lorsqu’il est présent. L’origine exacte
`ADMIN_WEBAUTHN_ORIGIN` est obligatoire hors `GET`, `HEAD` et `OPTIONS`.
Autoriser l’accès aux outils uniquement après un `204` de l’API. Retirer le cookie Histae
et les identités fournies par le client. Pour Grafana, transmettre la valeur
`X-Histae-Monitoring-User` renvoyée par l’API depuis le pair approuvé `172.29.0.4`.

Dans Prometheus, vérifier la cible `histae-api`. Un `401` indique de vérifier le token partagé.
Un refus de connexion invite à contrôler les réseaux et le listener. Les compteurs locaux
redémarrent avec leur processus, tandis que les files et états de maintenance restent en base.

## Webhook privé

Après validation du canal d’astreinte, ajouter [compose.alert-webhook.yaml](../../compose.alert-webhook.yaml)
en dernier aux fichiers de supervision de la pile. Cet ajout remplace uniquement la configuration
d’Alertmanager et lui monte un secret. Le [destinataire](../../observability/alertmanager/webhook.yml)
reçoit les notifications groupées `firing` et `resolved` au format JSON Alertmanager. Les redirections
HTTP sont désactivées. Un service de messagerie qui attend un autre format nécessite un relais.

1. Utiliser un relais HTTPS accessible depuis le réseau privé d’Alertmanager. Le réseau
   `observability` est interne. En développement, raccorder le relais à ce réseau. L’adresse
   `127.0.0.1` désigne le conteneur lui-même.
2. Placer l’URL complète sur une ligne dans `.secrets/histae_alert_webhook`. Limiter la lecture
   au compte d’exploitation et à l’utilisateur du conteneur. Pour un autre emplacement, définir
   `HISTAE_ALERT_WEBHOOK_FILE` avec le chemin du fichier. Garder l’URL hors de Git et des journaux.
3. Vérifier la configuration avec `docker compose … config --quiet`, puis recréer Alertmanager
   avec les mêmes fichiers. Répéter après rotation du secret. Retirer le fichier Compose
   supplémentaire et recréer le service pour désactiver les envois.

Avant toute activation, utiliser le [test isolé](#test-controle-des-alertes). La validation
du canal choisi exige ensuite une confirmation de réception et de résolution par l’astreinte.

Le [test isolé](../../scripts/verify-alert-webhook.mjs) renvoie d’abord 503, attend la nouvelle tentative,
vérifie le compteur de refus et reçoit ensuite la résolution. Un relais doit dédupliquer les
notifications reçues plusieurs fois. Observer dans Prometheus `up{job="histae-alertmanager"}`
et `alertmanager_notification_requests_failed_total{integration="webhook"}`.
L’alerte `HistaeAlertDeliveryFailed` reste visible dans Prometheus même si son canal de livraison échoue.
Le fichier par défaut ne transmet aucune notification externe.

Le webhook standard transmet les labels, annotations, empreintes et liens techniques d’Alertmanager.
Limiter l’accès au réseau privé, exclure les données de compte et les secrets des annotations.
Pour retransmettre hors du réseau, conserver uniquement le nom d’alerte, la gravité, le composant,
l’état et l’heure. Ne pas transférer la charge brute ou les liens internes. Vérifier les droits de
lecture du fichier monté avec l’identité effective du conteneur.

**Perte de l’hôte.** Installer sur une infrastructure indépendante une sonde HTTPS sans identifiants
vers une cible de disponibilité autorisée ou un récepteur de battements sortants. Vérifier dans
la recette que cette cible est accessible à la sonde sans ouvrir les ports de supervision.
Après trois contrôles manqués, notifier par un canal indépendant de cet hôte. Couper la cible de
recette, vérifier la réception et l’acquittement puis restaurer et confirmer la résolution.
Le choix du relais, de l’opérateur et de la fréquence revient au propriétaire.

## Pile autonome : API native ou supervision distincte

La pile indépendante reste disponible pour une API exécutée directement sur Debian ou un déploiement séparé.
Elle utilise les mêmes secrets, mais publie les interfaces uniquement sur loopback :

| Interface | URL locale | Authentification |
| --- | --- | --- |
| Grafana | `http://localhost:3001` | `histae-admin` et le mot de passe fichier Grafana |
| Prometheus | `http://localhost:9090` | Accès local uniquement |
| Alertmanager | `http://localhost:9093` | Accès local uniquement |

Préparer les secrets avec le script ci-dessus, puis définir dans `.env` :

```ini
METRICS_ENABLED=true
METRICS_HOST=0.0.0.0
METRICS_PORT=9091
```

Un listener natif lié à `127.0.0.1` n’est pas accessible par le bridge Docker : limiter le port 9091
au réseau de supervision avec le filtrage de l’hôte. Redémarrer l’API native, puis :

```bash
sudo docker compose --env-file .env -f docker-compose.observability.yml up -d --wait
```

Prometheus cible alors `host.docker.internal:9091`. Pour une API conteneurisée de production, ajouter
`-f compose.observability-container.yaml` et utiliser le même `HISTAE_BACKEND_NETWORK` que la pile API.
La configuration `prometheus.container.yml` utilise la même découverte DNS par réplique. Activer les métriques de cette API et la recréer.
Conserver la même sélection de fichiers Compose pour les commandes suivantes.

Cette pile autonome n’est pas raccordée aux routes `/monitoring/*` du dashboard. Prévoir un accès
administratif authentifié et un canal de notification avant son usage en production. Éviter de lancer une
seconde collecte autonome sur l’API dev si les trois services intégrés répondent déjà au besoin.

## Seuils initiaux

| Signal | Fenêtre et seuil | Sévérité |
| --- | --- | --- |
| Cible ou collecte persistante indisponible | 2 minutes | critique |
| Réponses `5xx` | plus de 2 % avec au moins 20 requêtes/10 min, pendant 5 min | critique |
| Latence p95 des réponses HTTP ordinaires | plus de 750 ms/10 min, au moins 20 mesures ordinaires, pendant 5 min | avertissement |
| Transferts en erreur ou expirés | au moins 3 en 10 min, pendant 1 min | avertissement |
| Livraison des alertes | au moins 3 échecs de requêtes webhook en 10 min ou cible Alertmanager indisponible pendant 2 min | critique |
| `401` + `403` | plus de 50/10 min, pendant 2 min | avertissement |
| `429` | plus de 20/10 min, pendant 2 min | avertissement |
| Dernière opération d’une dépendance | échec pendant 5 min après au moins un appel | critique |
| Erreurs d’une dépendance | plus de 20 %, au moins 5 appels/10 min, pendant 5 min | avertissement |
| Pool PostgreSQL | attente pendant 2 min ou occupation supérieure à 80 % pendant 5 min | avertissement |
| OTP Sweego non résolu | plus de 80 % de sa durée de vie pendant 2 min | avertissement |
| Dead letter | au moins une pendant 1 min | critique |
| Plus ancien événement outbox | 30 min ; push 2 min | critique ou avertissement |
| Maintenance | absente 10 min, en retard/bloquée 5 min, travail restant 15 min | critique ou avertissement |

Une alerte indique un symptôme, pas nécessairement sa cause. Ne pas augmenter un seuil ou une taille de pool avant
d’avoir identifié la saturation, la requête ou la dépendance concernée.

## Escalade et acquittement

En développement, la personne qui injecte l’incident acquitte et résout l’alerte dans Alertmanager. Pour un
environnement exploité :

1. une alerte critique doit être examinée sous 15 minutes ; sécuriser d’abord les données et éviter tout rejeu
   aveugle d’un effet externe ;
2. sans acquittement ou sans diagnostic sous 15 minutes supplémentaires, escalader au responsable de la plateforme ;
3. les avertissements sont examinés le jour ouvré courant, sauf hausse simultanée des `5xx`, dead letters ou retards ;
4. conserver l’heure, le nom de l’alerte, la cause, les actions et le retour à la normale, sans payload ni donnée
   personnelle ;
5. ne marquer résolu qu’après disparition du signal et vérification du workflow métier affecté.

Le propriétaire nominatif, le calendrier d’astreinte et le canal de notification doivent être décidés avant la
production. Cette décision opérationnelle ne doit pas être codée sous forme d’adresse personnelle dans le dépôt.

<a id="metrics-unavailable"></a>

## Cible de métriques indisponible

Vérifier `/health/live`, le processus API, `METRICS_ENABLED`, l’interface/port, puis la cible Prometheus. Si la cible
répond `401`, réaligner le même `METRICS_TOKEN` côté API et dans `.secrets/histae_metrics_token`, puis recréer le
conteneur Prometheus ; ne jamais afficher le token. Un échec du seul port 9091 n’autorise pas à rendre `/metrics`
public sur le port métier.

<a id="collection-failed"></a>

## Collecte persistante impossible

`histae_metrics_collection_success=0` signifie que la cible répond mais qu’au moins une lecture PostgreSQL de
l’outbox, des OTP ou de la maintenance a échoué. Vérifier `/health/ready`, PostgreSQL, le pool et le dernier code
d’erreur sûr. Restaurer la dépendance, puis confirmer que la jauge revient à 1 ; ne pas masquer l’alerte en retirant
les métriques persistantes.

<a id="http-errors"></a>

## Erreurs HTTP

Comparer les routes normalisées, le moment du déploiement, la disponibilité des dépendances et les événements de
logs sûrs. Un pic global avec dépendance en échec appelle d’abord le runbook de cette dépendance. Ne jamais activer
de logs contenant corps, query string, téléphone, token ou stack pour diagnostiquer.

<a id="http-latency"></a>

## Latence HTTP

Comparer débit, CPU/mémoire du conteneur, pool PostgreSQL et histogrammes de dépendance. Identifier une route normalisée, puis
suivre le [guide SQL](../database/sql-performance.md). Ne pas relever les timeouts avant d’avoir vérifié
verrous, plans SQL, saturation CPU/mémoire et taille des lots.

<a id="authentication-failures"></a>

## Échecs d’authentification et d’autorisation

Séparer `401` (session/credential invalide ou expiré) de `403` (origine, consentement ou droit refusé). Vérifier si
le trafic est attendu et si un déploiement mobile/admin vient d’avoir lieu. En cas d’abus probable, conserver les
limites, vérifier le proxy de confiance et bloquer en amont sans journaliser les identifiants de victime.

<a id="stream-outcomes"></a>

## Durée des flux et prérequêtes

Les compteurs HTTP indiquent les statuts à l’ouverture. Le p95 HTTP utilise uniquement
`histae_http_request_duration_seconds` et son propre nombre de mesures.
Les histogrammes `histae_stream_open_duration_seconds` et `histae_stream_lifetime_seconds`
séparent la préparation des en-têtes et la vie du corps. Le label `kind` vaut `sse` ou `download`.
Le compteur `histae_stream_lifetime_seconds_count` distingue les fins normales côté serveur
(`completed`), abandons du corps (`cancelled`), erreurs locales (`error`) et expirations
(`timeout`). Une fin normale ne prouve pas l’enregistrement sur l’appareil. Un abandon SSE
est fréquent. Pour les téléchargements, corréler les erreurs avec le disque, les délais de
lecture et les redémarrages. Une interruption après 200 ne doit pas être additionnée aux 5xx.

Les prérequêtes restent hors de l’admission applicative. Contrôler séparément
`histae_cors_preflights_total{origin="allowed"}` et `origin="denied"`. Le label reflète
uniquement la décision d’origine. Aucune valeur d’origine, IP ou URL n’est publiée.
Avant toute limitation en amont, comparer le débit légitime, les temps de réponse et les
coûts au niveau du proxy. Tester les navigateurs et le cache CORS sur la recette.

<a id="rate-limit"></a>

## Limitation de débit

Identifier les routes normalisées concernées et contrôler Valkey si le mode distribué est actif. Un `429` attendu
sous attaque prouve que la protection agit ; une hausse sur trafic légitime demande de corriger le client ou de
mesurer le budget, pas de supprimer immédiatement la limite.

<a id="dependency-down"></a>
<a id="dependency-errors"></a>

## Dépendance indisponible ou instable

Le label `dependency` appartient à la liste fermée `postgres`, `redis`, `object_storage`, `sweego`. Vérifier son healthcheck, réseau, TLS, credentials et quotas sans imprimer de secret. Pour S3 et les achats natifs,
préserver les traces PostgreSQL et laisser l’outbox/réconciliation reprendre ; ne pas relancer un POST dont l’issue
est incertaine. Vérifier l’état et la mémoire du conteneur Valkey avant un redémarrage.
Les commandes de l’application suivent la liste autorisée dans `docker/valkey/users.acl`. Une erreur
d’autorisation peut aussi indiquer que le client et le manifeste Valkey proviennent de versions différentes.
Une panne Valkey entraîne un `503` sur les routes qui appliquent un quota.

<a id="postgres-pool"></a>

## Pool PostgreSQL sous pression

Comparer les séries par `instance`. Pour `histae_postgres_pool_connections`, `active` vaut
`total` moins `idle` et `waiting` compte les acquisitions en cours. Les connexions libres
ne contribuent pas au seuil de saturation de 80 %. Après trois secondes sans réponse de la
collecte SQL, l’exporteur publie encore ces jauges locales et indique l’échec de la collecte.
Contrôler les transactions longues, les verrous, la durée des requêtes et les processus concurrents.
La métrique `histae_postgres_pool_max_connections` indique le plafond principal effectif de l’API
(12 au maximum). Chaque API et chaque worker outbox ajoutent quatre sessions de verrous.
Corriger les transactions longues et vérifier le [budget global](../database/database.md#dimensionner-postgresql-avant-réplication)
avant de modifier la concurrence ou les effectifs.

<a id="sweego"></a>

## Livraison Sweego en retard

Vérifier les erreurs de dépendance, l’état des callbacks signés et les états `pending/accepted/unknown`. `sent` ne
prouve pas la réception au téléphone. Ne jamais rejouer automatiquement un POST après une issue incertaine ; le
callback ou une nouvelle demande utilisateur selon les règles OTP doit résoudre le parcours.

<a id="dead-letters"></a>

## Dead letters

Ouvrir la liste protégée `GET /api/admin/outbox/dead-letters`, sans chercher de payload dans les logs. Corriger la
cause puis utiliser la reprise avec authentification récente et audit ; motif requis pour un admin, facultatif
pour le superadmin. L’abandon de `account.erase` est interdit ; `photo.delete` reste non abandonnable tant que la photo existe. Une dead letter
push peut être abandonnée selon le contrat. Confirmer ensuite consommation et résultat métier.

<a id="outbox-delay"></a>

## Retard outbox

Vérifier qu’un worker est actif, ses claims/renouvellements, la dépendance visée et `work_remaining`. Lancer une
worker outbox si aucun ne tourne ; ne jamais modifier directement le statut ni exécuter l’effet externe
hors du dispatcher idempotent. Voir [Exploitation](operations.md#outbox-et-reprises-operateur).

<a id="maintenance"></a>

## Maintenance absente, bloquée ou bornée

Les séries de maintenance utilisent `maintenance_job` pour `matches`, `photos`, `privacy` et
`outbox`. Prometheus conserve `job="histae-api"` pour la cible. Mettre à jour ensemble
les règles, les tableaux de bord et les requêtes personnalisées. Les répliques lisent
les mêmes statuts persistants. Utiliser un maximum par tâche pour les regrouper.

Vérifier `MAINTENANCE_MODE`, le planificateur et le dernier état enregistré.
Si `work_remaining=1`, consulter `histae_maintenance_last_failed_items` avant d’augmenter
les lots. Corriger la cause d’un nettoyage incomplet puis relancer la passe. Ne pas supprimer
manuellement un état `running` ancien. Les [relectures Apple et Google](../features/store-billing.md#exploitation)
sont planifiées pendant la [maintenance](operations.md#maintenance-reguliere).

<a id="test-controle-des-alertes"></a>

## Test contrôlé des alertes

`alerts.test.yml` injecte des séries synthétiques. Le test vérifie les alertes, y compris les délais de
téléchargement, les refus de livraison et l’exclusion des connexions longues du p95 HTTP. Exécuter `promtool test rules` après toute modification.

Pour tester la livraison, exécuter `bash scripts/verify-alert-webhook.sh` ou la suite
`bash scripts/verify-local-services.sh`. Le premier lanceur crée un Alertmanager jetable sans réseau
externe et un récepteur Node sur la même boucle locale. Il utilise un fichier d’URL fictif et
raccourcit les délais de groupement. Il injecte `HistaeWebhookTest` via l’API d’Alertmanager,
puis vérifie le refus 503, la nouvelle tentative et la résolution de la même alerte. Il ne lit aucun secret de la pile.

Pour vérifier toute la chaîne locale, arrêter volontairement **l’API seulement** pendant plus de deux minutes,
observer `HistaeMetricsUnavailable` dans Prometheus puis Alertmanager, suivre le runbook ci-dessus, redémarrer l’API
et vérifier la résolution. Ne jamais arrêter PostgreSQL, Valkey ou S3 partagés pour ce test. Archiver seulement
le nom de l’alerte et les horodatages, sans capture contenant une configuration ou un secret.

## Instrumentation des adaptateurs Rust

Les compteurs sont branchés sur les clients utilisés par l’API : envois Sweego,
opérations S3, commandes Valkey, acquisition des connexions PostgreSQL, sondes SQL et commandes de transaction (BEGIN/COMMIT/ROLLBACK).
Les durées incluent les reprises internes du client. PostgreSQL compte des opérations d’accès et
commandes de transaction, pas chaque instruction SQL individuelle. Les refus métier ne sont pas comptés comme des pannes de stockage.
Le runtime expose son identité Rust, sa durée de fonctionnement et sa mémoire RSS.
Ces compteurs ne doivent pas être interprétés comme un nombre de requêtes SQL. Une erreur HTTP conserve aussi ses compteurs et un événement sûr
`http_request_failed`. Les labels restent bornés et aucun payload, SQL, secret ou identifiant client
n’est enregistré dans les métriques des dépendances.


<a id="sms-safety"></a>

## Protection des crédits SMS

`HistaeSweegoTrafficSpike` indique un pic absolu ou relatif des tentatives réservées ;
`HistaeSweegoSendingSuspended` indique l’arrêt global. Consulter l’onglet **SMS Sweego** (`/sms-safety`)
du dashboard, vérifier le trafic puis suspendre si nécessaire. Les plafonds par numéro (5/heure, 10/24 h
par défaut) restent appliqués même sans supervision. Une reprise ne réinitialise aucun compteur.
Le seuil de pic est configurable via `SMS_ALERT_SPIKE_5M`. Le panneau Grafana complète la lecture
avec les compteurs globaux ; agréger les copies inter-instances avec `max`, pas `sum`.
Voir le [guide complet](../features/sms-safety.md) pour le mode secours et les limites de preuve.

## Achats natifs

File outbox `store_billing`, acquittements Google et relectures en retard : [runbook](../features/store-billing.md#exploitation).

## Relais des événements mobiles

Le probe HTTP de readiness continue de tester les commandes Valkey nécessaires
aux quotas. Une panne isolée d’abonnement ne retire pas des endpoints HTTP
utilisables du trafic. Une nouvelle ouverture SSE reçoit 503 pendant cette
panne. Une panne de commandes reste soumise à la politique de refus des quotas.

| Mesure | Utilisation |
|---|---|
| `histae_realtime_relay_up` | État du relais de l’instance API, distinct du PING de commandes |
| `histae_realtime_interruptions_total`, `histae_realtime_reconnects_total`, `histae_realtime_reconnect_errors_total` | Coupures, retours et échecs de réabonnement |
| `histae_realtime_overflow_total`, `histae_realtime_invalid_total` | Débordement du tampon de 256 messages et événement non interprétable |
| `histae_sse_active`, `histae_sse_lagged_total`, `histae_sse_rejected_total` | Occupation, retard dépassant 128 événements et refus |
| `histae_realtime_published_total`, `histae_realtime_publication_errors_total` | Publications du processus et échecs après éventuel rejeu technique |

Ces métriques ne portent aucun identifiant de compte ou de match. Le listener
de métriques de l’API ne collecte pas les compteurs d’un autre processus.
Vérifier également le retard et les échecs définitifs de l’outbox.
Un relais à 1 n’exclut pas une panne du producteur. Pour `realtime.invalidate`,
le passage en échec définitif change la révision du compte ciblé. Vérifier la
reconnexion et la relecture sur un client de recette. Ne pas effacer
`realtime_loss` ni réinitialiser manuellement la file. Un rejeu opérateur
peut produire un doublon et suit le [runbook](operations.md#outbox-et-reprises-operateur).

`HistaeRealtimeDisconnected` signale un relais à zéro pendant une minute.
Contrôler le réseau interne, TLS et l’autorisation SUBSCRIBE du canal mobile.
La sonde demande un acquittement sur ce socket toutes les dix secondes.
La reprise commence à 250 ms, double jusqu’à 10 s et ajoute moins de 50 %
d’aléa. Vérifier la remontée du relais puis une publication avec deux
clients de test. `HistaeRealtimeLoss` signale des pertes connues sur cinq
minutes. Séparer la saturation globale des clients trop lents avant toute
modification de capacité. Une reconnexion déclenche une relecture HTTP.

Les plafonds de 512 flux par processus et trois par compte sont locaux.
Compose démarre par défaut une seule API. Avec N réplicas, un compte
peut ouvrir jusqu’à 3 × N flux. Une limite globale demanderait un bail
distribué, son renouvellement et une politique de partition. Ne pas présenter
ce plafond local comme une garantie globale contre les abus.
