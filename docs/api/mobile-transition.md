# Intégrer un client mobile à l’API

[Contrat HTTP](http-contract.md) · [Langues](internationalization.md) · [Déploiement coordonné](../deployment/integration.md)

## Lire le texte proposé

1. Avant l’inscription, lire `GET /api/legal/documents`. Une fois connecté, utiliser
   `GET /api/users/me/consents` pour connaître aussi les décisions antérieures. Les deux
   politiques informatives du parcours web n’ajoutent aucune case à cocher.
2. Pour une édition avec `document_sha256`, reprendre le slug du lien, la version requise
   et la langue proposée. Appeler `GET /api/public/legal` avec `slug`, `version` et `language`.
   Vérifier ces trois valeurs et comparer le SHA-256 du Markdown UTF-8 à celui de la réponse
   et à celui du catalogue. En cas d’écart, proposer de recharger la même édition.
3. Pour une ancienne version sans empreinte, ouvrir `document_url`. Conserver l’identifiant
   fourni par le catalogue pour la décision, même si la réponse affiche un autre identifiant de contenu.
4. L’ouverture du texte ne soumet aucun choix. Figer les choix avec les valeurs affichées,
   puis relire l’état après écriture. Un retrait seul peut réussir avec un corps vide.

Les versions distribuées avant la prise en charge des preuves explicites pouvaient envoyer
seulement le type et le choix. Vérifier les capacités des builds encore installés avant tout
changement de mode strict. La version commerciale seule ne suffit pas à les identifier.

## Recette de compatibilité

### Accords explicites

1. Au début de l’inscription, lire `GET /api/legal/documents` avec la langue
   de présentation. Après OTP ou pour un utilisateur connecté, lire
   `GET /api/users/me/consents`. Pour chaque document, conserver le type,
   l’URL, la version requise et la langue **réellement renvoyée**. La langue
   de repli peut varier d’un document à l’autre.
2. Présenter cette édition. Si elle change, réinitialiser les choix concernés.
   Lier les choix au compte et au parcours. Ne jamais copier automatiquement
   la nouvelle version au moment de l’envoi.
3. Reprendre le même en-tête de langue. Envoyer dans `PUT /api/users/me/consents`
   la version affichée sous `document_version` et sa traduction. Exemple fictif
   avec un retrait dans le même lot. Cet exemple utilise un identifiant historique.

```json
{
  "consents": [
    {
      "consent_type": "terms_of_service_acceptance",
      "granted": true,
      "document_version": "terms-v1",
      "document_language": "fr"
    },
    { "consent_type": "location_consent", "granted": false }
  ]
}
```

Le succès 200 reprend `consents`, `required_actions` et `onboarding_complete`.
Dans une entrée, `document_confirmed: true` signale un accord explicitement
versionné. Son absence ne prouve aucune présentation. Lire la preuve historique
via `document_version` et `accepted_document_language`, la proposition actuelle
via `required_document_version` et `document_language`. Une nouvelle acceptation
explicite dans une autre traduction enregistre une nouvelle preuve. Changer les
préférences de langue ne modifie aucune preuve.

Un lot avec preuve doit identifier toutes les acceptations. En cas de
409 `legal_document_version_conflict`, aucune écriture du lot ne reste validée.
Relire et redemander les choix, sans rejeu automatique. Un corps invalide,
un doublon ou le retrait des CGU ou de la notice sont refusés en 400.
Pour retirer uniquement une autorisation facultative, envoyer le type et
`granted: false`, même si l’édition affichée a changé.

Depuis 005, l’accord versionné exige une édition déjà publiée. Depuis 006,
la publication par le superadmin est immédiatement commune à toutes les
instances. Le catalogue et les décisions du GET authentifié sont lus dans
le même état de la base. Une édition remplacée conserve sa décision et sa
preuve initiales. `granted: true` et `document_confirmed: true` peuvent donc
concerner une édition périmée. Pour l’éligibilité, comparer également
`document_version` à `required_document_version`. Après une sauvegarde
explicite, vérifier la confirmation et la langue effectivement enregistrée.
Une nouvelle édition obligatoire invalide l’onboarding, une édition facultative
suspend les opérations dépendantes sans effacer les données. Un retrait
explicite continue de déclencher les effacements correspondants.
Si le catalogue annoncé par le GET paraît correct et que le conflit persiste,
signaler une divergence de publication et laisser les retraits accessibles.
Ne jamais réessayer automatiquement en supprimant la preuve.

| Décision envoyée | Catalogue incomplet | Édition publiée compatible | Mode strict par type |
|---|---|---|---|
| Accord avec édition et traduction | 503 | 200 si les deux correspondent | Même contrôle |
| Accord historique sans preuve | 503 | Accepté si la version serveur est publiée | 409 |
| Retrait facultatif sans preuve | 204 sans corps | Autorisé | Autorisé |

Sur une base vierge, attendre les quatre publications. Le code 503
`legal_documents_unavailable` ne doit jamais provoquer un accord implicite.
Ces résultats supposent une identité valide et un lot cohérent. Un retrait
mêlé à un accord refusé est annulé avec le lot. Pour exercer le retrait
indépendamment, envoyer uniquement celui-ci. Une décision historique identique
ne dégrade pas la preuve explicite en place.

**Retrait sans corps de réponse.** Sur `PUT /api/users/me/consents`, traiter 204 avant tout décodage JSON. Le retrait seul est enregistré et les effacements sont effectués. Invalider les champs locaux concernés, puis relire `GET /api/users/me/consents` au retour du catalogue. Ne pas rejouer le lot pour obtenir un 200. Un 200 conserve la réponse complète. Le retrait utilise l’édition de la preuve active, sans créer de preuve si elle manque. La réacceptation ne recrée aucune donnée effacée.

Les premières publications sont strictes depuis 009. Pour chaque nouvel accord, fournir `document_version` et `document_language` du texte présenté. Les modes et accords existants restent valides à édition inchangée. Un profil en retard sur au moins un document obligatoire sort de la découverte. Dans un match conservé, accepter un sexe nul si le consentement sensible manque ou devient obsolète.

Avant d’activer `require_explicit`, publier les quatre éditions, valider la
présentation et le renouvellement des choix sur iOS et Android, garantir
l’accès à une version compatible pour tous les clients encore pris en charge
et observer les conflits et les nouvelles décisions sans preuve sur une
fenêtre convenue. Leur absence seule ne prouve pas l’absence d’anciens clients.
Après accord du propriétaire, basculer par document et prévoir le retour
au mode compatible si l’inscription régresse. Décider séparément de toute
demande de nouvelle confirmation. Ne jamais convertir en masse les preuves.

### Liste des blocages

Utiliser `GET /api/users/me/blocks?limit=50`. Exemple de première page avec
`limit=1` et données fictives.

```json
{
  "blocks": [
    {"user_id":"00000000-0000-4000-8000-000000000001","firstname":"Camille","photo":null,"blocked_at":"2026-01-01T00:00:00.000Z"}
  ],
  "next_cursor":"1767225600000000:00000000-0000-4000-8000-000000000001"
}
```

Passer le curseur opaque encodé en paramètre `cursor` en conservant la limite
(1 à 100). Fin quand `next_cursor` est absent. Dédupliquer par UUID, invalider
au changement de compte, repartir de la première page en cas de modification.
L’ordre est date décroissante puis UUID croissant. La suppression de la ligne
d’ancrage ne casse pas la suite. Les nouvelles entrées plus récentes se voient
à l’actualisation. Le curseur positionne une lecture bornée aux blocages du compte
authentifié et ne donne aucun droit. Erreur 400 pour une pagination invalide.
L’appel historique sans paramètres retourne la liste complète jusqu’à 100 entrées,
puis 409 `block_pagination_required`. Déployer la pagination mobile avant de
compter sur cet écran pour les comptes au-delà du seuil.

### Flux et mutations

- Ouvrir `GET /api/users/me/events` avec le Bearer. À chaque `connected`,
  après coupure ou retour au premier plan, marquer les données privées non
  vérifiées. Rouvrir avec attente exponentielle et aléatoire en respectant
  `Retry-After` sur 429 et 503. Sur 401, utiliser le flux de renouvellement
  existant une seule fois puis se réauthentifier si nécessaire.
- Sur `subscription.updated`, relire les droits et quotas. Le flux peut
  aussi se fermer sans événement reçu lorsque le droit Premium change ou
  qu’une invalidation finit en échec définitif, ou si une nouvelle édition
  obligatoire attend une décision. Traiter la coupure comme
  toute perte du flux. Aucun champ de révision ni curseur SSE à transmettre.
- Annuler les requêtes de l’ancienne génération et vider les caches privés
  sur `matches.invalidated` et changement de compte. Pour `match.updated` avec
  `status: "ended"`, fermer la conversation. Pour `photos_revealed: false`,
  évincer les URL et les images décodées. Ne pas réafficher une photo à partir
  d’une réponse retardée. Les URL déjà émises peuvent survivre 60 secondes.
- Relire `GET /api/matches/me` et ses pages, puis les pages utiles de
  `GET /api/matches/{id}/messages` pour une conversation encore accessible.
  Ne conserver aucun ancien élément sans nouvelle vérification. Pour chaque
  collection utiliser son propre `next_cursor`. Une page vide ne garantit pas
  l’absence de modifications ailleurs. Invalider également les droits d’achat
  et le quota à la reprise. Un événement est un signal de relecture, son ordre
  d’arrivée et son identifiant ne définissent aucun point de reprise durable.
- Conserver une seule clé `Idempotency-Key` par message tant que le compte,
  la conversation et le contenu restent identiques. Une réponse perdue permet
  le même rejeu après vérification des droits. En cas de conflit 409 ou de
  révocation, arrêter le rejeu. Ne pas renvoyer automatiquement un achat ou
  un accord à la suite d’un échec réseau.

## Facultatif et recette mobile

Dédupliquer les identifiants SSE dans un tampon borné par compte et regrouper
les invalidations rapprochées. Garder la relecture même si ce tampon est vide.
Tester sur les deux plateformes le changement de traduction entre affichage et
validation, l’ouverture d’une seconde session, une liste de 101 blocages, un
retrait de photo hors ligne, une clôture pendant la reconnexion, puis un
changement de compte avec une réponse HTTP retardée. Les tests backend ne
valident pas le rendu, la purge du cache d’images ni les transactions sandbox
des stores sur appareil.

## Exemples pour les tests du client

Extrait d’une entrée de `consents` après validation. Les données et URL de
cet exemple sont fictives.

```json
{
  "consent_type": "terms_of_service_acceptance",
  "granted": true,
  "document_confirmed": true,
  "document_version": "terms-v1",
  "accepted_document_language": "fr",
  "required_document_version": "terms-v1",
  "document_language": "fr",
  "document_url": "https://example.org/fr/terms-v1",
  "document_date": null,
  "updated_at": "2026-01-01T00:00:00.000Z"
}
```

Exemple de réponse à `GET /api/users/me/events` avec `Accept: text/event-stream`.
Conserver les autres gestionnaires de signaux déjà présents. Le premier
événement marque le début de la connexion, sans indiquer quels événements
ont pu être perdus.

```text
event: connected
data: {"server_time":"2026-01-01T00:00:00.000Z"}

id: 019b76da-a800-7000-8000-000000000001
event: matches.invalidated
data: {"occurred_at":"2026-01-01T00:00:01.000Z"}

```

## Ordre de livraison

Pour une mise à jour des textes déjà gérés, utiliser le [catalogue](../database/legal-catalog.md).
La séquence suivante concerne un changement de contrat qui touche des clients encore distribués.

1. Préparer l’application pour les deux formes de réponse, les nouvelles
   erreurs et la reprise SSE. Tester avec l’ancienne et la nouvelle API.
   Ne pas envoyer de nouveaux champs à une version qui les refuse.
2. Sur une copie restaurée, puis lors de la livraison backend, suivre
   [la procédure de migration](../database/adoption.md). Vérifier les quatre éditions
   et leurs traductions sur chaque instance avant le trafic.
3. Activer les requêtes paginées et les preuves explicites sur les clients
   compatibles. Tant que les anciens clients restent actifs, surveiller
   les 409. Prévoir une invitation à mettre à jour l’application pour
   les utilisateurs au-delà de 100 blocages.
4. Décider séparément de la date de retrait du format historique. Ne pas
   confondre l’acceptation d’une édition avec la préférence de langue.
