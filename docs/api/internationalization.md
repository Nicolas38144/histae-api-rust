# Internationalisation de l’API

[Index](../README.md) · [Contrat HTTP](http-contract.md) · [Configuration](../development/configuration.md)

## Sélection de langue

Les langues prises en charge sont `fr`, `en`, `es`, `it`. Les valeurs enregistrées sont ces codes exacts.

1. Un en-tête `Accept-Language` explicite prime pour cette requête. Les variantes (`it-IT`), priorités `q` et l’ordre à priorité égale sont pris en charge.
2. Sans en-tête, les routes authentifiées localisées utilisent la préférence du compte.
3. Le catalogue public et les OTP sans en-tête utilisent le français. Un en-tête invalide ou sans langue prise en charge revient aussi au français.
4. Chaque libellé sans traduction se replie individuellement sur sa valeur française.

Une entrée mal formée est ignorée sans écarter les autres langues. Chaque sous-balise contient
de 1 à 8 caractères alphanumériques ASCII. Le poids facultatif `q` apparaît au plus une fois.
Il commence par `0` ou `1`, suivi éventuellement d’un point et de zéro à trois chiffres.
Après `1`, seuls des zéros sont permis. Une entrée de poids nul ne participe pas à la sélection.

Les réponses concernées ont `Content-Language` (langue négociée, même en présence de replis) et `Vary: Accept-Language` ; `Cache-Control: no-store` reste appliqué. CORS accepte cet en-tête. Les clés JSON, UUID, codes métier, erreurs techniques, catégories, quotas, montants, ordre et curseurs restent stables. Les bios, réponses et messages des personnes ne sont jamais traduits.

```http
PATCH /api/users/me/language
Authorization: Bearer <access_token>
Content-Type: application/json

{"language":"it"}
```

`GET` sur ce même chemin lit `{ "language": "it" }`. Les deux routes exigent une session active, acceptent un onboarding incomplet, partagent une limite de 60 requêtes/minute/compte et refusent les champs inconnus. Un changement de langue ne valide aucun consentement. L’effacement remet la préférence à `fr`.

## Routes concernées

| Routes | Effet |
| --- | --- |
| `GET /api/plans` | Noms des plans, fonctionnalités, descriptions et offres mensuelles/annuelles. |
| `GET /api/traits`, `GET /api/users/me/traits` | Noms des traits. |
| `GET /api/profile-questions` | Intitulés des questions. |
| `GET`, `PUT /api/users/me/profile-answers` | Questions associées, réponses personnelles intactes. |
| `GET /api/users/me` | Questions dans `profile_answers`. |
| `GET /api/feed`, `GET /api/matches/me` | Traits et questions des profils, sans modification des exclusions, contrôles, tri ou pagination. |
| `GET /api/admin/users/:id` | Traits du compte consulté après autorisation et audit. |
| `GET /api/admin/content-moderation/:id` | Question de catalogue associée au contenu, contenu personnel intact. |
| `GET`, `POST`, `PATCH /api/admin/traits[/:id]` | Cartes de traductions et édition du catalogue (voir ci-dessous). |
| `GET`, `POST`, `PATCH /api/admin/profile-questions[/:id]` | Idem pour les questions. |
| `DELETE /api/admin/traits/:id`, `DELETE /api/admin/profile-questions/:id` | Suppression en cascade des traductions. |
| `GET`, `PUT /api/users/me/consents` | URL et langue réelle du document proposé, langue historique du consentement. |
| `POST /api/auth/otp/send` | Texte SMS dans la langue négociée ; numéros français `+33` uniquement, comme auparavant. |
| `POST`, `GET /api/users/me/devices` | Préférence facultative `language` par appareil. |
| `GET /api/users/me/data-export` | Le fichier exporté conserve ses clés techniques et inclut la langue du compte, l’historique des choix avec leur version et langue enregistrées et les métadonnées d’appareil (sans jeton push). |

Les notifications push sont localisées à la livraison ; le flux SSE reste un protocole technique sans traduction.

## Traductions du catalogue

Le libellé français `name` ou `prompt` est canonique. Les réponses d’administration
incluent `translations`, dont `fr`. Changer de langue modifie les libellés sans
changer les identifiants, les catégories et l’ordre des résultats.

```json
{
  "name": "Curieux",
  "translations": {
    "en": "Curious",
    "es": "Curioso",
    "it": "Curioso"
  }
}
```

- Une carte absente ou vide préserve les traductions existantes.
- Une clé absente préserve sa valeur ; une chaîne définit la traduction ; `null` la supprime et rétablit le repli français.
- `fr`, si fourni, doit correspondre au champ canonique et ne peut pas être supprimé. Une modification de question peut fournir uniquement des traductions.
- Les mêmes limites et normalisations que les libellés canoniques s’appliquent ; les textes vides ou les caractères de contrôle sont refusés.
- Les contrôles de session admin, d’origine et de rôle restent obligatoires. L’écriture du libellé et des traductions est transactionnelle. La réponse de modification d’une question est lue dans cette transaction, sous le même verrou.
- Les traductions initiales couvrent les traits et questions livrés, les plans et leurs fonctionnalités. Une question sans traduction utilise le libellé français.

Le cache de 15 secondes des catalogues publics ne s’applique pas aux documents légaux. Leur version et leur date sont relues à chaque requête. Les écritures HTTP invalident le cache du processus ; les autres instances convergent après ce délai. Les préférences privées et preuves de consentement ne sont pas mises en cache. La projection de compte déjà lue par le contrôle de session fournit la langue mobile : aucun aller-retour SQL supplémentaire n’est ajouté au feed pour cette préférence.

## Documents et consentements

`document_language` indique la langue **réellement disponible** du document à l’URL fournie. `accepted_document_language` indique la langue enregistrée avec le consentement existant ; ce champ est absent avant toute décision. La version documentaire reste commune aux quatre traductions. Changer la version à chaque modification du texte publié, traduction comprise.

Pour les chemins juridiques connus sur `histae.com` / `www.histae.com`, l’API sélectionne le chemin existant `/fr/…`, `/en/…`, `/es/…` ou `/it/…`. Les URL personnalisées gardent leur langue française, sauf configuration explicite :

```dotenv
TERMS_OF_SERVICE_URL_EN=https://example.org/en/terms
PRIVACY_POLICY_URL_EN=https://example.org/en/privacy
SENSITIVE_DATA_CONSENT_URL_EN=https://example.org/en/sensitive-data
LOCATION_CONSENT_URL_EN=https://example.org/en/location
```

Les suffixes `_ES` et `_IT` sont aussi disponibles. Ces douze variables sont facultatives, validées au démarrage (HTTPS requis en production, sans identifiants dans l’URL). La préférence linguistique ne vaut pas consentement.

PostgreSQL fournit la version commune et la date éventuelle. Les URL configurées restent utiles
pour les identifiants historiques. Pour une édition archivée, le client administratif publie les quatre textes
ensemble. Vérifier les traductions dans le brouillon avant publication, puis contrôler leurs liens.

`Accept-Language` sélectionne la proposition dans le catalogue. Le lecteur public reçoit explicitement
`language` dans la requête `GET /api/public/legal`. Il doit charger la langue réellement proposée
au moment du choix, même si l’interface a changé de langue entre-temps. Voir le
[parcours mobile](mobile-transition.md#lire-le-texte-proposé).

Une acceptation explicite porte sur une édition et sa traduction. Rejouer
un accord identique conserve la preuve précédente. Confirmer explicitement
la même édition dans une autre traduction crée une nouvelle décision et
conserve la première dans l’historique. Un rejeu par un client historique
ne change pas la traduction d’une décision identique. Pour ces clients, les
métadonnées enregistrées côté serveur ne prouvent pas le texte présenté.

Dans la réponse de consentement, seul `document_confirmed: true` identifie
une acceptation explicite versionnée. La section `legal_choices` de l’export
fournit les décisions, éditions, langues et dates sans ce marqueur. Ne pas
en déduire qu’une édition historique a été présentée. Voir la
[transition des clients](mobile-transition.md) et la
[publication coordonnée des versions](../database/adoption.md).

## OTP et push

- La langue OTP fait partie de la tentative persistée. Réutiliser une clé d’idempotence avec une autre langue produit un conflit, sans nouvel appel au fournisseur. Utiliser une nouvelle clé pour une nouvelle tentative volontaire.
- L’enregistrement d’appareil accepte `language: "es"`. Une valeur absente ou `null` suit la préférence du compte au moment de la livraison. Réenregistrer un appareil peut donc définir ou enlever son exception. Les annonces de match peuvent inclure le prénom autorisé au moment de la livraison. Le mode discret l’omet. Voir [Push notifications](../features/push-notifications.md).

## Modération

`text_rules_v2_multilingual` applique les lexiques des quatre langues aux nouvelles bios
et réponses, quelle que soit la préférence du compte. Le traitement normalise les textes,
détecte les coordonnées de contact et peut mettre le contenu en attente d’une revue.
Le [contrat des profils](http-contract.md#profil-et-preferences) décrit les projections visibles.

La suite `localization_postgres` couvre les traductions, le repli et les écritures
transactionnelles sur une base isolée. Voir [Tests](../../tests/README.md#postgresql-isolé).
