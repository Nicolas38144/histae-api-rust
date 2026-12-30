# Audit correctif de STAT-21 à STAT-30

Revue du 30 décembre 2026. Les constats portent sur le code avant correction.
Les tests utilisent des données fictives et des services locaux. Aucun nombre de
constats n’est exigé pour les revues suivantes. Retenir uniquement un défaut démontré
pour lequel une correction préserve les usages existants.

## Priorité haute

### STAT-21 — Conserver un événement remis en file pendant la purge

Une réconciliation peut remettre une ligne terminée en attente sans changer son
identifiant. La [purge](../../src/outbox/pg.rs) verrouille maintenant les candidats
disponibles avec `SKIP LOCKED` et revérifie le statut et la date dans le `DELETE`.
Le [test PostgreSQL](../../tests/outbox_postgres.rs) maintient une remise en file
ouverte sur une autre connexion. La purge supprime le témoin ancien et laisse
l’événement en attente après validation.

### STAT-22 — Conserver une décision de découverte renouvelée

La paire de comptes reste identique lors d’un renouvellement. La
[migration 015](../../db/015_retention_and_uploads.sql) protège les décisions
expirées par verrou et contrôle leur échéance au moment de la suppression.
Le [test de découverte](../../tests/discovery_postgres.rs) renouvelle une décision
dans une transaction encore ouverte pendant la purge. La décision conserve ses
30 jours de validité. Une fois de nouveau expirée, elle est bien supprimée.

### STAT-23 — Reprendre un envoi de photo après une erreur du stockage

Un échec du PUT laissait une photo en traitement, ce qui bloquait la suivante.
Le [service](../../src/media/service.rs) fait maintenant passer l’objet incertain
en suppression et la demande en `retryable` dans une [requête atomique](../../src/media/pg.rs).
L’empreinte reste liée à la clé. Un nouvel essai dispose de sa propre clé objet.
La maintenance peut donc retirer l’ancien objet sans toucher à la nouvelle photo.

Le [test du service](../../tests/media_integration.rs) simule un refus avant écriture
puis une réponse perdue après écriture. Il contrôle le conflit pour un autre fichier,
le maintien de la photo publiée, la réussite du troisième envoi avec la même clé
et la présence du seul nouvel objet dans le stockage simulé après nettoyage.
Un arrêt brutal avant l’enregistrement de l’échec reste couvert par la reprise
des traitements abandonnés après 30 minutes.

### STAT-24 — Suspendre les tâches d’une boutique désactivée

Les [paramètres du worker](../../src/app/outbox.rs) filtrent les notifications
ouvertes, réconciliations et acquittements concernés [avant la limite du lot](../../src/outbox/pg.rs).
Les autres tâches avancent. Les événements suspendus restent visibles en base
et reprennent après redémarrage avec la boutique activée. La rétention existante
des données de boutique reste applicable.

Le [test d’achats](../../tests/store_billing_postgres.rs) utilise le rôle outbox,
un lot d’une place et trois cas en tête de file, notification Apple, réconciliation
Apple et acquittement Google Play. Une notification de l’autre boutique avance.
Après onze passages supplémentaires, la réactivation rend la tâche suspendue
disponible avec son compteur intact.

## Priorité moyenne

### STAT-25 — Compter les tentatives au démarrage du traitement

Le [worker](../../src/outbox/worker.rs) réserve jusqu’à 50 événements pour cinq
traitements simultanés. Au démarrage, [PostgreSQL](../../src/outbox/pg.rs) vérifie le propriétaire
du bail, incrémente le compteur et renvoie la tentative qui détermine le délai de reprise.
Le [test à deux workers](../../tests/outbox_postgres.rs)
vérifie zéro tentative après reprise d’une réservation abandonnée, le refus de
l’ancien propriétaire puis une tentative après démarrage et renouvellement du bail.
Il vérifie aussi que le compteur renvoyé plafonne à 100.

### STAT-26 — Garder le reliquat de purge visible entre deux nettoyages

Le [worker](../../src/outbox/worker.rs) conserve le résultat de la dernière purge
indépendamment du nombre d’événements réservés. Le test à horloge contrôlée sature
deux lots, vérifie le signal après 16 minutes sans autre purge puis son extinction
à la purge suivante, une heure après la première.

### STAT-27 — Revérifier la réservation avant chaque suppression de photo

Un lot lent pouvait dépasser le délai de reprise de cinq minutes. La
[maintenance](../../src/media/maintenance.rs) renouvelle chaque réservation par
comparaison de son horodatage avant l’appel au stockage. Une réservation remplacée
est ignorée. Seule une ligne effectivement supprimée compte comme progression.
Le [test PostgreSQL](../../tests/media_integration.rs) simule six minutes entre deux
réservations. Il vérifie le refus de la première et une seule finalisation par objet.
La suppression objet reste idempotente en cas de panne entre stockage et base.

### STAT-28 — Exclure les achats remplacés du compteur d’acquittements

La [vue des boutiques](../../src/billing/stores/administration/sources.sql) conserve
l’historique mais exclut les abonnements remplacés du compteur, comme le
[statut opérationnel](../../src/operations/status.rs). Le [test Google Play](../../tests/store_billing_postgres.rs)
remplace un achat puis change l’acquittement de l’ancien dans une transaction.
Il vérifie que la requête du dashboard retourne le même compteur dans les deux cas.

### STAT-29 — Préserver un jeton push renouvelé après un refus tardif

Le [client push](../../src/notifications/push.rs) invalide uniquement l’instance
de jeton utilisée par l’envoi refusé. Le test conserve le premier jeton, provoque
un renouvellement puis rejoue l’invalidation tardive. Même si la chaîne de caractères
est identique, le nouveau jeton reste disponible sans troisième authentification.

### STAT-30 — Rendre la page Supervision accessible en navigation directe

Dans le dépôt `histae-reverse-proxy`, Caddy laisse le dashboard servir
`/monitoring` et `/monitoring/`. Il normalise les deux chemins d’outils par une
redirection 308. Chaque accès aux outils passe par le [contrôle de l’API](../../src/identity/admin/http.rs).
La désactivation ferme aussi les redirections.

Le test `sh tests/monitoring.sh` du proxy utilise Caddy sans réseau externe avec
des services simulés. Il vérifie la page, les redirections et les réponses des
deux outils sans session, en admin et en superadmin, supervision active puis
désactivée. Le test Rust de la politique contrôle séparément le rôle et l’origine
des requêtes de modification. Le navigateur et les fournisseurs réels ne font
pas partie de ces tests.
