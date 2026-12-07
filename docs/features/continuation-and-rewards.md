# Continuations, crédits et récompenses publicitaires

[Documentation](../README.md) · [Contrat HTTP](../api/http-contract.md#decouverte-matchs-et-messages) · [Postman](../../postman/README.md) · [Configuration](../development/configuration.md)

Les continuations permettent aux deux participants de conserver une conversation après la première
fenêtre de 24 heures. Les crédits Free sont consommés à l’accord mutuel. Les publicités restent
désactivées tant que le fournisseur n’est pas configuré.

## Cycle de vie

| État | Échanges | Action |
| --- | --- | --- |
| `active` | Envoi et lecture pendant les 24 premières heures | Discuter, révéler les photos à deux ou terminer le match |
| `awaiting_continuation` | Envoi suspendu ; historique et accusés de lecture accessibles | Pendant les 24 heures suivantes, chacun choisit « Je veux continuer » ou « Mettre fin au match » |
| `confirmed` | Conversation rouverte, soumise au délai d’inactivité ci-dessous | Deux accords valides ; chaque personne reste libre de terminer le match |
| `expired` | Messagerie indisponible | Accord mutuel absent à la fin de la fenêtre |
| `ended` | Messagerie indisponible ; match retiré des listes mobiles | Clôture par un participant ou blocage |

La fenêtre de décision se termine **48 heures après la création du match**. Une maintenance tardive ou une requête qui attend un verrou ne donne pas 24 heures supplémentaires. La liste mobile calcule l’état à partir de l’horloge même entre les passes de maintenance ; les mutations vérifient l’horloge PostgreSQL.

Les choix sont indépendants. `my_continued` décrit uniquement le choix du demandeur.
Le premier accord peut mettre en file `continuation_requested` pour le partenaire.
Deux accords valides déclenchent `match.updated` avec `match_confirmed: true`. Une
clôture envoie `status: ended`, sans auteur ni motif. Relire la liste des matchs après
une reconnexion SSE.

La révélation des photos reste un accord distinct. Premium ne dispense jamais de l’accord de l’autre personne.

### Conversations confirmées : inactivité 10 / 23 / 30 jours

Le délai commence à la confirmation mutuelle, puis repart à zéro uniquement lorsqu’un **nouveau
message est enregistré** par l’un des deux participants. Se connecter, lire, marquer un message
comme lu ou rejouer un envoi ne prolonge rien. La même règle s’applique à Free et Premium.

| Depuis la confirmation ou le dernier nouveau message | Effet |
| --- | --- |
| 10 jours | `archived: true` ; conversation toujours accessible |
| 23 jours | Mise en file de `match_expiring` pour chacun des participants, une fois par cycle |
| 30 jours | Accès fermé ; match, messages et notifications associés supprimés par la maintenance, sans 30 jours supplémentaires |

Un nouveau message désarchive le match et invalide les avertissements encore en attente d’envoi.
Reprendre une conversation archivée ne demande aucun nouvel accord de continuation et ne consomme
aucun crédit supplémentaire.

Pour un match confirmé, `expires_at` devient l’échéance d’inactivité ; `inactivity_expires_at`
l’expose explicitement aux clients. L’archivage est calculé à la lecture et n’ajoute pas de statut
SQL : le match reste `confirmed`. Les accès mobiles sont refusés à l’échéance, même si la purge est
en retard. La maintenance traite les suppressions par lots bornés ; elle doit être exécutée
régulièrement. Les signalements suivent leur propre rétention et sont détachés du match supprimé.

Le trigger PostgreSQL `trg_match_inactivity` renouvelle le délai à la confirmation et lors d’un
nouveau message.

## Crédits Free et Premium

| Règle | Free | Premium effectif |
| --- | --- | --- |
| Allocation gratuite | 2 crédits chaque lundi à **00:00 UTC**, sans accumulation | Aucun crédit nécessaire |
| Récompense volontaire | 1 vidéo validée = 1 crédit publicitaire | Aucun lancement de publicité |
| Stock publicitaire | 3 crédits maximum, y compris ceux réservés ; remis à zéro chaque lundi à 00:00 UTC | Aucun débit ; le stock acquis expire aussi le lundi |
| Continuations confirmées | 5 maximum par personne et par semaine UTC | Illimitées |
| Coût d’une continuation | 1 crédit **pour chaque participant Free** | 0 |

Pour les offres et les prix facturés, voir [Achats App Store et Google Play](store-billing.md).

### Réserver, confirmer et libérer

1. Lire `/api/users/me/continuation-quota` avant de proposer le choix et afficher le coût.
2. « Je veux continuer » envoie `PATCH /api/matches/:id/continue` avec `{"credit_cost":1}` pour Free, `{"credit_cost":0}` pour Premium.
3. Pour Free, l’API réserve en priorité un crédit gratuit, puis un crédit publicitaire. Sans crédit disponible ou sans place dans le plafond hebdomadaire, elle renvoie `403 continuation_quota_reached` et n’enregistre pas l’accord.
4. Le premier accord répond `match_confirmed: false`. Le crédit reste réservé, sans débit.
5. Deux accords valides débitent les participants Free et confirment le match **dans une seule transaction**. Un participant Premium ne paie aucun crédit. Un rejeu ne consomme pas une seconde fois.
6. Clôture, expiration, blocage ou effacement rendent les réservations inutilisables immédiatement.
   Une clôture ne rembourse aucun crédit débité pour un match confirmé.

Le corps annonce le **coût maximal accepté** : `1` autorise un coût nul si le compte est devenu Premium ; `0` ne peut jamais déclencher un débit Free. Un changement vers Free nécessite une nouvelle présentation du coût et un nouvel accord (`409 continuation_plan_changed`). Si c’est l’autre participant qui perd Premium pendant l’attente, son ancien accord sans coût est retiré ; le demandeur reçoit un état pending, sans information sur l’abonnement de l’autre.

Une réservation gratuite prise avant le lundi reste attachée à sa semaine d’origine pendant la fenêtre de décision. Le crédit gratuit est imputé à cette semaine ; la continuation confirmée compte dans le plafond de la semaine de confirmation. Le reste de l’allocation gratuite précédente ne se cumule pas. Le plafond de cinq est conservé aux changements de semaine.

Les crédits publicitaires, y compris réservés, expirent au lundi à 00:00 UTC. Un accord qui
reposait sur un crédit publicitaire expiré doit être redonné ; aucun nouveau crédit ne peut être
débité à sa place sans ce nouvel accord. `my_continued` reflète cette expiration. Les réservations
gratuites restent attachées à leur semaine d’origine comme décrit ci-dessus.
Une notification push encore en attente pour un accord publicitaire expire à la même limite.

Le solde publicitaire est interprété à partir de `continuation_wallet.week_start` : une ancienne
semaine vaut immédiatement zéro, sans attendre une maintenance. Une nouvelle récompense ouvre
le solde de la semaine courante à un crédit. Une preuve tardive est enregistrée une seule fois,
mais ne reporte pas dans la nouvelle semaine un crédit gagné la semaine précédente. Dans ce cas,
son statut est `expired`, même si sa preuve a été traitée. `completed_at` enregistre le traitement
de la preuve ; `credited_at` atteste un crédit réellement accordé et produit le statut `credited`.
Un horodatage légèrement en avance et dans la tolérance de cinq minutes est rattaché à la semaine
de réception de la preuve. L’horloge de PostgreSQL détermine la semaine courante.
Un crédit accordé peut ensuite être dépensé ou expirer : seul le quota indique le solde utilisable.

### Lire le solde

Exemple Free avec une réservation :

```json
{
  "plan": "free",
  "used": 1,
  "weekly_limit": 5,
  "remaining": 3,
  "weekly_credits": 2,
  "free_remaining": 1,
  "advertising_balance": 2,
  "advertising_remaining": 2,
  "reserved": 1,
  "advertising_stock_limit": 3
}
```

- `used` : continuations Free confirmées cette semaine, jamais les accords en attente.
- `remaining` : crédits utilisables pour **de nouveaux accords**, bornés par les réservations et le plafond hebdomadaire.
- `free_remaining` : allocation gratuite non dépensée et non réservée de cette semaine.
- `advertising_balance` : stock acquis pendant la semaine UTC courante, réservations incluses ; `advertising_remaining` exclut les réservations.
- `reserved` : crédits Free retenus pour des décisions encore valides.
- Premium omet `weekly_limit` et `remaining`, avec `used: 0` ; cela ne supprime pas l’historique Free ni les crédits publicitaires encore valides de la semaine.

Le catalogue `/api/plans` distingue `weekly_included_credits: 2` et `weekly_continuation_limit: 5`. Il expose aussi `advertising_credit_stock_limit`, `ads_removed` et `rewarded_advertising_enabled`. Ce dernier reste `false` tant que le fournisseur est désactivé. La fiche admin auditée expose le même objet `continuation_quota`.


## Vérification AdMob

Créer une intention par plateforme sur `POST /api/users/me/advertising-rewards`.
Passer au SDK le bloc `ad_unit` et la valeur opaque `custom_data` renvoyés par l’API.
La fin de la vidéo côté SDK déclenche une relecture de l’intention. Le crédit est octroyé
par le callback signé, puis lisible dans le quota. Annuler via `DELETE` uniquement une
tentative abandonnée ou impossible à charger. Voir le [contrat des récompenses](../api/http-contract.md#recompenses-publicitaires).

La preuve concerne une récompense gagnée dans la fenêtre de 15 minutes de l’intention.
Elle peut parvenir jusqu’à 24 heures après son échéance. Le serveur vérifie la signature,
le bloc, le montant de 1 et le libellé, puis déduplique la transaction en PostgreSQL.

### Configuration

```dotenv
ADVERTISING_PROVIDER=admob
ADMOB_ANDROID_REWARDED_AD_UNIT=REPLACE_ANDROID_REWARDED_UNIT
ADMOB_IOS_REWARDED_AD_UNIT=REPLACE_IOS_REWARDED_UNIT
ADMOB_REWARD_ITEM=continuation_credit
ADMOB_ANDROID_NATIVE_FEED_AD_UNIT=
ADMOB_IOS_NATIVE_FEED_AD_UNIT=
```

Les deux blocs de récompense sont obligatoires avec `admob`. Les blocs natifs du feed sont
facultatifs par plateforme, distincts des blocs de récompense et l’un de l’autre. Ils sont
exposés dans `native_ad` pour Free. Les blocs de test Google sont refusés en production.
Le mode par défaut `disabled` désactive le fournisseur.

Configurer les deux blocs de récompense avec montant **1** et libellé `ADMOB_REWARD_ITEM`.
Le callback HTTPS vise `GET /api/auth/admob/webhook`. Le proxy doit préserver la chaîne de
requête signée. Pour vérifier l’URL depuis la console, utiliser `histae-ssv-validation` comme
donnée personnalisée et laisser l’ID utilisateur vide. Un succès produit `200` et
`admob_callback_url_validated`. Tester séparément un callback de vidéo avec l’UUID de
l’intention puis relire le solde. Garder les identifiants personnels hors de la preuve.

### Diagnostic

| Code de log | Contrôle |
| --- | --- |
| `admob_custom_data_invalid`, `admob_user_id_not_allowed` | Marqueur exact pour la console ou UUID d’intention pour une vidéo, sans identifiant personnel. |
| `admob_ad_unit_mismatch`, `admob_reward_item_mismatch`, `admob_reward_amount_mismatch` | Bloc, libellé et montant configurés sur la même API que celle qui a créé l’intention. |
| `admob_signature_mismatch`, `admob_signature_parameter_order_invalid` | Réception intacte des octets signés et ordre de la query. |
| `admob_event_after_expiry`, `admob_callback_too_late` | Instant du visionnage, horloge du fournisseur et échéances. |
| `admob_verification_unavailable` | Accès HTTPS aux clés Google, délai ou saturation de la vérification. |

Le cache de clés expire après 24 heures. Le téléchargement est borné à cinq secondes et
64 Kio, avec une seule actualisation simultanée. Conserver uniquement le motif normalisé du
rejet, sans publier la query. Voir la [documentation SSV de Google](https://developers.google.com/admob/flutter/ssv).

## Persistance et rétention

Les verrous de match, comptes, abonnements et wallets sérialisent les choix et les changements
Premium. Réservations et débits restent dans PostgreSQL. L’export inclut uniquement les
choix et compteurs du demandeur. L’effacement libère aussi la réservation du partenaire.
La maintenance purge les intentions, preuves et usages au-delà de 90 jours, en conservant
l’usage nécessaire aux réservations encore présentes. Seule la semaine en cours détermine
le solde publicitaire utilisable.

[Tests d’intégration](../../tests/README.md#postgresql-isolé).
