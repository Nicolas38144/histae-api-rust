# Architecture du backend

Le dépôt contient un crate Rust organisé par domaine. Axum reçoit HTTP, Tokio exécute les tâches
asynchrones et SQLx donne accès à PostgreSQL. [Le contrat HTTP](../api/http-contract.md) définit les
projections, codes d’erreur et garanties de rejeu visibles par un intégrateur.

## Entrées et dépendances

`src/bin/` expose les binaires. `src/app/` charge la configuration, compose les services et supervise
les tâches. L’[assemblage API](../../src/app/api/router.rs) monte les routeurs et partage les ressources
initialisées par [resources.rs](../../src/app/api/resources.rs). Outbox et maintenance ont un
assemblage propre. [Exploitation](../operations/operations.md) décrit leur lancement.

Dans un domaine, `domain.rs` porte les types et règles locales, `service.rs` les cas d’usage,
`store.rs` le port de persistance et `pg.rs` les transactions et projections. Le transport
`http.rs` valide les entrées, applique les autorisations et traduit les erreurs en `ApiError`.
Les services dépendent des ports. Les dépôts PostgreSQL possèdent le SQL et les verrous des
transactions qu’ils exécutent.

| Modules | Responsabilité |
| --- | --- |
| `identity` | OTP et sessions mobiles/web, WebAuthn admin, protection SMS |
| `profiles`, `catalog`, `localization` | Profil, consentements, préférences, catalogues et projections traduites |
| `discovery`, `matches` | Présence, candidats, décisions, matchs, messages et échéances |
| `media`, `moderation` | Réservations d’upload, codec, stockage privé et revue |
| `billing`, `advertising` | Droits effectifs, vérification des achats et récompenses publicitaires |
| `notifications`, `outbox` | Notifications durables, livraison push et diffusion SSE |
| `privacy`, `reports`, `administration` | Droits et effacement, signalements, gestion et audit administratifs |
| `config`, `http`, `infra`, `operations`, `shared` | Configuration, middleware, adaptateurs communs, télémétrie et utilitaires |

## Dates et horodatages

SQLx associe les colonnes PostgreSQL `DATE` à `time::Date` et les colonnes `TIMESTAMPTZ`
à `time::OffsetDateTime`. Conserver les dates civiles sans fuseau, notamment les dates
de naissance. Normaliser les instants en UTC à la lecture. Les crédits changent de semaine
le lundi à 00 h UTC. Les périodes financières de l’interface d’administration restent calculées par PostgreSQL
dans le fuseau `Europe/Paris`.

Les [conversions partagées](../../src/shared/datetime.rs) préservent les formats des
clients et des données persistées. Pour les instants JSON, utiliser les adaptateurs Serde
`datetime::timestamp` et `datetime::optional_timestamp` avec `#[serde(with = "...")]`.
Ajouter `default` uniquement si le contrat accepte une clé absente. Utiliser
`wire_millis` pour les champs à trois décimales et `wire_micros` lorsque les six décimales
sont requises. Conserver la précision des curseurs PostgreSQL et les chaînes utilisées
pour les identifiants de déduplication et le cycle de revue Google Play.

Pour les dates importées, vérifier avant insertion que les valeurs sont finies et que
l’année ne dépasse pas 9999. Les durées métier signées utilisent `time::SignedDuration`.
Les délais réseau et les mesures de temps écoulé utilisent toujours les horloges monotones
de Rust et Tokio.

## État et effets externes

PostgreSQL fait autorité pour l’état des comptes et des transactions métier.
[Les tables](../database/database-usage.md) et [les rôles](../database/postgres-roles.md) décrivent
le stockage. Valkey porte les quotas de requêtes et le relais des événements SSE entre processus.
Les notifications persistantes sont en base. Un client reconnecté relit les ressources concernées.

Les effets différés sont inscrits dans l’outbox dans la transaction qui les déclenche. Le worker
réclame les événements par lots et conserve les checkpoints nécessaires aux reprises. Les lectures
ou écritures concurrentes d’une même paire de comptes partagent les verrous sur lesquels reposent
la création d’un match et le blocage. Les débits de continuation et la confirmation du match sont
atomiques. Les gardes transactionnelles sont dans les dépôts propriétaires, dont
[`identity/pg_guards.rs`](../../src/identity/pg_guards.rs) pour les verrous partagés.

L’API délègue le décodage des images au [codec Node/Sharp](../../tools/photo-codec/processor.cjs)
et la vérification App Store/Google Play au [vérificateur privé](../../services/store-verifier/README.md).
Les droits effectifs sont calculés dans PostgreSQL et les objets restent dans un bucket privé.
Un transfert S3 autorisé utilise une URL signée de durée bornée.

## Cycle de vie

Le [superviseur](../../src/app/lifecycle.rs) annule les tâches sur arrêt ou échec, draine leur nettoyage
puis force la terminaison à l’échéance. L’API termine les flux SSE avant de fermer les pools. Une
sortie inattendue du worker remonte au processus qui le supervise.

Les tests unitaires restent proches des invariants. Les [tests du dépôt](../../tests/README.md)
exercent séparément les contrats HTTP et les scénarios avec PostgreSQL, Valkey ou S3.

## Garanties transactionnelles et limites

Les modules restent dans le même crate. L’adaptateur PostgreSQL de match reconnaît
la contrainte de paire par son nom. Le service traite `PairExists` comme un
rejeu possible. Un autre conflit d’unicité ne conduit plus à retourner la paire.
Le port expose encore certaines erreurs génériques de base. Les isoler
complètement demanderait de migrer les contrats d’erreur de tous les domaines.

| Opération | Décision et état partagé |
|---|---|
| Création et blocage | Le verrou de paire ordonnée couvre le cas où le match n’existe pas encore. Le blocage ferme un match ouvert. Un déblocage ne le rouvre pas. |
| Lecture mobile et partage | Vérification du participant, du groupe de revue, des blocages et du cycle de vie. Pour lire l’historique, marquer les messages lus ou changer le partage, verrouiller le match, les comptes ordonnés puis la famille de session. Le retrait de partage doit rester possible sans photo. |
| Envoi | Après les gardes HTTP, le dépôt verrouille le match, les deux comptes puis la famille de session de l’expéditeur. Contrôle du JWT, de la famille et de l’échéance après attente. Même garde pour les rejeux avant la recherche de la clé. |
| Continuation | Le match, les comptes et la famille précèdent la lecture des accords requis, des abonnements et des portefeuilles. La pause de découverte ne retire aucun droit sur une conversation existante. |
| Clôture | Verrou du match, puis du compte et de la famille de la personne qui clôture. Un partenaire banni ne peut pas empêcher la clôture. |
| Accord | Verrou du compte, de la session puis verrou partagé de publication avant toute écriture positive. La preuve, le retrait de l’ancienne décision et les effacements associés sont atomiques. |
| Intention d’achat | Une opération du port `purchase_account` sérialise la vérification des droits et la création ou récupération de l’identifiant sur le compte. La validation distante demeure hors transaction. |

Les extracteurs transmettent l’acteur issu de la session authentifiée.
Les [mutations sensibles](backend-audit.md#seconde-consolidation-sur-f4a23c52)
ne font confiance à aucun identifiant de session fourni dans le corps.
Le verrou partagé sur la famille compare propriétaire, révocation, échéance
et validité du JWT à l’horloge SQL après attente. Sur les routes web communes,
la session correspondante est verrouillée par propriétaire et empreinte.
Aucun verrou SQL ne couvre un échange avec un store ou RustFS.

Pour ces opérations de conversation, une révocation déjà validée lors de la
prise du verrou entraîne un refus. Sinon, l’opération concurrente attend
son commit ou son annulation. Une expiration après la dernière vérification
ne peut pas annuler une réponse déjà émise. Les gardes HTTP restent nécessaires.
La liste des matchs et la lecture du quota restent des lectures sans verrou de famille.
Les lectures longue durée recontrôlent la session périodiquement. Ne pas déduire
qu’un logout annule toutes les mutations démarrées dans les autres domaines.

Les deux participants doivent être actifs pour que la conversation soit visible.
Le ban suspend l’accès mobile du partenaire, y compris les photos. Il ne détruit
pas l’historique, ne désactive pas la modération et ne supprime pas le droit
d’effacement. La clôture volontaire reste possible pour le participant actif.
Le déban ne restaure aucune session révoquée et ne rouvre aucun match terminé.
Le partenaire retrouve les conversations encore éligibles dans leur délai
initial. La décision d’ouvrir un historique expurgé distinct reste au produit.
Les notifications en attente réévaluent les deux comptes. Les paiements déjà
effectués doivent rester réconciliables même pendant un ban.

## Éditions légales

Le [catalogue](../database/legal-catalog.md) relie trois usages de la même base.

- **Lire un texte** — `legal_document` identifie les six textes. `legal_edition` conserve
  les éditions immuables et leurs traductions. La vue `legal_current` choisit le contenu
  à servir. Une édition peut être consultable avant l’ouverture des inscriptions.
- **Recueillir une décision** — `legal_publication` définit la version attendue, la date,
  la référence privée et le mode de chacun des quatre documents concernés. Un identifiant
  historique peut différer de la version de contenu. `user_consent` conserve la preuve liée
  à la décision. Les deux politiques informatives ont leur propre version courante.
- **Administrer** — `legal_draft` conserve les brouillons privés. Les fonctions de la
  [migration 013](../../db/003_function_postgres.sql) renvoient la synthèse des fiches et
  l’historique filtré par document. Elles vérifient le rôle du superadmin.

Le catalogue public ne lit aucune preuve. Le GET authentifié rapproche les dernières décisions
et les éditions gérées dans une seule requête. Les versions sont relues en base. Les requêtes d’identité, métriques, découverte et administration
résolvent leur version SQL dans la requête existante. Les sous-requêtes
indépendantes des candidats évitent une lecture du catalogue par profil.

Le superadmin est vérifié à l’entrée HTTP et dans la fonction SQL qui verrouille
le compte, la clé puis la session. Le verrou de publication sérialise les
éditeurs avec la validation 005 et les commandes dépendantes. La fraîcheur
est évaluée à l’horloge de la base après attente. La comparaison de version,
l’historique et le changement de référence partagent une transaction.
Les lecteurs déjà engagés peuvent terminer sur leur instantané antérieur.
Une nouvelle lecture après commit voit l’édition publiée. Les flux ouverts
recontrôlent les publications obligatoires à leur contrôle périodique.
Les [consignes de livraison](../database/adoption.md) couvrent le premier
passage et les limites de la reprise historique.

## Du commit au téléphone

| Signal | Mode | Récupération |
|---|---|---|
| Clôture et retrait de partage | Trigger PostgreSQL, une ligne `realtime.invalidate` par destinataire, `match.updated` avec les seuls champs autorisés | Invalidation locale, puis relecture |
| Expiration, blocage ou déblocage, ban ou déban, suppression logique et retrait d’un consentement | Même outbox, `matches.invalidated` sans indication du motif ni de l’autre compte | Éviction des données privées et relecture |
| Création du match, révélation positive, accord de continuation | Signal direct après commit | Relecture des droits avant affichage |
| Création et lecture de messages | Signal direct et état canonique PostgreSQL. Les notifications push suivent leur propre file | Relire les pages, dédupliquer par identifiant |
| Abonnement | `subscription.updated` via l’outbox transactionnelle sur changement de l’état présenté. Réconciliation indépendante du SSE | Relire les droits et le quota |

L’assemblage API active la livraison différée des invalidations pour éviter
l’ancien envoi direct concurrent. Le worker publie sans s’abonner lui-même.
Les tentatives réutilisent l’identifiant et la date de l’événement. Les
charges ne contiennent ni texte privé, ni numéro, ni URL. Une publication
reçue par une instance ne garantit aucune livraison au téléphone, ni à
toutes les autres instances. Une publication sans abonné est réessayable.
L’échec ultérieur de l’acquittement peut produire un doublon.

Les trois triggers d’abonnement couvrent les achats vérifiés, le plan interne
et les cadeaux. Changement de statut, échéance, renouvellement automatique,
remplacement ou retrait déclenchent une relecture. Une nouvelle vérification
identique, une planification ou un acquittement technique seuls ne la déclenchent
pas. Une clé par transaction et destinataire évite les doublons lors d’un
remplacement. Aucun signal direct supplémentaire. PostgreSQL décide des droits.

Le relais de lecture peut rester sain alors que le worker ne peut plus publier.
Le passage terminal d’une invalidation en `dead_letter` remplace alors un UUID
dans `realtime_loss` pour le destinataire encore actif, dans le même commit.
Cette table conserve au plus une ligne par compte, sans contenu métier. Une
suppression physique du compte la supprime aussi. La purge de la file ne
réinitialise pas le marqueur. Une enveloppe sans destinataire valide ne peut
pas être ciblée et requiert un diagnostic opérateur.

Après admission et avant `connected`, le serveur lit la session, ce marqueur
et le droit effectif. Il compare ce dernier et le marqueur à chaque contrôle
de session (25 secondes en fonctionnement normal). Un changement, une
révocation ou un contrôle en erreur ferment le flux. Une échéance naturelle
peut ainsi provoquer une relecture sans callback du store. Le client relit à
chaque connexion, y compris si la perte précède la prise de référence.
Le marqueur ne détecte pas la perte silencieuse d’un événement publié avec
succès. Les délais de retry, de reconnexion et de relecture restent à ajouter.

Le relais d’API réabonne la connexion dédiée après fin de flux, expiration
de la sonde, saturation ou message invalide. Un jeton annulable par génération
ferme les flux concernés indépendamment du tampon plein. Un flux lent qui
dépasse seulement son tampon de destinataire se ferme individuellement. La
durée de vie du permis HTTP borne le registre. Aucun verrou du registre
n’est conservé pendant une attente réseau.

Le curseur par activité ou par message n’enregistre pas les retraits, les
changements de lecture, ni une expiration sans écriture. Une révision simple
par conversation laisserait encore les suppressions et révocations à résoudre.
Un journal avec marqueurs de suppression introduirait de nouvelles règles de
rétention et de visibilité. Sans mesure démontrant que le coût de la reprise
le justifie, conserver la [relecture bornée](../api/mobile-transition.md).
