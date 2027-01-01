# Déclencheurs PostgreSQL

[Schéma](database.md) · [Déclarations](../../db/002_trigger_postgres.sql) · [Fonctions](../../db/003_function_postgres.sql)

Ces 47 déclencheurs s’exécutent dans la transaction de l’écriture. Un échec annule aussi
les effets associés. Les invalidations passent par l’outbox. Le client relit l’état
persistant après notification. Les actions de clés étrangères sont définies dans
[001](../../db/001_schema_postgres.sql).

## Écritures réservées aux comptes non supprimés

Avant chaque écriture du tableau, `fct_require_live_account` verrouille les comptes
concernés en lecture partagée par UUID croissant et refuse un `deleted_at` renseigné
(`P0E01`). Les clés étrangères contrôlent leur existence. Les droits, les bannissements
et la visibilité restent à vérifier dans le domaine.

| Déclencheur | Écriture contrôlée |
| --- | --- |
| `trg_live_profile`, `trg_live_preferences`, `trg_live_trait`, `trg_live_answer` | Ajout ou modification du profil, des préférences, des traits ou d’une réponse |
| `trg_live_photo`, `trg_live_photo_request` | Ajout ou modification d’une photo sauf passage ou maintien en `deleting`, création d’une demande d’envoi |
| `trg_live_moderation` | Ajout ou modification d’un dossier de modération |
| `trg_live_presence`, `trg_live_presence_freshness` | Ajout de présence, écriture du compte, des coordonnées ou de `updated_at`, mise à vrai du drapeau de fraîcheur |
| `trg_live_device`, `trg_live_notification` | Ajout ou modification d’un jeton d’appareil, ajout d’une notification |
| `trg_live_consent`, `trg_live_dsr`, `trg_live_report` | Ajout d’une décision de consentement, d’une demande de droits ou d’un signalement pour son auteur |
| `trg_live_match`, `trg_live_block`, `trg_live_swipe` | Les deux comptes à la création d’un match ou d’un blocage, à l’ajout ou à la modification d’un swipe |
| `trg_live_subscription`, `trg_live_complimentary_premium` | Ajout ou modification d’un abonnement interne, ajout d’un cadeau ou écriture de son bénéficiaire ou de sa date d’octroi |
| `trg_live_continuation_wallet`, `trg_live_advertising_reward` | Ajout ou modification du portefeuille de continuation ou d’une intention de récompense |

## Identité, effacement et archives

| Déclencheur | Effet |
| --- | --- |
| `trg_enforce_user_age` | Avant ajout ou modification du profil, refuse un âge inférieur à 18 ans à la date courante |
| `trg_keep_sex_lock` | Maintient le verrou acquis dès que le sexe est renseigné. En modification, renouvelle la révision uniquement si prénom, date de naissance, sexe ou verrou changent |
| `trg_erase_mobile_sessions`, `trg_erase_notifications` | Après écriture d’un `deleted_at` non nul, suppriment les familles de jetons mobiles et les notifications du compte |
| `trg_save_data_request_reply` | Après modification de la réponse, copie chaque nouvelle valeur non nulle dans le fil de la demande au nom de l’équipe |
| `trg_immutable_translation`, `trg_immutable_content` | Refusent toute instruction `UPDATE`, `DELETE` ou `TRUNCATE` sur les traductions archivées et les éditions juridiques, même si aucune ligne ne correspond |

## Matchs et abonnements

| Déclencheur | Effet |
| --- | --- |
| `trg_keep_match_pair` | Refuse de remplacer un participant du match. La contrainte `chk_match_initiator` borne aussi l’initiateur éventuel à cette paire |
| `trg_live_match_state`, `trg_live_continuation_reservation` | Avant ajout ou modification, vérifient que le titulaire appartient au match et que les deux comptes existent sans suppression logique |
| `trg_live_message` | Même contrôle pour l’expéditeur avant ajout ou écriture de `match_id` ou `sender_id`. L’anonymisation peut masquer le contenu après retrait de l’état individuel |
| `trg_match_inactivity` | Fixe l’échéance à 30 jours lors de la confirmation, puis la recalcule à partir de chaque nouvelle date non nulle de dernier message |
| `trg_continuation_subscription`, `trg_continuation_store_subscription`, `trg_continuation_complimentary_premium` | Avant ajout, modification ou suppression, prennent le verrou consultatif transactionnel de continuation du titulaire non nul, ancien pour une suppression |

Les trois contrôles de participation utilisent `fct_require_live_match`. La fonction
verrouille le match avec `FOR KEY SHARE`, vérifie l’appartenance puis lit les deux comptes
avec `FOR SHARE` dans l’ordre des UUID. L’anonymisation peut supprimer un `match_state`
tout en conservant temporairement le message masqué. La paire de référence reste donc
celle de `match_init`.

## Événements et workers

| Déclencheur | Effet |
| --- | --- |
| `trg_worker_outbox_event_type` | Limite les insertions de maintenance à `notification.push` et celles du worker outbox à `photo.delete` et `billing.store.acknowledge` |
| `trg_worker_notification_type` | Limite les notifications insérées par la maintenance à `match_expiring` et `first_period_ending` |
| `invalidate_match` | Invalide les deux côtés après fin ou expiration du match. Précise la fin uniquement en l’absence de blocage |
| `invalidate_reveal` | Signale aux deux participants le retrait d’une révélation des photos |
| `invalidate_account`, `invalidate_withdrawal` | Invalident le compte et ses partenaires de matchs en cours après changement de bannissement ou suppression logique, ou ajout d’un refus de consentement |
| `invalidate_block` | Invalide les deux côtés après ajout ou suppression d’un blocage. Lors de l’ajout avec match en cours, laisse la clôture du match dans la même transaction émettre l’événement |
| `invalidate_store_subscription`, `invalidate_internal_subscription`, `invalidate_complimentary_subscription` | Après création, suppression ou changement pertinent de droits boutique, internes ou offerts, inscrivent au plus une invalidation d’abonnement par titulaire non supprimé et par transaction |
| `mark_realtime_loss` | Après passage d’une invalidation en `dead_letter`, renouvelle la révision de reprise dans `realtime_loss` pour un destinataire valide et non supprimé |
