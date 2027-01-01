# Tester l’API avec Postman

[Documentation](../docs/README.md) · [Contrat HTTP](../docs/api/http-contract.md) · [Administration](../docs/features/administration.md)

## Import

Importer l’un des fichiers JSON avec **Import → Files** :

- [Collection française](postman_collection_fr.json).
- [Collection anglaise](postman_collection_en.json).

Chaque collection contient les 170 requêtes du contrat HTTP. Les scripts après réponse stockent
les tokens et challenges. Pour les vérifications WebAuthn et les webhooks, fournir une preuve réelle
ou une fixture signée par le fournisseur de test.

Vérifier que les en-têtes ajoutés automatiquement par Postman ne doublent pas `Authorization`,
`Origin`, `Idempotency-Key` ou `Cookie`. La [matrice locale](../docs/api/route-checks.md)
décrit les résultats attendus sans session sur la base de test.

Exécuter les requêtes choisies une par une. Certaines modifient/suppriment des données, envoient des SMS ou
créent des opérations d’achat natives. La mention `⚠️` signale ces effets. Ne pas lancer toute la collection
avec Collection Runner sur une base utilisée.

## Variables

Configurer l’onglet **Variables** de la collection importée :

| Variable | Valeur / usage |
| --- | --- |
| `language` | `fr`, `en`, `es` ou `it` ; en-tête `Accept-Language` sur les réponses localisées ; désactiver cet en-tête pour tester la préférence du compte |
| `baseUrl` | `http://127.0.0.1:8080` sur le serveur, `http://<IP_LAN_SERVEUR>:8080` sur le LAN, ou domaine HTTPS API ; sans `/api` ni slash final |
| `phoneNumber`, `otp` | Téléphone français E.164 `+33…` et code reçu |
| `accessToken`, `refreshToken` | Remplis après vérification OTP ou refresh réussi |
| `refreshRecoveryId` | UUIDv4 généré avant la rotation et conservé en cas de réponse perdue |
| `deletionToken`, `webDeletionToken` | Jetons à usage unique du mobile et du parcours web, alimentés séparément après un `201` |
| `adminCookie` | Cookie admin complet `nom=valeur`, issu d’une session WebAuthn valide |
| `adminOrigin` | Valeur exacte de `ADMIN_WEBAUTHN_ORIGIN`, par exemple `https://admin.example.test` |
| `bootstrapToken`, `challengeId` | Jeton émis par le serveur et challenge à usage unique ; ne sont pas des credentials WebAuthn |
| `targetUserId`, `matchId`, `photoId`, etc. | UUID réels du jeu de données testé ; remplir uniquement ceux requis par la requête |
| `dsrId`, `assistedExportId`, `supportCaseId` | Identifiants de la demande RGPD, de l’autorisation de téléchargement ou du dossier d’assistance renvoyés par l’API |
| `erasureReceiptCode`, `guestSupportCode` | Codes renvoyés lors de la création du reçu ou du dossier invité. Les copier dans les valeurs locales de la collection |
| `auditReason` | Motif de consultation/action ; facultatif pour le superadmin selon le contrat |
| `continuationCreditCost` | Coût maximal accepté : `1` pour Free, `0` pour Premium ; lire le quota avant le clic |
| `rewardPlatform`, `rewardId` | `android` ou `ios`, puis UUID de l’intention publicitaire préparée ; aucun UUID de compte transmis à AdMob |
| `admobSignedQuery` | Query complète du callback SSV réel, sans `?`, ordre et encodage inchangés ; une chaîne fabriquée ne donne aucun crédit |
| `pageSize` | Valeur de `limit` entre 1 et 100, par défaut 20 dans Postman |
| `cursor`, `before` | Valeur de `next_cursor` de la page précédente, selon le paramètre proposé par la route |
| `legalSlug`, `legalEdition` | Document à lire et version archivée facultative (`ed-…`) |
| `legalActiveVersion` | Valeur de `active_version` du document avant l’enregistrement d’un brouillon |
| `moderationVersion`, `smsSafetyVersion`, `phonePolicyVersion` | Version chargée par la lecture du dossier, de la protection SMS ou par la recherche du numéro |
| `revenuePeriod` | Période des métriques et revenus (`revenue_period`). Le bilan des boutiques utilise son propre paramètre `period` |
| Variables de webhook | En-têtes/signatures valides obtenus du fournisseur ou d’une fixture de test |

Un environnement Postman peut masquer une variable de collection portant le même nom : vérifier les valeurs
résolues avant l’envoi. Après les essais, supprimer les tokens/cookies/jetons des variables avant export ou partage.

Dans **Params**, les filtres facultatifs et les curseurs sont décochés à l’import.
Pour passer à la page suivante, copier `next_cursor` tel quel dans la variable proposée
et cocher la ligne correspondante. Conserver la même route et les mêmes filtres.
Décocher la ligne pour repartir de la première page. Laisser `offset` désactivé
quand un curseur est utilisé. La liste des numéros bloqués utilise uniquement `limit` et `offset`.

## Parcours mobile conseillé

1. Tester `/health/live`, puis `/health/ready`.
2. Envoyer l’OTP, vérifier le code et obtenir les deux tokens.
3. Définir la préférence avec `PATCH /api/users/me/language`, puis lire et accepter les versions courantes des textes.
4. Compléter le profil et les consentements sensible/localisation avant les données concernées.
5. Tester catalogues, photo, feed, swipes, matchs et messages avec plusieurs comptes fictifs.
6. Tester ensuite les erreurs, révocations et effacements sur des comptes jetables.

### Éditions et blocages

Pour les accords explicites, [publier les éditions](../docs/database/adoption.md) côté serveur avant le test.
Dans chaque collection, remplir les variables `<consent_type>Version` et
`<consent_type>Language` à partir de `required_document_version` et
`document_language` du GET. Exemple pour la localisation, `location_consentVersion`
et `location_consentLanguage`. Les valeurs sont vides à l’import. Consulter
[les exemples](../docs/api/mobile-transition.md) pour le retrait, les conflits
et la pagination de la liste des blocages.

### OTP et idempotence

La collection utilise `{{$guid}}` pour une nouvelle intention d’envoi et transmet `challenge_bound: true`.
Le mobile reçoit un `202` générique avec `resend_after_seconds` et `challenge_id` après mise en file durable.
La collection mémorise le challenge pour l’envoyer à la vérification. Le worker outbox doit tourner.
Un numéro déjà connu en inscription (`registration: true`), ou inconnu en connexion, ne reçoit aucun
SMS et garde la même réponse publique. La vérification reste nécessaire pour ouvrir une session.

Après une réponse perdue, reprendre l’UUID réellement envoyé dans la Console Postman et le mettre
explicitement dans `Idempotency-Key`, avec les mêmes téléphone, langue et parcours. Ce rejeu ne
déclenche aucun second SMS et ne prolonge pas le délai. Un nouvel UUID avant le délai partagé
renvoie `429 otp_resend_too_soon` et `Retry-After`. Ne pas laisser `{{$guid}}` changer la clé à chaque
retry incertain. Pour un vrai renvoi, attendre le délai puis créer une nouvelle intention explicite.

Le refresh envoie le même `refreshRecoveryId` dans le champ `recovery_id` et l’en-tête
`Idempotency-Key`. En cas de réponse perdue, relancer la requête avec les mêmes valeurs
de `refreshToken` et `refreshRecoveryId`. Après une rotation ou une connexion réussie,
la collection remplace les jetons et vide la clé. Ne pas lancer deux rotations en parallèle.
Voir la [reprise de session](../docs/features/refresh-recovery.md).

## Parcours administrateur

Enrôler puis connecter la passkey dans le navigateur selon [Administration](../docs/features/administration.md).
Pour les requêtes Postman, renseigner localement le cookie de cette session et `adminOrigin` ; le nom du
cookie est `__Host-histae_admin_session` en HTTPS et `histae_admin_session` en HTTP local.
Les actions sensibles peuvent demander une connexion WebAuthn récente.

Les requêtes d’options/verify sont documentées pour intégrer WebAuthn ; Postman seul ne remplace pas
la cérémonie du navigateur. Un JWT mobile ne donne aucun droit sur `/api/admin`.

### Vérifier ou publier un document légal

Pour une vérification en lecture seule avec une session superadmin, contrôler les quatre entrées
de `documents` et les six fiches de `overview` dans `GET /api/admin/legal/documents`.
Lire ensuite `GET /api/admin/legal/documents/history?slug=terms-of-use&section=editions`.
Conserver le même slug et la même section pendant la pagination.
Voir les [historiques](../docs/api/admin-permissions.md#historiques-des-documents-légaux).

Pour enregistrer un brouillon, lire `GET /api/admin/legal/content` avec le même `legalSlug`.
Dans le PATCH, utiliser `legalActiveVersion` ou la valeur JSON `null` si aucune version
n’est active. En présence d’un brouillon, renseigner aussi `draft_revision` avec la valeur
de `draft.revision` et vérifier les quatre traductions avant envoi.

La requête administrative `PATCH /api/admin/legal/documents` publie réellement.
Sur une pile jetable, lire `GET /api/admin/legal/documents`, renseigner
`legalReviewReference` et charger la version courante dans
`terms_of_service_acceptanceVersion` et choisir dans `publishable_versions` de la fiche correspondante une édition encore disponible pour
`newLegalDocumentVersion`, vide à l’import. Pour une première publication, remplacer la valeur de `expected_version` par `null` sans guillemets. Fournir l’origine autorisée et le
cookie d’une session superadmin récente. Relire après le 204 ou un conflit.
Ne jamais inclure cette requête dans une exécution globale en production.

Pour corriger uniquement la référence, utiliser `PATCH /api/admin/legal/documents/review-reference`.
Reporter la version et la référence courante du GET dans `terms_of_service_acceptanceVersion`
et `currentLegalReviewReference`. Si celle-ci est nulle, remplacer la valeur de
`expected_review_reference` par `null` sans guillemets. Renseigner la nouvelle
valeur dans `legalReviewReference`. Cette écriture réelle est journalisée.

## Photos, webhooks et effets réels

- Photo : sélectionner un vrai fichier dans le corps multipart ; conserver sa clé pour rejouer la même intention.
- URL S3 signée : l’endpoint doit être joignable depuis la machine cliente ; voir [Accès LAN](../docs/deployment/container-deployment.md#acces-lan).
- Pour Sweego, conserver les octets du corps signé. Pour Apple, conserver le JWS `signedPayload`.
  Pour Google Play, transmettre le JWT OIDC et l’enveloppe Pub/Sub. Voir le [contrat des intégrations](../docs/api/http-contract.md#routes-publiques-et-integrations).
- Effacement, suppression de catalogue, retrait de rôle et abandon outbox : relire la description et la cible
  avant l’envoi ; réserver ces essais aux données de test.

En cas de timeout LAN, vérifier d’abord IP active, port publié et readiness depuis le serveur.
Les codes API doivent être interprétés par `error.code`, pas par le texte du message.

## Continuations et crédits

Lire le quota, puis utiliser `PATCH /api/matches/:id/continue` avec le coût explicite attendu.
Vérifier la réservation après le premier accord et le quota de chaque compte après l’accord mutuel.

Le dossier de récompenses prépare, lit et annule une intention propriétaire. La requête webhook nécessite une vraie preuve AdMob ; les collections ne génèrent aucune signature. Le fournisseur désactivé renvoie `503 advertising_disabled`, comme le `.env` local par défaut. Voir [Activation et tests](../docs/features/continuation-and-rewards.md).

## Parcours multilingue

Voir [Internationalisation](../docs/api/internationalization.md). Vérifier les quatre langues du catalogue,
les champs `translations` des traits/questions admin, les URL documentaires et la langue acceptée,
l’exception `language` des appareils, puis les prix localisés du store. Les prix, UUID, catégories, réponses personnelles
et curseurs ne changent pas. Pour changer la langue d’un envoi OTP, créer une nouvelle intention après le délai de renvoi.

## Stores et accès aux données sur le Web

La section correspondante couvre les intentions/vérifications natives, webhooks Apple/Google, rapports
admin et session web OTP. Renseigner `storeProvider`, IDs/receipts réels de test et signatures valides.
Les placeholders ne donnent jamais Premium. Ne pas exporter les purchaseTokens ni cookies.
Pour le parcours web, configurer `webAccountOrigin` exact, une clé UUIDv4 `webAccountOtpKey`, puis `webAccountCookie` (ou le gestionnaire de cookies Postman). Le challenge
est mémorisé après 202. Le cookie web est distinct du cookie admin et du Bearer mobile.
Normaliser les rapports des stores selon le [format d’import](../docs/api/http-contract.md#administration-des-achats-natifs).
Voir [le guide](../docs/features/store-billing.md).

Pour une correction d’identité administrateur, renseigner `identityRevision` avec la révision actuelle de la fiche cible. Pour une nouvelle publication légale, sélectionner une version complète du registre `editions` fourni par le catalogue administratif.

Pour les deux téléchargements d’export, contrôler la longueur et le JSON complet avant de
conserver le fichier. Le champ facultatif `photo_webp_base64` dépend de la [configuration de
portabilité](../docs/features/privacy-and-photo-security.md#exports). Ne pas sauvegarder les
réponses personnelles dans des exemples ou des espaces partagés.
