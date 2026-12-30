# Analyse statique de STAT-21 à STAT-30

Revue locale du 30 décembre 2026 à partir de `dbacdff`, avec le retrait du service de
notification externe en cours. Les dix constats restent **ouverts**. Les références
désignent les chemins de code examinés. Les scénarios de concurrence sont déduits de
l’ordre des opérations et restent à reproduire sur des données fictives. Les tests de
supervision exécutés pour le retrait du service ne valident pas ces scénarios.

## Priorité haute

### STAT-21 — Une purge peut supprimer un événement remis en file

La [purge de l’outbox](../../src/outbox/pg.rs#L192) sélectionne les événements terminés
ou écartés depuis sept jours. Le `DELETE` extérieur ne vérifie que leur identifiant.
La [réconciliation](../../db/014_maintenance.sql#L26) peut réutiliser le même identifiant,
repasser l’événement à `pending` et décaler la prochaine échéance de six heures.
Si la purge a sélectionné l’ancienne version et attend la fin de cette écriture,
elle peut supprimer la nouvelle tâche. Le risque existe aussi pour une
[remise en file manuelle](../../src/outbox/pg.rs#L44).

**Correction et test proposés.** Verrouiller les candidats avec `FOR UPDATE SKIP LOCKED`
et revérifier statut et date sur la ligne supprimée. Sur deux connexions PostgreSQL,
maintenir une remise en file ouverte pendant la purge puis valider les deux transactions.
L’événement doit rester en attente, tandis qu’un témoin réellement ancien doit disparaître.

### STAT-22 — La rétention peut effacer une décision de découverte renouvelée

Le [dépôt de découverte](../../src/discovery/pg.rs#L384) remplace une décision expirée
sur la même paire de comptes. La [rétention](../../db/001_schema_postgres.sql#L1704)
sélectionne les paires expirées sans verrouiller les lignes, puis supprime par paire.
Si une décision vient d’être renouvelée pendant l’attente, sa clé reste identique.
L’utilisateur peut revoir un profil déjà traité ou perdre un « J’aime » récent.

**Correction et test proposés.** Ajouter une migration qui verrouille les candidats
et contrôle encore `expires_at` dans le `DELETE`. Étendre le
[test de découverte](../../tests/discovery_postgres.rs#L404) pour faire se chevaucher
la purge et le renouvellement. Vérifier la décision et sa nouvelle échéance de 30 jours.

### STAT-23 — Une erreur de stockage bloque la prochaine photo

Après la [réservation](../../src/media/pg.rs#L67), un échec du codec libère la ligne,
mais un [échec de stockage](../../src/media/service.rs#L183) laisse la photo en
`processing`. La même clé et toute nouvelle clé sont alors refusées. La
[maintenance](../../src/media/maintenance.rs#L13) attend au moins 30 minutes avant
de reprendre la photo, puis la [suppression](../../src/media/pg.rs#L263) consomme
la clé. Un utilisateur peut donc rester bloqué après une indisponibilité brève.

**Correction et test proposés.** Distinguer une tentative échouée d’une publication
réussie, rendre le nouvel essai possible et prévoir le nettoyage durable de l’objet
si le résultat du PUT est incertain. Simuler un stockage qui échoue avant écriture
puis après écriture. Vérifier la reprise, l’absence d’objet orphelin et la conservation
de l’ancienne photo jusqu’à activation de la nouvelle.

### STAT-24 — Une boutique désactivée peut épuiser les reprises déjà en file

La migration 014 filtre les nouvelles relectures. Pour les événements existants,
le [service](../../src/billing/stores/service.rs#L177) refuse un fournisseur désactivé
avec `Unavailable`. Le [worker](../../src/billing/stores/worker.rs#L11) le traite
comme une indisponibilité temporaire et [consomme les essais](../../src/outbox/pg.rs#L166).
Après dix échecs, une simple réactivation ne relance plus les notifications, acquittements
ou relectures en échec définitif. La [planification](../../db/014_maintenance.sql#L21)
ignore également les événements qui attendent une décision opérateur.

**Correction et test proposés.** Distinguer une suspension de configuration d’une panne
du fournisseur. Différer sans épuiser les essais, avec une date de reprise et un état
visible. Simuler onze passages avec une boutique coupée, puis sa réactivation. Contrôler
la reprise et le traitement continu des événements de l’autre boutique.

## Priorité moyenne

### STAT-25 — Des événements perdent des essais avant le premier traitement

Le [worker](../../src/outbox/worker.rs#L22) réserve 50 événements mais n’en traite
que cinq à la fois. [Chaque réservation](../../src/outbox/pg.rs#L76) incrémente
`attempts` et démarre un bail de cinq minutes. Le [renouvellement](../../src/outbox/worker.rs#L370)
commence seulement à l’entrée dans le traitement. Un second worker peut reprendre la
fin du lot si les premières vagues sont lentes. Un arrêt brutal produit le même effet.
La vérification du propriétaire évite un acquittement tardif, mais les essais sont déjà comptés.

**Correction et test proposés.** Réserver selon les places disponibles ou compter
l’essai au démarrage effectif. Utiliser deux workers, une concurrence de un et un bail
court. Vérifier qu’un événement resté en attente locale conserve son budget de reprises.

### STAT-26 — Le reliquat de purge de l’outbox disparaît du suivi

Quand la purge atteint sa limite, [le worker](../../src/outbox/worker.rs#L249)
marque du travail restant mais avance `last_purge_at` d’une heure. Une passe ordinaire
peu chargée [réécrit le statut](../../src/outbox/worker.rs#L270) dès la minute suivante.
Le reliquat peut donc rester invisible pendant presque une heure et ne jamais satisfaire
les 15 minutes de [l’alerte](../../observability/prometheus/alerts.yml#L143).

**Correction et test proposés.** Conserver séparément le reliquat de purge jusqu’à
une passe de nettoyage non saturée, ou programmer une reprise rapprochée. Simuler une
purge pleine puis plusieurs cycles sans événement et contrôler le statut après 16 minutes.

### STAT-27 — Deux passes photo peuvent reprendre les mêmes objets

La [réservation](../../src/media/pg.rs#L321) date tout le lot en une fois. Le
[traitement séquentiel](../../src/media/maintenance.rs#L106) peut durer plus que les
cinq minutes avant reprise. À quatre secondes par suppression, 100 objets prennent
400 secondes, dans la limite de [dix secondes par requête](../../src/media/s3.rs#L16).
Une autre passe peut reprendre les derniers objets. Le stockage tolère la répétition
mais les appels et les compteurs peuvent être doublés.

**Correction et test proposés.** Limiter le nombre d’objets réservés à l’avance,
renouveler la réservation ou attribuer un identifiant de tentative. Simuler deux
passes et un stockage lent. Vérifier une seule progression comptabilisée par objet.

### STAT-28 — Les compteurs d’acquittements ne couvrent pas les mêmes achats

Lors du [remplacement d’un abonnement Google](../../src/billing/stores/pg.rs#L68),
l’ancienne ligne devient `superseded` sans changement de son acquittement.
La [vue des boutiques](../../src/billing/stores/administration/pg.rs#L18) compte encore
cette ligne si elle est non acquittée. Le [statut opérationnel](../../src/operations/status.rs#L111)
l’exclut, tout comme le planificateur. Le dashboard peut afficher une action en attente
tandis que la jauge d’alerte vaut zéro.

**Correction et test proposés.** Partager un prédicat métier pour les actions encore
requises et distinguer l’historique. Remplacer un achat non acquitté par un achat
acquitté, puis comparer les deux vues et la jauge Prometheus.

### STAT-29 — Une réponse tardive peut invalider un jeton push neuf

Les envois concurrents utilisent le même cache. À réception d’un
[401 du fournisseur](../../src/notifications/push.rs#L256), le client vide le cache
sans vérifier que le jeton refusé est encore le jeton courant. Si une autre requête
a déjà [renouvelé le jeton](../../src/notifications/push.rs#L304), le prochain envoi
relance inutilement l’authentification et attend le verrou du cache.

**Correction et test proposés.** Invalider uniquement la génération utilisée par
l’envoi refusé. Retarder une seconde réponse 401 dans le transport simulé, renouveler
le cache entre les réponses et vérifier que l’envoi suivant réutilise le nouveau jeton.

### STAT-30 — Le proxy intercepte le rechargement de la page Supervision

Le dashboard utilise `BrowserRouter` et déclare `/monitoring` dans
`histae-dashboard/src/routes/AppRoutes.tsx:97`. Le proxy capture aussi cette URL exacte
dans `histae-reverse-proxy/Caddyfile:164` puis demande une autorisation à l’API avant
le routage. La [politique de l’API](../../src/identity/admin/http.rs#L245) exige
un sous-chemin Grafana ou Prometheus. Un superadmin peut ouvrir la page par navigation
interne mais recevoir un refus lors d’un rechargement direct. Les redirections des deux
outils sans barre finale se trouvent elles aussi après ce contrôle.

**Correction et test proposés.** Réserver la page exacte au dashboard et normaliser
les deux chemins d’outils avant la vérification de leur sous-chemin. Vérifier derrière
un proxy isolé la navigation directe, le rechargement et les redirections, avec les deux
rôles et sans session. Conserver la vérification serveur sur chaque requête aux outils.
