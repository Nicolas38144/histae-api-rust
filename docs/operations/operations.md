# Exploiter l’API

| Processus | Exécution |
| --- | --- |
| `api` | HTTP métier et SSE, listener métriques privé si configuré. Service permanent. |
| `outbox` / `outbox-worker` | Exécute les intentions durables et leurs reprises. Service permanent. |
| `maintenance` | Applique les échéances et rétentions et programme des réconciliations. Une passe bornée. |
| `db-migrate` / `migrate` | Installe ou vérifie le schéma et répare les index. Une exécution. |
| `photo-codec` | Traite les images via le socket partagé avec l’API. Service permanent. |
| `store-verifier` | Vérifie les achats et les notifications des stores sur le réseau privé. Contrôler aussi les [parcours réels](../features/store-billing.md). |
| `rustfs-init` | Initialise le bucket privé et l’identité applicative. Une exécution. |
| `storage-init` | Vérifie le bucket. Voir [le bootstrap S3](../deployment/production-secrets.md#initialiser-le-bucket-privé). |
| `phone-blocklist-sync` | Rafraîchit les observations de numéros publics. Une exécution. |
| `admin-bootstrap` | Émet un jeton d’enrôlement. Voir [Administration](../features/administration.md). |

Compose utilise `MAINTENANCE_MODE=disabled` pour l’API et `worker` pour outbox et
maintenance. L’ancienne valeur `api` est acceptée par le parseur. La planification relève
du déploiement. Chaque processus a ses propres connexions et mesures locales.

<a id="maintenance-reguliere"></a>

## Choisir la pile à inspecter

Depuis la racine de l’API, définir `PROD` dans le terminal utilisé pour les commandes suivantes.
Conserver le nom du projet et les fichiers Compose réellement employés au déploiement.

```bash
PROD=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml)
"${PROD[@]}" ps --all
```

Pour une installation avec supervision intégrée, ajouter `-f compose.production-observability.yaml`
à la liste des fichiers. Pour un incident, passer directement au
[diagnostic](#diagnostiquer-une-indisponibilité).

## Planifier la maintenance

Une fois les dépendances démarrées, cette commande lance une passe réelle.

```bash
"${PROD[@]}" --profile jobs run --rm --no-deps -T maintenance
```

Cette passe traite les échéances des matchs, les rappels, les photos et la rétention. Elle
programme les relectures d’achats dues dans l’outbox. Une erreur de planification laisse les
trois autres traitements terminer et entraîne un code de sortie en échec.
Un nettoyage photo partiel conserve la date du dernier succès, compte les échecs séparément
et signale `maintenance_partial_failure`. `work_remaining=true` indique un budget atteint
ou du travail à réessayer. Une passe concurrente sans verrou ne remplace pas l’exécution
en cours. Régler la fréquence d’après la
progression et le retard observé. Lancer également [l’import des listes SMS](../features/phone-blocklist.md#exploitation)
sur sa propre fréquence.

Compose laisse 60 s aux processus Rust pour s’arrêter. Les plafonds successifs sont de 30 s
pour les tâches, 5 s pour le serveur de métriques, 10 s pour la fermeture des ressources
et 5 s pour Tokio. Prévoir la même marge dans le superviseur externe.

Sur Debian avec systemd, exemple de service local

```ini
[Unit]
Description=Maintenance Histae API
Requires=docker.service
After=docker.service

[Service]
Type=oneshot
WorkingDirectory=/opt/histae-api-rust
ExecStart=/usr/bin/docker compose --env-file .env -f compose.yaml -f compose.production.yaml --profile jobs run --rm --no-deps -T maintenance
```

Adapter le répertoire au déploiement. Enregistrer sous `histae-maintenance.service` et
créer `histae-maintenance.timer` avec `OnCalendar=*-*-* *:00/5:00` et `Persistent=true`
dans `[Timer]`, puis `WantedBy=timers.target` dans `[Install]`. Cinq minutes est un point de
départ. Activer après vérification d’une passe.

```bash
sudo systemctl daemon-reload
sudo systemctl start histae-maintenance.service
sudo journalctl -u histae-maintenance.service -n 50 --no-pager
sudo systemctl enable --now histae-maintenance.timer
```

Arrêter le timer et attendre la fin d’une passe active avant une restauration. Programmer les
reprises d’après le statut et les compteurs métier, disponibles dans `GET /api/admin/metrics`.

<a id="outbox-et-reprises-operateur"></a>

## Reprendre l’outbox

Le worker réclame les événements avec `SKIP LOCKED` et renouvelle les leases avant les effets
externes puis toutes les 100 secondes pendant un traitement long pour un bail
de cinq minutes. Un échec de renouvellement abandonne le traitement sans
acquittement. Une tentative est comptée lorsque le traitement commence et que le worker
confirme qu’il détient encore la réservation. Un renouvellement périodique ne consomme aucun essai.
La mise à jour finale exige le même propriétaire. Le lot maximal est de 50
pour cinq handlers simultanés. Un effet externe déjà accepté peut survivre à
une interruption. Conserver les clés de déduplication et la réconciliation.
Après dix tentatives en erreur, examiner les échecs définitifs. La rétention
des tâches résolues est de sept jours. Les événements réessayables sont replanifiés avec backoff borné. Les échecs terminaux
vont en dead letter. Le stockage durable et les checkpoints en PostgreSQL survivent au redémarrage.

Si une boutique est désactivée, le worker laisse ses notifications ouvertes et les tâches
liées à ses abonnements en file sans consommer d’essai. Elles restent visibles dans les
indicateurs de retard. Vérifier la configuration de la boutique avant de diagnostiquer
un retard. Redémarrer le worker avec la boutique réactivée pour reprendre ces événements.
Les échecs définitifs déjà enregistrés nécessitent toujours une décision opérateur.

Corriger la dépendance, diagnostiquer l’événement avec les codes normalisés et utiliser les
[routes administratives de reprise](../api/http-contract.md#exploitation-et-reprises).
L’authentification récente et l’audit s’appliquent aux reprises. Les événements d’effacement
et de facturation, ainsi que les suppressions photo encore requises, ont des garde-fous d’abandon.
Une tâche d’envoi push acquittée représente le résultat du fournisseur. Le client relit les
notifications ou ressources autorisées selon son parcours.

<a id="diagnostic-de-demarrage"></a>

## Diagnostiquer une indisponibilité

[Définir `PROD`](#choisir-la-pile-à-inspecter), puis identifier le premier service en échec.

```bash
"${PROD[@]}" ps --all
"${PROD[@]}" logs --since=10m --tail=100 migrate rustfs-init storage-init photo-codec store-verifier api outbox-worker
```

`/health/live` teste le serveur HTTP. `/health/ready` interroge PostgreSQL, Valkey et le
stockage requis par l’instance, avec un cache de trois secondes et un budget de quatre secondes.
Les échecs renvoient `503 dependency_unavailable`. En développement natif, les dépendances
facultatives suivent la configuration de l’API.

| Symptôme | Vérification |
| --- | --- |
| `migrate` échoue | Rôle, accès TCP, certificat, schéma compatible et index. Voir [PostgreSQL](../database/database.md). |
| `redis_connection_failed` ou quotas indisponibles | DNS privé, TLS, authentification, mémoire et délais. Valkey sert aux quotas et au relais SSE. |
| `photo-codec` reste indisponible | Vérifier le résultat du contrôle de santé, la création du socket et son montage partagé avec l’API. Un dépassement de délai seul ne donne pas la cause. |
| `store-verifier` ne démarre pas | Vérifier les trois [fichiers TLS](../deployment/production-secrets.md#tls-interne) et leur lisibilité dans le conteneur, même si les achats sont désactivés. |
| `rustfs-init` échoue | Vérifier les deux secrets racine existants et la configuration du bucket avant de relancer l’initialisation. |
| `storage-init` échoue | Nom TLS, identité, bucket existant et accès par `storage-internal`. |
| API saine côté conteneur, requête proxy en échec | Alias edge, routage, origine et proxy approuvé. Vérifier readiness depuis les deux chemins. |
| `migrate`, `rustfs-init` ou `storage-init` terminé | Vérifier le code de sortie. Zéro indique une tâche terminée normalement. En cas d’erreur, lire ses journaux avant de redémarrer les services dépendants. |
| Inscription bloquée avec `legal_documents_unavailable` | Vérifier les quatre publications dans le [catalogue](../database/legal-catalog.md). Une page publique lisible ne suffit pas à établir leur disponibilité. |
| Lecture des six fiches impossible | Vérifier les [fonctions SQL du catalogue](../database/database.md#base-existante), le rôle superadmin, puis `documents` et `overview` sur la réponse administrative. |
| Lien d’archive inaccessible | Vérifier la version `ed-…`, la langue, la réponse de `/api/public/legal` et le routage du domaine public. |
| Changement de `.env` sans effet | Fichier réellement interpolé, overrides et recréation du service. |
| OTP accepté, SMS absent | Worker, `identity.otp.send` ou `identity.web_otp.send`, budgets, listes publiques et état fournisseur. |

Les logs structurés contiennent l’événement, les codes normalisés et le contexte technique.
Corréler côté intégrateur avec `X-Request-ID`. Préserver la confidentialité des corps,
cookies, jetons et numéros de téléphone. Voir [Supervision](observability.md) pour les métriques et
procédures d’alerte.
