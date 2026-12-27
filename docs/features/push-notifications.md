# Notifications push

[Configuration](../development/configuration.md#groupes-de-variables) · [Temps réel](../api/http-contract.md#appareils-et-temps-reel) · [Outbox](../operations/operations.md#reprendre-loutbox)

Les notifications FCM existent en français, anglais, espagnol et italien. Hors mode discret,
les alertes de match utilisent le prénom actuel du partenaire. Le serveur le relit au moment de
l’envoi, limite sa longueur et retire les caractères de contrôle et de direction du texte.
En mode discret, il utilise un libellé générique. Les messages, photos, réponses aux demandes et
notes administratives restent hors des notifications. Le prénom reste hors des données de routage.

<a id="user-choices"></a>

## Régler les préférences

`GET /api/users/me/notification-preferences` lit les préférences du compte. `PATCH` modifie uniquement
les champs fournis. Les six catégories sont actives par défaut et `discreet` est désactivé.
Une modification conserve les autres réglages, les désinscriptions et l’état de l’autorisation
du système. L’enregistrement de l’appareil reste une opération séparée. Le serveur verrouille le compte
et revérifie son état avant écriture pour empêcher la réapparition de préférences après un effacement.

| Catégorie | Types / canal Android |
| --- | --- |
| `messages` | `new_message` / `histae_messages` |
| `new_matches` | `new_match` / `histae_matches` |
| `continuations` | `continuation_requested`, `conversation_continued` / `histae_continuations` |
| `photos` | `photos_revealed` / `histae_photos` |
| `reminders` | `first_period_ending`, `match_expiring` / `histae_reminders` |
| `account_security` | `new_session`, `data_request_replied`, `support_case_updated` / `histae_account` |

Les identifiants de canaux Android font partie du contrat avec le mobile. L’appareil et le système
d’exploitation contrôlent l’affichage final.

### Mettre une conversation en sourdine

`GET /api/matches/{id}/notification-preferences` lit le choix du participant connecté.
`PUT` remplace ce choix pour l’ensemble de ses appareils sur un match encore autorisé.

| `muted` | `muted_until` | Résultat |
| --- | --- | --- |
| `false` | `null` | Réactivation |
| `true` | `null` | Sourdine sans échéance |
| `true` | Date future dans les 31 jours | Sourdine jusqu’à cette date |

Le partenaire ne reçoit aucune alerte sur ce réglage. Une sourdine expirée est lue comme inactive.
Une sourdine active couvre toutes les catégories du match. Aucun créneau silencieux récurrent
n’est prévu. Les messages, les compteurs de non-lus, les événements de la boîte de réception et
le flux SSE restent indépendants des notifications push.

L’export de données inclut les préférences du compte et la liste paginée des sourdines.
L’effacement supprime les deux ensembles par cascade. L’anonymisation efface aussi les préférences du compte.

## Déclencheurs et destinations

| Type | Déclencheur | Destination |
| --- | --- | --- |
| `new_match` | Un intérêt réciproque crée le match | Conversation |
| `new_message` | Nouveau message reçu et encore non lu | Conversation |
| `match_expiring` | Sept jours avant la fermeture pour inactivité | Conversation |
| `continuation_requested` | Le partenaire souhaite continuer et le destinataire n’a pas encore choisi | Conversation |
| `conversation_continued` | Les deux choix sont confirmés | Conversation |
| `photos_revealed` | Le partage des photos devient réciproque | Conversation et choix de partage |
| `first_period_ending` | Rappel unique dans les deux dernières heures de la première période de 24 h | Conversation |
| `data_request_replied` | Statut public, réponse publique, message de l’équipe ou export assisté disponible | Demande du titulaire ou fil associé |
| `support_case_updated` | Réponse publique ou changement de statut d’un ticket lié au compte | Ticket relu dans la session du titulaire |
| `new_session` | Nouvelle famille de jetons alors qu’un autre appareil est enregistré | Mes sessions |

Les crédits publicitaires ne déclenchent aucune notification. Le rappel de fin de première période
annonce que le choix de continuer sera disponible après l’échéance.

<a id="delivery-and-isolation"></a>

## Livraison et confidentialité

La transaction PostgreSQL qui enregistre l’action crée aussi le travail de notification.
Un choix rejoué ne produit pas de doublon. La maintenance programme les rappels par lots bornés.
Le compteur `reminded` contribue au volume de travail.

Les mêmes règles de préférence s’appliquent à la mise en file et à l’envoi. Un événement survenu
pendant une sourdine reste exclu après sa levée. L’outbox revérifie les accès, blocages, échéances,
choix, versions du partage photo, messages lus et états des demandes et sessions. Un partage
retiré puis renouvelé ne réactive pas les anciennes alertes.

- Les alertes de cycle de vie, de sécurité et de réponse expirent au plus tard après un jour.
  Le rappel de première période expire à l’échéance du match.
- Les dossiers utilisent des libellés génériques. Pour l’assistance, seule la dernière mise à jour
  est éligible, jusqu’à l’échéance du ticket ou un jour au maximum. Un export assisté expire
  avec son autorisation. Une alerte de statut exige que celui-ci soit toujours actuel.
- La famille de jetons nouvellement ouverte est exclue à la création et à l’envoi de `new_session`.
  La rotation ne déclenche aucune alerte. Une révocation de session ou de compte, ou le retrait
  de l’appareil, invalide les livraisons en attente.

La [durée de conservation FCM et APNs](https://firebase.google.com/docs/cloud-messaging/customize-messages/setting-message-lifespan)
est bornée à un jour et à la première échéance applicable parmi la notification, le match et la
session destinataire. Une alerte de connexion tient aussi compte de la session ouverte.
Une alerte déjà acceptée par le fournisseur ne peut plus être rappelée. À l’ouverture,
le mobile doit relire la ressource avec la session courante.

<a id="deploy-and-verify"></a>

## Déployer et vérifier

Configurer FCM et vérifier que l’expéditeur a accès au projet Firebase choisi. Déployer l’API,
le worker et la maintenance avec une version compatible du schéma PostgreSQL.

Utiliser les [tests PostgreSQL isolés](../../tests/README.md#postgresql-isolé) avec
`notifications_postgres`, `matches_inactivity_postgres` et `account_erasure_postgres`.
Ils couvrent les préférences, l’expiration, les doublons, l’exclusion de la nouvelle session,
l’invalidation du partage et les accès aux dossiers. Compléter sur appareil réel par un envoi,
un essai en mode discret et une ouverture sous une session différente.
