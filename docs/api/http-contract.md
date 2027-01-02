# Histae API — contrat HTTP

[Index](../README.md) · [Postman](../../postman/README.md) · [Configuration](../development/configuration.md)

Cette référence décrit les requêtes et réponses exposées aux clients mobiles, web et
administratifs ainsi qu’aux fournisseurs. Les tableaux recensent **170 couples méthode–chemin**.
L’inventaire Axum et les deux collections Postman sont comparés aux tableaux par un test.
La [matrice de vérification](route-checks.md) indique la réponse attendue de chaque route sans session.

## Sommaire

- [Conventions communes](#conventions-communes)
- [Routes publiques et intégrations](#routes-publiques-et-integrations)
  - [OTP et catalogue](#connexion-mobile-et-catalogue)
  - [Webhook Sweego](#webhook-sweego)
- [Client mobile](#client-mobile)
  - [Sessions](#session-et-deconnexion), [consentements](#consentements), [profil](#profil-et-preferences)
  - [Photo](#photo-unique), [traits et questions](#traits-et-questions-de-profil)
  - [Découverte, matchs et messages](#decouverte-matchs-et-messages)
  - [Temps réel](#appareils-et-temps-reel), [abonnement](#abonnement), [droits et effacement](#droits-effacement-et-surete)
- [Administration](#administration)
  - [WebAuthn](#entree-webauthn), [sessions et passkeys](#sessions-et-passkeys)
  - [Édition et lecture des textes juridiques](#édition-et-lecture-des-textes-juridiques)
  - [Publication des documents légaux](#publication-des-documents-légaux)
  - [Comptes et droits](#comptes-signalements-et-droits), [catalogue et modération](#catalogue-et-moderation)
  - [Exploitation et reprises](#exploitation-et-reprises)
- [Validation du contrat](#entretien-du-contrat)

<a id="conventions-communes"></a>

## Conventions communes

### Chemins, entrées et réponses

Les tableaux donnent les **chemins complets**, préfixe `/api` inclus. Seules les routes `/health/live` et `/health/ready` sont hors de ce préfixe. `:id`, `:userId`, etc. représentent des paramètres à remplacer, généralement des UUID.

Les corps sont JSON, sauf l’upload photo multipart. Les champs inconnus sont refusés. Dans les tableaux, `?` signifie « facultatif », `A | B` indique les valeurs admises et une liste de noms représente les champs d’un objet, pas un exemple JSON littéral. Une réponse `204` n’a pas de corps.

- Le corps JSON est limité à **1 Mio** et 16 384 valeurs, objets et tableaux compris. Les clés dupliquées et les corps non vides sur GET ou HEAD sont refusés. Les limites métier peuvent être plus petites.
- Lecture du corps limitée à **10 secondes** (`408 request_body_timeout`). Par instance, les routes ordinaires admettent 256 requêtes en traitement. Les méthodes autres que GET et HEAD gardent une place jusqu’au retour du gestionnaire. Les capacités sont distinctes pour les corps ordinaires (64), les photos (8), chaque store (4) et les autres callbacks (8 partagées). La saturation retourne `503` avec `Retry-After`.
- Photos : **500 000 octets** maximum en entrée et après conversion WebP.
- Dates de naissance : date calendrier stricte `YYYY-MM-DD`, jamais un timestamp.
- Horodatages : ISO 8601 avec fuseau ; traiter les curseurs comme des chaînes opaques.
- Prix du catalogue : centimes, avec devise explicite. Distances : kilomètres.
- Envoyer une seule valeur par en-tête `Authorization`, `Idempotency-Key` ou `Origin` lorsque la route l’exige. Une valeur répétée échoue au contrôle correspondant. Pour les sessions web et admin, regrouper les cookies dans un seul en-tête `Cookie` et transmettre une seule fois le cookie de session.
- Les réponses portent `Cache-Control: no-store` et les protections du navigateur. La configuration de production ajoute HSTS. L’API conserve un `X-Request-ID` unique au format UUID v4. S’il est absent, répété ou invalide, elle génère un nouvel identifiant.
- Lorsque CORS est activé, les prérequêtes `OPTIONS` avec `Origin` et `Access-Control-Request-Method` reçoivent aussi les protections du navigateur et `no-store`. Elles restent sans `X-Request-ID` et ne consomment pas le quota global. Seule une origine unique autorisée reçoit `Access-Control-Allow-Origin`.
- Les identifiants des messages, notifications et événements outbox peuvent être des UUID v4 historiques
  ou des UUID v7 nouvellement générés. Leur forme JSON reste une chaîne UUID ; les clients les traitent
  comme des identifiants opaques. Les clés d’idempotence et les identifiants d’authentification restent en v4.

### Langues

`Accept-Language` accepte `fr`, `en`, `es`, `it`, les variantes régionales et les priorités `q`.
Il prime pour la requête sur la langue du compte ; sans en-tête, le catalogue public utilise le français.
Les réponses localisées exposent `Content-Language` et `Vary: Accept-Language`.
Les traductions manquantes se replient sur le français, sans changer UUID, codes, ordre ou curseurs.
Voir [internationalisation](internationalization.md) pour les règles de négociation et les champs localisés.

### Authentification et autorisations

| Public | Justificatif | Règle |
| --- | --- | --- |
| Public | Aucun JWT/cookie | Ne dispense pas d’un OTP, d’une signature de webhook ou d’un secret d’enrôlement lorsqu’ils sont requis. |
| Mobile | `Authorization: Bearer <access_token>` | Compte actif, non banni ; CGU et notice courantes requises pour un rôle utilisateur. |
| Admin | Cookie de session WebAuthn `HttpOnly; SameSite=Strict` | Rôle `admin` ou `superadmin`. Aucun JWT mobile accepté, même avec un rôle administratif. |

Les routes mobiles marquées **onboarding incomplet accepté** restent accessibles avant acceptation des textes. Le contrôle global renvoie sinon `403 onboarding_incomplete`. Le sexe et les préférences exigent aussi le consentement sensible, la présence celui de localisation : `403 required_consent_missing`. Un retrait concurrent empêche une requête préalablement validée de réintroduire les données effacées.

Toute mutation authentifiée par session admin exige l’en-tête `Origin` égal à `ADMIN_WEBAUTHN_ORIGIN`. Pour les routes publiques de connexion/enrôlement, l’origine est vérifiée dans la preuve WebAuthn lors de sa validation, pas par ce guard de session. Les actions marquées **récentes** exigent une authentification WebAuthn récente (moins de dix minutes par défaut). Les consultations sensibles sont auditées ; le motif est obligatoire pour un admin et facultatif pour le superadmin. Sans motif fourni, l’API inscrit un libellé automatique dans l’audit.

Lorsque `ADMIN_WEBAUTHN_ORIGIN` est en HTTPS, le cookie s'appelle `__Host-histae_admin_session` et contient `Secure; HttpOnly; SameSite=Strict; Path=/`, sans `Domain`, dans tous les environnements. Seul le développement HTTP sur `localhost` conserve le cookie non sécurisé.

<a id="erreurs-et-limites-de-debit"></a>

### Erreurs et limites de débit

```json
{
  "error": {
    "code": "required_consent_missing",
    "message": "The required consent has not been granted."
  }
}
```

Le client doit interpréter `error.code`, pas le texte de `message`. Aucune stack n’est exposée.

| Statut | Interprétation habituelle |
| --- | --- |
| 400 | Corps, paramètre, curseur ou clé d’idempotence invalide. |
| 401 | Authentification absente, expirée ou invalide. |
| 403 | Autorisation, onboarding, consentement ou quota insuffisant. |
| 404 | Route inconnue (`route_not_found`), ressource absente ou non accessible au demandeur. |
| 405 | Méthode indisponible sur un chemin connu (`method_not_allowed`). L’en-tête `Allow` liste les méthodes de cette route, dont HEAD pour GET. |
| 409 | Conflit d’état, de version ou d’idempotence. |
| 410 | Match expiré. |
| 413 | Taille du fichier ou du corps dépassée. |
| 429 | Limite de débit dépassée ; respecter `Retry-After` lorsqu’il est fourni. |
| 503 | Dépendance ou protection temporairement indisponible. |

Une limite globale par IP s’ajoute aux limites dédiées. Les seuils par défaut indiqués ci-dessous sont configurables. Le dépassement renvoie `rate_limit_exceeded`. Si Valkey est indisponible, la protection bloque les requêtes avec `rate_limit_unavailable`. Les webhooks Apple, Google Play, Sweego et AdMob ont chacun leur propre limite à la place de la limite globale.

La fenêtre fixe commence au premier appel pour chaque clé. Deux rafales peuvent se suivre à la frontière. Le délai `Retry-After` sur dépassement est arrondi à la seconde supérieure, avec un minimum d’une seconde. Un compteur invalide ou une expiration manquante produit un 503. Aucun quota distribué ne bascule vers la mémoire locale. En développement, la mémoire est limitée à 32 partitions de 2 048 clés. Une partition pleine refuse une nouvelle identité sans effacer un compteur actif.

### Pagination

Sauf indication contraire, `limit` vaut 20, entre 1 et 100. Les collections paginées exposent `next_cursor` : le réutiliser avec les mêmes filtres, jusqu’à `null`. Ne pas le décoder ni le reconstruire avec les dates ou distances arrondies affichées. Le curseur du feed est chiffré, lié à l'utilisateur et expire après 15 minutes ; en cas de `invalid_cursor`, recommencer sans curseur. La rotation JWT laisse ces curseurs valides. Une rotation de la clé de découverte les invalide.

Dans le feed, une page vide avec `next_cursor` non nul indique que la recherche a atteint sa limite avant de pouvoir conclure. Continuer avec ce curseur, même sans profil affiché. Seul un curseur nul indique la fin. Les positions peuvent changer entre deux pages. Dédupliquer les profils par `user_id` côté client.

`offset` est déprécié ; seules les routes qui le mentionnent l’acceptent. Avec un curseur, il doit être nul. Les curseurs évitent les décalages d’offset, mais **ne figent pas un instantané** : un nouveau message, un changement de statut ou de position peut modifier l’ordre ou l’éligibilité pendant le parcours. Dédupliquer les identifiants côté client et rafraîchir la liste si nécessaire.

Pour `GET /api/admin/auth/events` et `GET /api/admin/outbox/dead-letters`, le curseur conserve
l’instant à la microseconde et l’UUID de départage. Réutiliser `next_cursor` tel quel.
Les anciens curseurs à la milliseconde restent acceptés. Recommencer à la première page
pour relire les événements éventuellement omis lors d’un parcours antérieur.

Les listes non paginées ne doivent pas recevoir arbitrairement `limit` ou `cursor`.

<a id="idempotence-et-reponses-perdues"></a>

### Idempotence et réponses perdues

Il n’existe pas de mécanisme de retry universel.

| Opération | Comportement attendu du client |
| --- | --- |
| Envoi OTP, photo, message | Fournir `Idempotency-Key: <UUID v4>` et conserver la même clé et le même contenu pour la même intention. Les fenêtres et conflits sont propres au parcours. |
| Refresh mobile | Un seul appel à la fois. **Pas de retry aveugle** après perte de réponse ; voir le parcours ci-dessous. |
| Consentements, attribution/retrait de trait | Rejouer un état identique ne doit pas dupliquer l’effet. |
| Swipe | Rejouer le même choix conservé est accepté si la cible reste éligible. Un like retrouve le même match encore ouvert ; un match terminé ou expiré n’est pas rouvert. |
| Effacement du compte | Le jeton est à usage unique. Un `202` indique une acceptation durable, pas la fin des suppressions. |
| Revue admin | Relire après conflit de version ou d’état ; ne pas écraser automatiquement la décision d’un autre opérateur. |

<a id="routes-publiques-et-integrations"></a>

## Routes publiques et intégrations

### Connexion mobile et catalogue

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/auth/otp/send` | `{ phone_number, registration?: boolean, challenge_bound: true }` + clé d’idempotence → `202 { message, resend_after_seconds, challenge_id }`. |
| POST | `/api/auth/otp/verify` | `{ phone_number, otp, challenge_id: UUIDv4 }` → `200 { access_token, refresh_token }`. |
| POST | `/api/auth/refresh` | `{ refresh_token, recovery_id? }` + `Idempotency-Key` facultatif → `200 { access_token, refresh_token }`. |
| GET | `/api/plans` | `200 { plans: [...], offers: [...] }` ; trois offres commerciales et leurs plans de droits, avec quotas et fonctionnalités. |
| GET | `/api/public/legal` | Paramètres `slug`, `language` et `version` (facultative). Renvoie le Markdown publié, la langue, le slug, la version de contenu et son SHA-256. Une édition absente donne 404. La version de contenu ne remplace jamais la version à accepter. |
| GET | `/api/legal/documents` | `200 { documents: [{ consent_type, required_document_version, document_url, document_language, document_date }] }` ; quatre documents courants, publics et localisés selon `Accept-Language`, sans compte ni preuve de consentement. Avant la publication des quatre éditions, le catalogue et les routes de consentement renvoient `503 legal_documents_unavailable`. `Cache-Control: no-store`. |

Une édition archivée renvoie aussi `document_sha256` (SHA-256 du Markdown canonique UTF-8 normalisé en LF) et son propre chemin stable. Une édition historique sans archive authentifiée conserve son URL de configuration et aucun hash n’est inventé. Le client administratif reçoit les candidats `editions` avec leurs quatre traductions, URL et empreintes. La publication d’un nouvel identifiant absent du registre renvoie `400 legal_edition_unknown`.

`document_date` est la date publique de la version courante requise (`required_document_version`),
au format `YYYY-MM-DD` ou `null` si elle n’est pas configurée. La même métadonnée est exposée dans
les consentements authentifiés, y compris lorsqu’une version plus ancienne a été acceptée.
Elle est indépendante de `updated_at`, qui date l’accord/retrait de l’utilisateur ; le catalogue
public n’expose aucune preuve de consentement ni date utilisateur.

**Inscription avant téléphone.** Le mobile présente d’abord les documents de cette route. CGU et notice sont requises. Sexe et préférences sont collectés seulement après un choix positif pour les données sensibles. La localisation reste un choix distinct. Le brouillon reste en mémoire. Aucun profil ni consentement n’est enregistré avant la vérification OTP. Après authentification, il compare versions, URL et langues aux documents propriétaires avant de sauvegarder les choix explicites, puis le profil et les préférences autorisées. Un changement de document impose une nouvelle présentation et un nouveau choix. La route publique ne crée aucun compte et ne modifie aucun consentement.

**OTP.** L’API accepte les téléphones français E.164 `+33…`. L’envoi est limité par IP et numéro pseudonymisé, et la vérification par IP. `RATE_LIMIT_OTP` fixe ces quotas à 5/h par défaut, indépendamment pour le mobile et le web. La validité du code suit `OTP_TTL`. La vérification consomme le code une seule fois et crée un compte utilisateur si nécessaire après une demande d’inscription.

Pour lier un code à sa demande, envoyer `challenge_bound: true` et conserver en mémoire le `challenge_id` aléatoire renvoyé par le serveur. Utiliser ce même identifiant dans `/verify`. Un rejeu de `/send` restitue le même challenge. Cinq codes erronés épuisent uniquement ce challenge. Le téléphone et l’identifiant doivent correspondre à une demande dont le SMS a été accepté. La réponse `401 invalid_or_expired_otp` couvre aussi un challenge inconnu, épuisé ou consommé.

Le challenge est obligatoire en production. Sans `challenge_bound: true` à l’envoi ou sans `challenge_id` à la vérification, l’API renvoie `400 otp_challenge_required`. En développement et en test, définir `MOBILE_OTP_REQUIRE_CHALLENGE=true` pour reproduire ce comportement.

Le compte de revue Google Play utilise un code réutilisable pour un seul numéro fictif pendant la fenêtre configurée. Chaque connexion de production exige le dernier `challenge_id` valide du numéro, à usage unique. Son `/send` conserve le délai de renvoi et enregistre une intention sans téléphone chiffré ni SMS/outbox. La première création exige `registration: true` dans la dernière intention encore valide. La date de fin borne aussi les sessions existantes. Les quotas et validations s’appliquent aux comptes de revue. [Accès de revue Google Play](../features/google-play-review.md)

Pour une inscription, le client envoie `registration: true`. Les deux parcours répondent de manière générique : un numéro déjà enregistré en inscription, ou inconnu en connexion, ouvre le même écran de code, mais ne reçoit aucun SMS. Aucun renseignement sur l’existence du compte ni sur la livraison n’est exposé par cette route.

Le `202` confirme l’écriture durable de la demande et de son événement outbox dans la même transaction. Le worker vérifie l’éligibilité avant d’envoyer le SMS. Il acquitte les demandes expirées et les demandes historiques remplacées. Le téléphone chiffré est effacé après traitement et les métadonnées expirent selon `OTP_TTL`.

Un nouvel UUID pour le même téléphone avant `OTP_RESEND_COOLDOWN` reçoit `429 otp_resend_too_soon` avec `Retry-After`. Ce délai est partagé entre instances et entre inscription et connexion mobiles. Un rejeu du même UUID conserve le délai initial sans nouvel envoi et renvoie le nombre de secondes restant. Changer le téléphone, le type de parcours, la langue ou `challenge_bound` avec le même UUID renvoie `409 idempotency_key_conflict`. Les quotas IP/téléphone s’appliquent également aux demandes supprimées et aux rejeux. La vérification reste possible pendant le délai de renvoi.

Le worker conserve les états de livraison et ne répète jamais un appel fournisseur incertain avec la même intention. Un callback signé peut confirmer le code initial, jamais réactiver un code consommé, expiré ou remplacé. Une réponse HTTP perdue se reprend avec le même UUID et les mêmes paramètres ; un nouvel envoi exige une action explicite après le délai. Configuration : [variables OTP](../development/configuration.md#groupes-de-variables) ; diagnostic : [Exploitation](../operations/operations.md#diagnostic-de-demarrage).

**Refresh.** Envoyer le dernier refresh sous la forme opaque reçue `jti:secret`, puis enregistrer atomiquement la nouvelle paire. Pour une rotation récupérable, persister d'abord ce refresh et une clé UUIDv4 puis envoyer cette clé dans `Idempotency-Key` et `recovery_id`. Une reprise doit conserver exactement ces deux éléments. Pendant sept jours après la première rotation, la même tentative restitue le refresh de remplacement encore actif et un access token, sans nouveau descendant ni prolongation des échéances. Le résultat stocké est chiffré et lié au secret original et à la clé. Les sessions révoquées, les remplacements déjà renouvelés et les reprises hors délai ne sont pas récupérables. Une ancienne tentative reconnue mais expirée ne révoque pas son descendant plus récent. Un ancien refresh authentique non expiré présenté avec une autre clé, ou sans clé, révoque toujours sa famille (`401 invalid_or_expired_refresh_token`). Sans clé, la rotation historique reste stricte. Le mode de reprise exige `recovery_id` et la même clé unique dans l'en-tête ; un seul des deux est refusé avant rotation. Un en-tête invalide, multiple ou différent du champ donne `400 invalid_idempotency_key` ; un corps mal formé donne `400 invalid_request_body`. Limite inchangée : 30/15 min/IP, reprises comprises. Voir [Reprise des sessions](../features/refresh-recovery.md).

Erreurs utiles : `authentication_required`, `invalid_or_expired_access_token`, `invalid_or_expired_refresh_token`, `invalid_idempotency_key`, `idempotency_key_conflict`, `otp_resend_too_soon`, `otp_rate_limit_exceeded`, `refresh_rate_limit_exceeded`. Les durées et clés sont décrites dans [Configuration](../development/configuration.md#groupes-de-variables).

**Plans et offres.** `plans` expose les niveaux de droits `free` et `premium`, avec prix du catalogue
mensuel/annuel, devise, fonctionnalités et quotas (`weekly_included_credits`,
`weekly_continuation_limit`, `advertising_credit_stock_limit`, `ads_removed`, `rewarded_advertising_enabled`).
`offers` expose les trois choix commerciaux, dans cet ordre lorsque les deux plans sont actifs :

| `code` | `display_name` | `plan_code` | `billing_period` | `price_cents` initial |
| --- | --- | --- | --- | --- |
| `free` | Free | `free` | `null` | 0 |
| `premium_monthly` | Premium Mensuel | `premium` | `monthly` | 500 |
| `premium_annual` | Premium Annuel | `premium` | `annual` | 4800 |

Chaque offre expose aussi `currency`. Les prix et la devise sont projetés depuis
le catalogue PostgreSQL actif ; aucun tarif de secours n'est ajouté aux clients. Les fonctionnalités et
quotas viennent du plan référencé par `plan_code`. Une offre n'est pas publiée si son plan est absent
ou inactif. Le contrat exige `plans` et `offers` ; les réponses ne contenant que `plans` sont rejetées
par les clients. Le champ `trial_days` est supprimé des plans et des offres ; aucun essai n'est proposé.

Les offres décrivent les droits et les prix indicatifs du catalogue. Les achats sont réalisés
uniquement dans les applications Android/iOS ; le prix proposé au paiement vient du SDK du store.

### Protection des envois SMS

Les plafonds concernent les **tentatives d’appel fournisseur** : 5/heure et 10/24 h par numéro, et 100/heure et 500/24 h au total par défaut, en fenêtres glissantes. PostgreSQL sérialise les réservations entre instances. Une réponse perdue ou un échec fournisseur ne rembourse pas de tentative. Les quotas HTTP IP/téléphone restent appliqués avant la mise en file.

Pour le mobile, les refus de budget, la suspension et les états Sweego restent internes au worker : la route conserve son `202` générique. Seuls les quotas HTTP et le délai de renvoi produisent un `429` public. Les autres clients du service OTP, notamment le parcours web, conservent leurs propres codes d’erreur. Un refus pour budget ou suspension ne modifie pas un OTP déjà accepté. La politique des numéros publics est également contrôlée lors de la vérification de l’OTP.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/sms-safety` | Session admin → `200` état global, limites par numéro et globales, compteurs agrégés 5 min/1 h/24 h, pic de trafic, `phone_blocklist_ready`, `phone_blocklist_source_errors` et `version`. Aucun numéro ni hash exposé. |
| PATCH | `/api/admin/sms-safety` | **Superadmin, récente** ; `{ suspended: boolean, version: integer >= 0 }` → `204`, modification globale auditée. `409 resource_changed` si la version a changé. |
| GET | `/api/admin/sms-safety/phone-blocklist` | Session admin ; `limit` 1–100 (50 par défaut), `offset` 0–100000 → `200 { entries, total, sources, ready }`. Numéros masqués et dates des sources, aucun hash. |
| POST | `/api/admin/sms-safety/phone-blocklist/lookup` | Session admin ; `{ phone_number }` français → `200` politique du numéro (`id: null`, `version: 0` si absent). Le téléphone reste dans le corps. |
| PATCH | `/api/admin/sms-safety/phone-blocklist` | **Admin ou superadmin, récente** ; une cible `entry_id` ou `phone_number`, `version`, `decision` (`allow`, `block`, `automatic`), `valid_days` 1–90 sauf `automatic`, `reason?` → `204`. L'admin peut uniquement autoriser et doit justifier (3–1 000 caractères) ; le superadmin peut effectuer les trois décisions sans justification. `409 resource_changed` si version dépassée. |

La reprise conserve les compteurs. `SMS_SENDING_SUSPENDED=true` impose l’arrêt même si la suspension
manuelle est levée. Les autorisations déjà accordées peuvent encore aboutir. Après une réponse de
mutation perdue, relire le GET avant toute nouvelle décision ; ne pas rejouer automatiquement la mutation.
Voir [configuration et exploitation](../features/sms-safety.md) et [numéros publics et exceptions](../features/phone-blocklist.md).

### Webhook Sweego

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/auth/sweego/webhook` | Corps JSON brut + `webhook-id`, `webhook-timestamp`, `webhook-signature` → `200 { received: true }`. |

HMAC-SHA256 obligatoire avec le secret Sweego décodé en base64 ; aucune session mobile/admin. Signature sur
`id.timestamp.corps-brut`, envoi datant de moins de cinq minutes et au plus une minute dans le futur.
Charge signée limitée à 16 Kio. Limite dédiée : 300/min/IP, à la place de la limite globale.
Les DTO des événements pris en charge refusent les champs inconnus ; les métadonnées fournisseur, notamment
le téléphone éventuellement reçu, sont immédiatement écartées après validation et ne sont pas journalisées.

`sms_sent` confirme l’envoi fournisseur, **pas une réception au téléphone démontrée**. `sms_undelivered` marque
l’échec et prévaut sur `sms_sent`, quel que soit l’ordre d’arrivée. Rejeux et callbacks anciens ne réactivent
aucun OTP consommé, expiré ou remplacé. Événements non pris en charge, simulations, autres campagnes/senders
et demandes déjà purgées sont acquittés sans effet. La corrélation utilise `campaign_id` et `swg_uid`.

Erreurs : `401 invalid_sweego_signature`, `400 invalid_sweego_event`, `409 sweego_delivery_conflict`,
`429 sms_webhook_rate_limit_exceeded`, `503 sweego_webhook_unavailable` (configuration absente ou stockage indisponible).
Configuration : [variables OTP](../development/configuration.md#groupes-de-variables).

### Santé

| Méthode | Route | Résultat |
| --- | --- | --- |
| GET | `/health/live` | `200 { status: "ok" }` si le processus répond. |
| GET | `/health/ready` | `200 { status: "ready" }` si les dépendances requises répondent ; sinon `503`. |

La readiness vérifie PostgreSQL, le bucket objet et Valkey lorsqu’il est requis. Ces routes n’exigent pas d’authentification.

<a id="client-mobile"></a>

## Client mobile

Toutes les routes de cette section exigent le Bearer mobile.

<a id="session-et-deconnexion"></a>

### Session et déconnexion

Onboarding incomplet accepté pour toutes les routes de ce tableau. La gestion des sessions, logout compris, partage une limite de 30/15 min/utilisateur.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/auth/me` | `200 { user_id, onboarding_complete }`, sans rôle admin. |
| POST | `/api/auth/logout` | `{ refresh_token, device_id? }` → `204`. |
| GET | `/api/auth/sessions` | `limit, cursor` → `200 { sessions, next_cursor }`. Pas d’offset. |
| DELETE | `/api/auth/sessions/:id` | UUID v4 d’une famille du compte → `204`. |
| POST | `/api/auth/logout-all` | `{ confirm: true }` → `200 { revoked_sessions }`. |

Une session listée expose `id, created_at, last_refreshed_at, expires_at, current`, jamais token, hash, IP ou user-agent. Seules les familles actives sont listées.

Logout révoque la famille du Bearer et ses appareils push ; le refresh doit appartenir à cette famille, un prédécesseur authentique non expiré étant accepté. L’appareil facultatif doit appartenir au compte. La révocation ciblée peut viser la session courante ; elle est idempotente pour une famille déjà révoquée encore référencée. Une famille absente/étrangère renvoie `404 session_not_found`. Logout-all révoque toutes les familles et supprime tous les appareils push. Autres erreurs : `invalid_session_id`, `invalid_session_query`, `session_rate_limit_exceeded`.

### Consentements

Onboarding incomplet accepté.

Une entrée du catalogue public ou authentifié peut aussi contenir `document_sha256`.
Pour une édition archivée, le client doit présenter la traduction identifiée par
`required_document_version` et `document_language`. Vérifier les octets du Markdown
contre l’empreinte annoncée par le catalogue. Une version historique sans empreinte
garde son URL. Voir le [parcours de lecture mobile](mobile-transition.md#lire-le-texte-proposé).

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me/language` | `200 { language }` (`fr`, `en`, `es`, `it`) ; onboarding incomplet accepté. |
| PATCH | `/api/users/me/language` | `{ language }` → même préférence ; onboarding incomplet accepté, aucun consentement modifié. |
| GET | `/api/users/me/consents` | `200 { consents, onboarding_complete, required_actions }`. |
| PUT | `/api/users/me/consents` | `{ consents: [{ consent_type, granted, document_version?, document_language? }] }` → état enrichi (200), ou 204 sans corps si le lot contient uniquement des retraits validés et que la relecture est indisponible. |

Types : `terms_of_service_acceptance`, `privacy_notice_acknowledgement`, `sensitive_data_consent`, `location_consent`. Aucun choix marketing. Chaque type apparaît au plus une fois. Chaque choix retourné indique sa version acceptée éventuelle, `required_document_version`, `document_url` et `document_date` de la version courante requise ; le mobile doit présenter ce texte. Aucune preuve technique IP/user-agent n’est exposée. Pour un lot versionné, fournir les deux champs documentaires sur chaque accord positif. Le serveur compare la version et la langue présentées avec son catalogue. L’accord explicite exige aussi une édition publiée en base. Seul `document_confirmed: true` identifie une preuve explicite. Le format historique reste admis uniquement pour les éditions en mode compatible. La première publication est stricte par défaut. Un conflit renvoie 409 `legal_document_version_conflict` sans écriture partielle. Un retrait facultatif isolé ne requiert aucune preuve. [Compatibilité, retraits et exemples](mobile-transition.md).

Les CGU et la notice ne peuvent pas être retirées via cette route : on peut refuser l’onboarding ou supprimer son compte. Retirer le consentement sensible efface sexe/préférences ; retirer la localisation efface la présence. Un rejeu identique est idempotent.

<a id="profil-et-preferences"></a>

### Profil et préférences

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me` | `200` avec le profil propriétaire et le booléen `sex_locked` ; `404 profile_not_found` s’il n’est pas complété. |
| PATCH | `/api/users/me/profile/bio` | `{ bio: string \| null }` (champ obligatoire) → `200 { message: "profile updated" }`. |
| PATCH | `/api/users/me/profile/sex` | `{ sex: male \| female \| other }` → `200 { message: "profile updated" }`. Consentement sensible actuel et première saisie uniquement. `403` si consentement manquant, `404 profile_not_found` si le profil est absent, `409 profile_identity_locked` si verrouillé. |
| PATCH | `/api/users/me/profile` | `{ firstname, birthdate, sex?, bio? }` → `200 { message: "profile updated" }`. |
| GET | `/api/users/me/preferences` | `200 { min_age, max_age, max_distance_km, looking_for }` ; `404 preferences_not_found`. |
| PATCH | `/api/users/me/preferences` | Ces quatre champs requis → `200 { message: "preferences updated" }`. |
| PATCH | `/api/users/me/presence` | `{ latitude, longitude }` → `200 { message: "presence updated" }`. |

Le profil expose `user_id, firstname, birthdate, profile_answers, moderation`, et `sex, bio, photo` lorsqu’ils existent. Le propriétaire voit son contenu même non approuvé. `moderation.bio` et `moderation.photo` contiennent `status, reasons` ; les réponses ont `moderation_status, moderation_reasons`. Une URL photo propriétaire n’est fournie que si la photo est techniquement prête.

Le prénom et la date de naissance sont requis même pour un PATCH. Le prénom est limité à 100 octets et l’âge minimal est de 18 ans. `sex` accepte `male | female | other | null`. Après suppression des espaces extérieurs, `bio` accepte jusqu’à 1 000 caractères Unicode et 2 000 octets UTF-8, ou `null`. Le prénom, la date de naissance et le sexe sont figés dès la première création du profil.
Le mobile continue d’envoyer les valeurs courantes avec la bio ; toute différence renvoie
`409 profile_identity_locked` sans modifier la bio ni sa modération. Une session mobile
administrateur ne contourne pas cette règle. La correction utilise la route admin dédiée.
Le retrait du consentement sensible continue d’effacer le sexe et les préférences.

Omettre `bio` la remet à `null`. Omettre `sex` équivaut à `null` à la création ;
sur un profil dont le sexe est déjà renseigné, cette omission est refusée avec
`profile_identity_locked`. Cette route n’accepte aucune photo. Une bio modifiée est réanalysée.

Préférences : âges entiers 18–99, distance entière 1–500 km, `looking_for = male | female | both | other`. Présence : latitude entre -90 et 90, longitude entre -180 et 180.

### Photo unique

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| PUT | `/api/users/me/photo` | Multipart `photo` + clé d’idempotence → `200` avec URL propriétaire et modération. |
| DELETE | `/api/users/me/photo` | Aucun corps → `204` dès acceptation durable du retrait. |

**Envoyer.** Un seul fichier, aucun champ additionnel. Extensions admises : `.jpg .jpeg .png .heic .heif .webp`. Nom, MIME déclaré et signature doivent correspondre. L’image ne peut dépasser 40 Mpx ; entrée et résultat sont limités chacun à 500 000 octets. Le résultat est un WebP privé sans métadonnées, au plus 2 048 px. Limite dédiée : 10 tentatives/h/utilisateur.

Exemple de réponse (URL illustrative) :

```json
{
  "message": "photo updated",
  "photo": "https://storage.example.test/signed-photo.webp",
  "moderation_status": "approved",
  "moderation_reasons": []
}
```

**Rejouer.** Après publication, la même clé et les mêmes nom, type MIME et octets permettent de récupérer le résultat pendant 24 heures sans nouvelle conversion ni écriture objet. Contenu différent : `409 idempotency_key_conflict` ; résultat remplacé/supprimé : `409 idempotency_key_consumed` ; traitement actif : `409 photo_update_in_progress`. L’URL signée expire après 60 secondes et impose `Cache-Control: private, no-store`, y compris pour les anciens objets ; ce n’est pas un identifiant durable. Recharger la ressource autorisée pour obtenir une nouvelle URL.

**Après une erreur de stockage.** Si le stockage ne confirme pas l’écriture, l’API renvoie `503 photo_storage_unavailable`. Renvoyer le même fichier avec la même clé. La conversion et l’écriture peuvent recommencer sur un objet distinct. La photo précédente reste visible jusqu’à publication. Si seule la signature de l’URL a échoué après publication, le nouvel essai récupère le résultat existant.

**Délai de réponse.** L’API rend un `503 photo_processing_unavailable` avec `Retry-After: 5` si la requête atteint 12 secondes, lecture du corps comprise. Un traitement déjà admis peut se terminer après ce délai. Relire le profil ou renvoyer le même fichier avec la même clé d’idempotence. Une photo réellement invalide reste un `400 invalid_photo`.

**Capacité de conversion.** Une instance admet au plus cinq uploads simultanés, dont une conversion active. Le convertisseur admet jusqu’à quatre requêtes en attente, pendant cinq secondes au maximum, et borne le traitement à trente-cinq secondes. Saturation et indisponibilité renvoient le même `503`.

**Retirer.** Le `204` rend la photo immédiatement invisible dans les nouvelles lectures ; l’objet est supprimé en arrière-plan. Une panne ultérieure ne rétablit pas la photo. Les URL déjà émises restent soumises à leur expiration ou à la suppression de l’objet.

Autres erreurs : `400 invalid_idempotency_key`, `400 invalid_photo`, `413 photo_too_large`, `404 profile_not_found`, `409 photo_update_conflict`, `429 photo_rate_limit_exceeded`, `503 photo_processing_unavailable`, `503 photo_storage_unavailable`.

**Modération commune.** Les motifs automatiques des textes sont `spam`, `insult`, `personal_contact` et `sexual_content`. Après un upload valide, les photos sont disponibles avec `moderation_status: approved` et des motifs vides. La revue manuelle utilise les routes administratives de modération. Un rejet retire la photo et programme sa suppression. Les statuts `pending | approved | rejected` sont communs aux contenus.

### Traits et questions de profil

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/traits` | `200 { traits: [{ id, name }] }`, catalogue. |
| GET | `/api/users/me/traits` | Même forme, traits attribués au demandeur. |
| POST | `/api/users/me/traits` | `{ traitId }` → `204` ; `404 trait_not_found`. Le champ snake_case `trait_id` est refusé. |
| DELETE | `/api/users/me/traits/:traitId` | UUID → `204`, même si non attribué. |
| GET | `/api/profile-questions` | `200 { questions: [...] }`, catalogue ordonné. |
| GET | `/api/users/me/profile-answers` | `200 { answers: [...] }`, réponses propriétaires ordonnées. |
| PUT | `/api/users/me/profile-answers` | `{ answers: [{ question_id, answer }] }` → même collection remplacée. |

L’attribution d’un trait existant est idempotente. Une question expose `id, code, prompt, category, display_order` ; ordre par `display_order` puis UUID. Une réponse propriétaire expose `question_id, code, question, answer, position, moderation_status, moderation_reasons`.

**Enregistrer les réponses.** Envoyer toute la liste, de zéro à trois questions distinctes, dans l’ordre d’affichage voulu. Après suppression des espaces extérieurs, chaque réponse doit contenir 10 à 300 caractères Unicode et tenir dans 1 000 octets UTF-8. Ces limites s’appliquent aussi au texte normalisé, sur une ligne et sans caractère de contrôle. Un tableau vide efface les réponses. Le remplacement est atomique et relance leur modération. Un profil ou une question absents renvoient respectivement `404 profile_not_found` ou `404 profile_question_not_found`. Si l’administration supprime une question et ses réponses, recharger le catalogue et l’état propriétaire.

<a id="decouverte-matchs-et-messages"></a>

### Découverte, matchs et messages

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me/discovery-status` | `200 { ready, required_actions, presence_expires_at, location }`. |
| GET | `/api/users/me/discovery-settings` | `200 { paused: boolean }`, visibilité persistée du compte. |
| PATCH | `/api/users/me/discovery-settings` | `{ paused: boolean }` strict → même état confirmé ; `false` reprend la découverte. |
| GET | `/api/feed` | `limit, cursor` → `200 { profiles, next_cursor, native_ad? }`. |
| POST | `/api/swipes` | `{ target_user_id, decision: like ou pass }` → `201 { decision, matched, match? }`. |
| GET | `/api/matches/me` | `limit, cursor` (offset déprécié) → `200 { matches, next_cursor }`. |
| GET | `/api/users/me/continuation-quota` | `200` : plan effectif, `used, weekly_credits, free_remaining, advertising_balance, advertising_remaining, reserved, advertising_stock_limit`, `weekly_limit, remaining` pour Free. |
| PATCH | `/api/matches/:id/reveal` | Aucun corps → `200 { message, photos_revealed }`. |
| DELETE | `/api/matches/:id/reveal` | Aucun corps → `200 { message, photos_revealed: false }`. Retrait idempotent de son accord, photos masquées pour les deux participants. |
| PATCH | `/api/matches/:id/continue` | `{ credit_cost: 0 ou 1 }` : coût maximal accepté → `200 { message, match_confirmed }`. |
| PATCH | `/api/matches/:id/end` | Aucun corps → `200 { message: "match ended", status: "ended" }`. |
| GET | `/api/matches/:id/messages` | `limit, cursor` (offset déprécié) → `200 { messages, next_cursor }`. |
| POST | `/api/matches/:id/messages` | `{ content }` + clé d’idempotence → `201` avec le message stable. |
| PATCH | `/api/matches/:id/messages/read` | `{ read_through_message_id }` → `200 { updated_count, read_through_message_id }`. |
| PATCH | `/api/matches/:id/messages/:msgId/read` | Aucun corps → `200 { message: "message marked as read" }`. |

**Découverte.** Demandeur et candidats doivent être actifs, avec sexe, préférences, consentements sensible/localisation courants et zone de découverte encore valide. Les actions de préparation possibles sont `profile, sex, preferences, sensitive_data_consent, location_consent, fresh_presence, resume_discovery, photo`. Le demandeur et les candidats doivent également disposer d’une photo actuelle prête et approuvée. Le feed ne renvoie ni photo ni URL. Les critères âge/sexe/distance s’appliquent dans les deux sens. Blocages, matchs existants et profils déjà swipés sont exclus. Le feed expose `user_id`, prénom, âge, sexe, distance approximative par paliers de 5 km (minimum 5), traits, bio et réponses approuvées. Limites : feed 60/min/utilisateur ; swipe 120/min/utilisateur.

**Échéances de localisation.** Le demandeur et le candidat peuvent utiliser leur dernière zone
jusqu’à son échéance de découverte, 24 heures après le dernier envoi accepté par défaut. La fraîcheur
prend fin après une heure par défaut. À la limite exacte, l’état suivant s’applique. Le résultat
n’indique aucune présence en ligne.

Le statut du compte authentifié ajoute `location: { status, fresh_until, discovery_until }`. Les
états sont `recent`, `valid_zone`, `expired`, `missing` et `consent_required`. Les deux dates
sont des dates UTC ou `null`. Les dates d’une ancienne ligne ne sont plus renvoyées après sa purge
ou en l’absence de consentement courant. `presence_expires_at` reste l’échéance à laquelle le
client doit demander une actualisation pour la découverte et vaut désormais `location.discovery_until`.
`fresh_presence` reste le code d’action de compatibilité pour une zone absente ou inutilisable.
Les deux nouveaux champs temporels ne concernent que le compte qui appelle la route de statut.
Les candidats ne renvoient ni échéances, ni coordonnées, ni identifiants de zones.

**Publicités natives.** Avec `ADVERTISING_PROVIDER=admob` et au moins une unité native configurée,
le feed d’un compte Free contient `native_ad` avec `every_profiles: 15` et les identifiants
publics `android_ad_unit` et/ou `ios_ad_unit`.
`every_profiles` indique l’intervalle entre deux cartes publicitaires, indépendamment de la pagination.
Le client affiche l’annonce sur une carte distincte et avance au profil suivant lorsqu’elle est passée.
Seuls les profils identifiés par `user_id` sont transmis à `POST /api/swipes`. La réponse omet
`native_ad` pour Premium ou si les droits ne peuvent pas être vérifiés. Sans unité pour sa plateforme
ou sans annonce disponible, le client poursuit le feed.

Les coordonnées reçues sont réduites à un centre de zone d’environ 5 km avant stockage. Filtres et tri utilisent ces centres ; `max_distance_km` est donc approximatif aux frontières des zones. Les coordonnées exactes de l’appareil ne sont pas conservées. Le curseur reste chiffré, lié au lecteur, et utilise la distance interne entre centres : deux profils dans le même palier public restent paginés correctement. Le changement de zone est limité à un toutes les cinq minutes, sous verrou transactionnel ; une actualisation dans la même zone reste possible et ne repousse pas cette échéance. Un changement trop rapide renvoie `429 presence_update_limited`, `Retry-After: 300`, sans modifier la présence. Le serveur ne peut pas attester qu’une position déclarée correspond au GPS réel. Voir [Confidentialité et capacité photo](../features/privacy-and-photo-security.md).

**Mode pause.** `paused` vaut `false` à la création du compte et persiste entre sessions/appareils. Avec `true`, le profil est exclu des nouvelles lectures du feed et ne peut plus envoyer ni recevoir de nouveaux swipes ou créer de nouveaux matchs. Les écritures de swipe et de création du match recontrôlent la pause sous verrou de ligne ; une carte chargée avant la pause ne suffit pas à autoriser un nouveau like. Une lecture déjà reçue ne peut pas être effacée à distance. Le diagnostic ajoute `resume_discovery` aux actions requises ; `ready` devient faux. La reprise réévalue les autres prérequis, notamment la validité de la zone de découverte. Matchs, conversations, consentements, photo et abonnement existants sont conservés. Le réglage apparaît dans l’export propriétaire sous `account.discovery_paused`.

Les deux routes de réglage exigent le compte mobile avec onboarding terminé, utilisent le même budget dédié de 60 requêtes/min/utilisateur et n’acceptent aucun identifiant de compte en entrée. Le PATCH est une affectation idempotente, sans rejeu réseau automatique. Erreurs : `400 invalid_discovery_settings`, `429 discovery_settings_rate_limit_exceeded`, erreurs communes de session/base.

Les likes et les profils passés restent valides **30 jours à partir du choix initial**. Une décision de swipe est immuable pendant cette période ; un rejeu ne renouvelle pas son échéance. Après expiration, elle n’exclut plus le profil du feed et un ancien like ne peut plus créer de match. Les autres critères restent appliqués, notamment l’exclusion des matchs déjà enregistrés. Deux likes réciproques valides créent un seul match ; aucun endpoint ne permet de fabriquer directement un match. Erreurs : `409 discovery_not_ready`, `404 discovery_candidate_not_found`, `409 swipe_already_recorded`, `400 invalid_cursor`, `429 swipe_rate_limit_exceeded`, `429 feed_rate_limit_exceeded`, `503 discovery_unavailable`.

La maintenance supprime les décisions arrivées à échéance. L’API vérifie la contrainte de rétention au démarrage.

Après perte de réponse, le rejeu du même like conservé retrouve le match `active`, `awaiting_continuation`
ou `confirmed` encore accessible, sans nouveau match ni notification. Les consentements, positions,
préférences et blocages restent vérifiés. Un choix différent reste interdit ; un match terminé ou expiré
reste exclu. Cette exception de rejeu ne réintroduit jamais le profil dans le feed.

**Matchs.** La liste est triée par activité. Chaque résumé contient l’autre utilisateur (prénom, âge, sexe, bio, traits, `profile_answers`, photo conditionnelle), `my_revealed, photos_revealed, my_continued, unread_count, last_message`. La photo reste `null` avant révélation mutuelle, même approuvée. Les routes mobiles d’un match exigent d’en être participant.

Le match est `active` pendant 24 h, puis `awaiting_continuation` pendant les 24 heures suivantes. **L’envoi est suspendu pendant la décision ; l’historique et les accusés de lecture restent accessibles.** Deux accords valides le rendent `confirmed`, sinon il expire. Les délais partent de l’échéance d’origine, même lorsque la maintenance est tardive. La liste expose l’état calculé selon l’horloge.

Après confirmation, `archived` passe à `true` après 10 jours sans nouveau message. La conversation
reste lisible et utilisable. À J23, la maintenance met en file `match_expiring` pour les
deux participants. À J30, elle supprime le match et ses messages. `inactivity_expires_at`
indique cette échéance, également portée par `expires_at` pour un match confirmé. Un nouveau message
relance le délai et désarchive, sans crédit supplémentaire ; une lecture, une connexion ou un rejeu
ne le relance pas. Le match reste `confirmed` pendant l’archivage. À J30 il disparaît des listes mobiles
et les accès sont refusés même avant le passage du job. Même règle Free/Premium.

Chaque personne Free réserve son propre crédit après acceptation explicite du coût `credit_cost: 1`. Les débits sont atomiques après deux accords ; Premium annonce `credit_cost: 0` et ne consomme aucun crédit. Deux crédits gratuits sont renouvelés chaque lundi à 00:00 UTC, sans cumul. Le stock publicitaire est limité à trois et revient à zéro au même instant ; les crédits doivent être regagnés par vidéo. Free est limité à cinq continuations confirmées par semaine. `remaining` tient compte du stock, des réservations et du plafond ; `weekly_limit` et `remaining` sont omis pour Premium.

Le premier accord renvoie `match_confirmed: false` et met en file une notification
`continuation_requested` pendant que l’autre participant n’a pas encore donné son accord.
`my_continued` expose le choix du demandeur. L’expiration ou la clôture libère les
réservations. Le rejeu d’un match déjà confirmé renvoie `match_confirmed: true` sans
nouveau débit ni événement. Après un changement de plan, relire le quota avant de
présenter à nouveau le coût.

Erreurs de continuation

- `400 invalid_continuation_request`, `403 continuation_quota_reached`, `404 match_not_found`.
- `409 continuation_not_available_yet`, `409 continuation_plan_changed`, `409 invalid_match_state`, `409 messaging_not_available`.
- `410 match_expired`.

Voir [Parcours et crédits](../features/continuation-and-rewards.md) pour les réservations et changements de semaine.

**Partager les photos dans un match.** `PATCH /api/matches/:id/reveal` enregistre l’accord du demandeur.
Les deux participants doivent disposer d’une photo actuelle prête et approuvée, sinon l’API
renvoie `409 photo_required`. `DELETE` retire l’accord du demandeur même si une photo a déjà
disparu. Les deux commandes publient `match.updated` avec l’état `photos_revealed`.
Le retrait masque les deux photos dans les lectures suivantes et conserve l’accord de l’autre
participant, les messages et la continuation. Un remplacement de photo conserve les accords.
Les lectures signent la photo actuelle seulement si les accords et les deux photos sont valides.
Les URL déjà émises expirent au plus tard après 60 secondes. Après une invalidation, retirer
les images affichées et relire le match.

**Mettre fin à un match.** Chaque participant peut clôturer son match, y compris un match expiré, sans accord de l’autre et sans créer de blocage. Le compte doit être authentifié, actif et avoir terminé son onboarding. Un UUID inconnu, un match d’autrui ou un participant supprimé renvoie `404 match_not_found`. Un second appel renvoie le même `200` sans repousser la purge ni répéter l’événement temps réel.

Le match disparaît des listes mobiles des deux participants. Lecture, envoi et marquage des messages, révélation et continuation deviennent indisponibles (`409 messaging_not_available` ou `409 invalid_match_state`), y compris le rejeu d’un ancien envoi. Les messages et états existants sont conservés jusqu’à la purge après 30 jours ; une échéance de purge déjà définie est conservée. Aucun quota de continuation n’est remboursé et les swipes existants restent inchangés.

Après le commit, l’outbox publie pour les deux participants `match.updated` avec `{ match_id, status: "ended" }` : retirer la conversation côté client. Une opération déjà validée avant la clôture peut avoir abouti. Après reconnexion, relire les ressources conformément au contrat SSE.

**Messages.** Contenu non vide, 500 caractères Unicode maximum après retrait des espaces extérieurs ; limite 60/min/utilisateur. Tant que le match reste accessible, rejouer clé/match/contenu identiques renvoie le message existant sans nouvelle notification ; réutiliser la clé pour une autre requête renvoie `409 idempotency_key_conflict`. La lecture par borne marque tous les messages reçus jusqu’à la borne incluse. Un expéditeur ne peut pas marquer son propre message comme lu.

<a id="recompenses-publicitaires"></a>

### Récompenses publicitaires

Les routes propriétaires exigent Bearer, compte actif et onboarding courant. Elles sont destinées aux vidéos volontairement demandées par un compte Free ; elles ne représentent pas un consentement au suivi publicitaire.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/users/me/advertising-rewards` | `{ platform: android ou ios }` → `200 { id, ad_unit, custom_data, expires_at, status, reward_credits }`, intention préparée/reprise. |
| GET | `/api/users/me/advertising-rewards/:id` | Même projection propriétaire ; `status: pending ou credited ou expired ou cancelled`. |
| DELETE | `/api/users/me/advertising-rewards/:id` | Aucun corps → `204`, annulation d’une intention non terminée, idempotente. |
| GET | `/api/auth/admob/webhook` | Public ; query AdMob signée inchangée → `200` vide après crédit/déduplication, ou validation d’URL sans crédit avec le marqueur dédié. |

`credited` signifie qu’un crédit a effectivement été accordé. Une preuve d’une vidéo gagnée la
semaine précédente puis traitée après le lundi à 00:00 UTC reste consommée contre le rejeu,
mais renvoie `expired` sans augmenter le solde courant. Le quota reste la référence pour les
crédits encore disponibles, après consommation ou expiration.

Une intention est opaque, limitée à 15 minutes et à une récompense d’un crédit. Une seule intention en attente occupe une place ; une preuve gagnée avant l’échéance peut arriver dans les 24 heures suivantes. Annuler une intention abandonnée libère cette place mais invalide les preuves ultérieures. L’API crédite uniquement après vérification serveur ECDSA ; le callback client du SDK ne donne aucun crédit. Le rejeu d’une transaction liée à une autre intention est refusé.

Pour **valider l’URL dans la console AdMob**, renseigner `custom_data=histae-ssv-validation` et laisser l’ID utilisateur vide. Ce marqueur est réservé : après vérification de la signature Google et du format des paramètres, l’API répond `200` sans consulter d’intention ni modifier un solde. Aucun UUID d’intention ni compte de test n’est nécessaire pour cette validation. Pour une vraie vidéo, le SDK transmet exclusivement le `custom_data` UUID de l’intention ; les contrôles d’unité, de récompense, de temps et de transaction restent obligatoires. Ne jamais utiliser le marqueur de validation dans le SDK pour obtenir un crédit.

Erreurs : `400 invalid_reward_request`, `400 invalid_reward_id`, `400 invalid_admob_signature`, `400 invalid_admob_reward`, `404 reward_not_found`, `409 advertising_stock_full`, `409 advertising_not_eligible`, `429 advertising_rate_limit_exceeded`, `429 admob_webhook_rate_limit_exceeded`, `503 advertising_disabled`, `503 admob_verification_unavailable`. Les créations reprennent `RATE_LIMIT_BILLING`, les callbacks `RATE_LIMIT_BILLING_WEBHOOK` ; espaces de clés distincts. Comme les autres webhooks de fournisseur, AdMob est exclu de la limite globale IP et dispose de sa limite dédiée. Tant que le fournisseur est désactivé, le webhook renvoie `503 advertising_disabled` avant toute récupération de clés.

[Vérification AdMob](../features/continuation-and-rewards.md#vérification-admob).

<a id="appareils-et-temps-reel"></a>

### Appareils et temps réel

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me/devices` | `200 { devices: [...] }`, sans tokens FCM. |
| POST | `/api/users/me/devices` | `{ push_token, platform: ios ou android, app_version?, language?: fr, en, es, it ou null }` → `201` avec l’appareil public. |
| DELETE | `/api/users/me/devices/:id` | UUID d’un appareil du compte → `204` ; `404 device_not_found`. |
| GET | `/api/users/me/notification-preferences` | `200 { messages, new_matches, continuations, photos, reminders, account_security, discreet }` ; tous booléens, catégories activées et mode discret désactivé par défaut. |
| PATCH | `/api/users/me/notification-preferences` | Au moins un des booléens ci-dessus → `200` avec les préférences complètes ; seuls les champs fournis sont modifiés. |
| GET | `/api/matches/:id/notification-preferences` | `200 { muted, muted_until }` ; choix privé du participant, une sourdine expirée renvoie `false`/`null`. |
| PUT | `/api/matches/:id/notification-preferences` | `{ muted, muted_until? }` → `200` avec le choix privé ; `false`/`null` réactive, `true`/`null` désactive sans échéance, une date future doit être à 31 jours maximum. |
| GET | `/api/users/me/events` | Flux SSE authentifié `text/event-stream`. |

L’appareil expose UUID, `session_id`, plateforme, version et dates d’usage. La session vient du Bearer. Une session a un seul appareil push. Un nouveau jeton remplace l’ancien pour cette session. Réinscrire le même jeton dans la même session conserve l’UUID. Le réinscrire sous une autre session du même compte crée une nouvelle liaison et invalide les livraisons en file pour l’ancienne.

Un jeton déjà lié à un autre compte est refusé avec `409 device_token_conflict`. Pour changer de compte sur le même appareil, fermer la session précédente via `/api/auth/logout` ou supprimer son appareil avant de réinscrire le jeton. Un nouveau jeton FCM permet aussi d’inscrire l’appareil sous le nouveau compte.

Un compte peut enregistrer jusqu’à trois appareils. Une inscription qui dépasserait ce plafond renvoie `409 device_limit_reached`. Les appareils dont la session a expiré ou a été révoquée sont purgés lors d’une inscription réussie. Une liaison historique peut avoir `session_id: null` et compte dans le plafond. Le listage renvoie au plus trois appareils, classés par dernier usage connu. Chaque notification crée au plus trois livraisons, en privilégiant les appareils éligibles les plus récemment utilisés.

Après suppression des espaces en bordure, le jeton doit faire entre 20 et 2 048 octets et la version du client au plus 50 octets. Les caractères de contrôle sont refusés. Une valeur invalide renvoie `400 invalid_device_payload`.

Les préférences exigent une session mobile avec onboarding terminé. Les sourdines ne sont accessibles
qu’au participant demandeur, pour un match ouvert et non expiré, sans blocage entre comptes actifs.
Un tiers reçoit le même `404 notification_settings_unavailable` qu’un match absent ou inaccessible.
Erreurs de validation : `400 invalid_notification_preferences`, `400 invalid_conversation_mute` et
`400 invalid_match_id`. Les préférences filtrent uniquement les push, à la mise en file puis à l’envoi ;
elles ne changent ni les messages, ni les compteurs, ni SSE. Les événements créés pendant une sourdine
ne sont pas remis en file après sa levée. Le mode discret utilise le texte générique sans prénom.

SSE envoie `connected`, un heartbeat toutes les 25 secondes, puis `match.created, match.updated, matches.invalidated, message.created, message.read, subscription.updated`. Le flux ferme à expiration du JWT ou après échec/révocation détecté lors du contrôle de session toutes les 25 secondes. Le même contrôle ferme le flux si une invalidation du compte atteint la file des échecs définitifs ou si le droit Premium effectif change. Le client SSE doit pouvoir envoyer le Bearer. À chaque `connected`, relire les données privées et les droits. `subscription.updated` reste un signal sans détail de paiement.
L’API accepte jusqu’à trois flux ouverts par compte et 512 par instance. Une saturation renvoie
`429 event_stream_limit_reached` ou `503 event_stream_capacity_reached`, avec `Retry-After`.

Le flux ferme aussi lors de la perte du relais ou du dépassement de tampon. La réouverture peut renvoyer 503 `event_relay_unavailable`. Après reconnexion SSE, [relire les ressources](mobile-transition.md). Le serveur ne rejoue pas les événements manqués.
Pour le push, dédupliquer par `notification_id`, car une réponse fournisseur perdue peut
provoquer un doublon. Le contenu privé des messages reste dans les routes authentifiées.
Hors mode discret, une alerte de match peut afficher le prénom actuel du partenaire.
Les données de routage utilisent les identifiants techniques.
Voir [les types, données de routage et conditions de livraison](../features/push-notifications.md).

### Abonnement

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me/subscription` | `200` état effectif Apple / Google, cadeaux Histae et compte de revue. |
| GET | `/api/billing/store-products` | Query `provider=app_store\|google_play` → `200 { provider, offers: [{ billing_period, product_id, base_plan_id }] }` ; public, aucun prix natif. Le paramètre `provider` est obligatoire. Une boutique désactivée renvoie `503 store_unavailable`. |
| POST | `/api/users/me/subscription/purchase-intents` | `{ provider: app_store\|google_play }` → `200 { provider, account_binding, offers }`, compte onboardé. |
| POST | `/api/users/me/subscription/apple/verify` | `{ reference: transactionId }` → `204` après preuve serveur ; relire l’abonnement. |
| POST | `/api/users/me/subscription/google-play/verify` | `{ reference: purchaseToken }` → `204` après preuve serveur ; relire l’abonnement. |
| POST | `/api/billing/apple/webhook` | `{ signedPayload }` JWS Notifications V2 Apple → `200 { received: true }`. |
| POST | `/api/billing/google-play/webhook` | Enveloppe Pub/Sub + `Authorization: Bearer <JWT OIDC>` → `200 { received: true }`. |

État : `plan, provider, status, access_granted, billing_period`, dates de période et d’annulation,
`cancel_at_period_end, management_url`. Les valeurs de `provider` sont `app_store`, `google_play` et `null`.
`management_url` : lien officiel du store ou `null`. `plan` vaut Free si aucun droit courant, même si un historique
Premium existe. Ne jamais déduire les droits du SDK, d’un webhook reçu, d’un redirect ou de `status` seul.
États natifs : `pending, active, grace_period, past_due, on_hold, paused, canceled, expired, revoked`.
Les protections de consentement et la limite 10/min/compte s’appliquent.
Un compte de revue Google Play actif dispose de Premium offert sans expiration : `access_granted: true`,
`provider: null` et `current_period_ends_at: null`, sauf si un abonnement fournisseur actif est prioritaire.
Ce droit est réservé au marqueur serveur de revue ; aucune route utilisateur ne peut le définir.
Un achat possède un compte immuable ; un reçu d’un autre compte renvoie `409 store_purchase_account_conflict`.
Les deux routes mobiles de vérification ont un délai de réponse de 12 secondes côté API, dont
10 secondes au plus pour l’appel au vérificateur. En cas de dépassement, l’API renvoie
`503 store_unavailable` avec `Retry-After: 5`. Une reprise utilise la même référence.
Autres erreurs : `503 store_unavailable`, `422 invalid_store_purchase`, `409 subscription_already_active`.
Voir [achats stores](../features/store-billing.md) pour les états, acquittements, restauration et notifications.

<a id="gestion-des-donnees-web"></a>

### Gestion des données par session web

La vérification OTP ouvre une session web de trente minutes utilisable pour la gestion des données
et le suivi des demandes. Le cookie HTTPS `__Host-histae_account` porte `Secure`, `HttpOnly`,
`SameSite=Strict` et `Path=/`, sans attribut `Domain`. En HTTP de développement, le cookie
s’appelle `histae_account` et omet `Secure`. Les mutations exigent un en-tête `Origin` égal à
`WEB_ACCOUNT_ORIGIN`. Les réponses portent `Cache-Control: no-store` et `Referrer-Policy: no-referrer`.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/web/account/otp/send` | `{ user_id: UUIDv4, phone_number }` + clé d’idempotence UUIDv4 → `202 { challenge_id, expires_at, message }` générique ; Mise en file à la réponse. Le worker envoie le SMS uniquement pour un compte actif correspondant. |
| POST | `/api/web/account/otp/verify` | `{ challenge_id, phone_number, otp }` → `204` et cookie HttpOnly. |
| GET | `/api/web/account/session` | Cookie valide → `200 { user_id, onboarding_complete }`. |
| DELETE | `/api/web/account/session` | Déconnexion du navigateur et expiration du cookie → `204`. |
| DELETE | `/api/web/privacy/data` | `{ category: photo\|location\|sensitive_profile }` → `204` ; le compte et les autres catégories sont conservés. |
| POST | `/api/web/privacy/deletion-token` | Émet un jeton à usage unique lié au compte connecté → `201 { confirmation_token, expires_at }`. |
| DELETE | `/api/web/privacy/account` | `{ confirmation_token }` → `202 { request_id, status: in_progress }` et cookie expiré. |

Les envois web ont leurs propres quotas HTTP par IP et numéro. La vérification applique un quota IP et cinq tentatives par challenge web. Les codes web et mobiles ont des durées de vie indépendantes. Les plafonds d’appels Sweego par destinataire et globaux restent communs aux canaux.

L’identité cible vient uniquement de la session ; aucun `user_id` cible n’est accepté dans une
suppression. Les consentements requis pour l’onboarding et les droits Premium ne conditionnent pas
ces démarches. Le compte doit être actif et non banni pour le parcours automatique ; sinon l’assistance
publique reste accessible. Les mutations sont limitées par compte (`RATE_LIMIT_PHOTO`, espace `web-privacy`).
Pour `/api/web/privacy/*`, l'origine, la session et le débit précèdent la validation des champs
du JSON. Le parseur global vérifie d'abord le format, la syntaxe et la taille du corps. Une requête
avec des champs invalides ne contourne pas les gardes. Origine absente, dupliquée ou incorrecte : `403 invalid_web_request_origin` ; cookie
absent, ambigu, expiré ou compte inactif : `401 web_authentication_failed` ; budget épuisé :
`429 privacy_rate_limit_exceeded` avec `Retry-After`. Un corps invalide après ces contrôles reçoit
`400 invalid_request_body`. Un jeton de confirmation bien formé mais expiré ou lié à un autre compte
reçoit `401 invalid_or_expired_deletion_token`.
Pour les appels sans corps (jeton d'effacement, déconnexion), omettre `Content-Type`
ou envoyer `{}` avec `application/json`. Déclarer du JSON avec un corps vide donne `400`,
conformément au parseur HTTP commun.

`photo` réutilise le retrait de photo et son nettoyage S3 différé. `location` retire le consentement de
localisation et efface la présence ; `sensitive_profile` retire le consentement sensible et efface le sexe
et les préférences. Les historiques de choix sont conservés selon les règles de rétention existantes.
La fermeture du compte désactive le compte, invalide les sessions et programme l’effacement.
Le statut `202` confirme la prise en charge. Consulter le suivi de la demande pour connaître la fin
du nettoyage.

### Administration des achats natifs

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/store-billing` | Cookie admin ; `period` selon les périodes de revenus → `200 { enabled, sources, period, finance, recent, pending_notifications, dead_letters, finance_basis }`. |
| POST | `/api/admin/store-billing/finance` | Cookie superadmin récent + Origin, `{ provider, report_id, rows: [{ row_id, paid_at, currency, gross_cents, net_cents }] }` → `204`, import atomique et audité. |

Rapports normalisés, au plus 1 000 lignes, IDs stables 1–128 caractères alphanumériques/`_.:-`, dates avec fuseau non
futures, monnaie en majuscules, montants signés entiers bornés à 10¹² centièmes par ligne. Net inconnu : `null`.
Un rejeu identique est idempotent ; même clé avec d’autres valeurs → `409 finance_report_conflict`, rollback global.
Les rapports financiers des stores sont importés séparément par devise ; aucune estimation à partir des abonnés.

<a id="droits-effacement-et-surete"></a>

### Droits, effacement et sûreté

Onboarding incomplet accepté pour les jetons/effacement, demandes RGPD et export, mais pas pour les blocages/signalements.

Le push `data_request_replied` contient `request_id`. Un message d'équipe inclut `request_message_id`, et un export assisté disponible ajoute `request_event=export_ready`. Le téléphone relit les éléments authentifiés. Les données push se limitent aux identifiants de routage et au type d’événement.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/users/me/deletion-token` | Aucun corps → `201 { confirmation_token, expires_at }`. |
| DELETE | `/api/users/me` | `{ confirmation_token }` → `202 { request_id, status: "in_progress" }`. |
| POST | `/api/users/me/data-subject-requests` | `{ type, details? }` → `201` avec la demande. `rectification` exige une précision non vide. |
| GET | `/api/users/me/data-subject-requests` | `200 { requests: [...] }`. |
| GET | `/api/users/me/data-export` | `200 application/json` en pièce jointe avec l’export portable du demandeur. |
| GET | `/api/users/me/blocks` | `200 { blocks: [...], next_cursor? }`, toujours `photo: null`. [Pagination](mobile-transition.md) par `limit` et `cursor`. |
| POST | `/api/users/me/blocks/:userId` | UUID → `204`, clôt les matchs entre les comptes et empêche leur recréation. |
| DELETE | `/api/users/me/blocks/:userId` | UUID → `204`. |
| POST | `/api/reports` | `{ reported_user_id, match_id?, reason, description? }` → `201` avec le signalement. |

Les champs `details` (message utilisateur) et `response` (réponse visible par l’utilisateur) sont distincts des notes internes. Chaque champ accepte jusqu’à 1 000 caractères Unicode. Le détail et la réponse autorisent les retours à la ligne et sont nettoyés des espaces extérieurs. La clôture d’une rectification enregistre le traitement manuel et sa réponse.

**Effacement.** Demander le jeton dédié, puis le transmettre comme reçu (`uuid:secret`). Il remplace le précédent et expire après dix minutes par défaut (`ACCOUNT_DELETION_TOKEN_TTL`, 1–30 min). Exemple de réponse au DELETE :

```json
{
  "request_id": "11111111-1111-4111-8111-111111111111",
  "status": "in_progress"
}
```

Le `202` désactive immédiatement le compte ; fermer la session mobile. **Ne pas afficher que toutes les données ont déjà été supprimées.** Le nettoyage continue en arrière-plan malgré une panne externe. Jeton invalide/expiré : `401 invalid_or_expired_deletion_token`. Si la réponse est perdue après acceptation, le Bearer devient invalide : un retry n’est pas une route publique de suivi et ne rend pas forcément le même `202`. Voir [suivi et reprises](../operations/operations.md#outbox-et-reprises-operateur).

**Droits.** Types de nouvelle demande : `access | erasure | portability | rectification` ; une seule demande ouverte par type/utilisateur. L’export contient profil/réponses, messages et réponses des demandes de données (sans les notes admin), abonnement/factures liés, métadonnées des sessions sans secrets et uniquement les décisions de swipe sortantes. Il n’expose jamais les décisions entrantes d’autrui. Le JSON est préparé par pages dans un fichier temporaire privé, transmis comme flux puis supprimé. Toutes ses données PostgreSQL, swipes compris, partagent un instantané `REPEATABLE READ`. Limite 5/h/utilisateur : `429 data_export_rate_limit_exceeded` ; export au-delà de la borne configurée : `413 data_export_too_large` ; toutes les places de préparation occupées : `503 data_export_busy` avec `Retry-After` ; source indisponible avant envoi : `503 data_export_unavailable`. L’accès au fichier préparé est journalisé avant envoi. L’expiration de la préparation donne `503 data_export_unavailable`. Après envoi des en-têtes, une interruption rend le fichier incomplet sans changer le statut. Contrôler `Content-Length` et la validité du JSON avant utilisation.

Les exports autonomes et assistés conservent `profile.photo` (URL signée pendant 60 secondes ou `null`). Si le serveur active [la copie portable](../features/privacy-and-photo-security.md#exports) et si la photo du titulaire est prête, le champ racine facultatif `photo_webp_base64` contient son WebP en base64 standard. Les clients doivent accepter son absence.

**Signalements.** `reason = inappropriate_content | fake_profile | harassment | spam | other`. La description accepte jusqu’à 1 000 caractères Unicode et 2 000 octets UTF-8 après suppression des espaces extérieurs. `match_id` et la description peuvent être nuls. Auto-signalement interdit, cible existante et match éventuel reliant les deux comptes. Limite 5/h/utilisateur.

### Suivi des demandes

Les réponses de signalement sont visibles uniquement pour leur auteur. Le suivi expose `pending | closed`
et le texte de clôture. Les décisions internes et l’identifiant du compte signalé sont omis. Les échanges
RGPD sont conservés dans le fil de la demande. Un usager peut ajouter une précision tant que la demande
est ouverte. Les notes internes sont réservées aux routes administratives.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/users/me/reports` | `before?` → `{ reports, next_cursor }`. |
| GET | `/api/users/me/data-subject-requests/:id/messages` | `before?` → `{ details, requested_at, status, messages, next_cursor }`. |
| POST | `/api/users/me/data-subject-requests/:id/messages` | `{ message }` → `204` pour une demande ouverte. |
| GET | `/api/users/me/data-subject-requests/:id/assisted-export` | Autorisation active `{ id, expires_at }` ou `null`. |
| GET | `/api/users/me/assisted-exports/:id` | Téléchargement authentifié, réservé au titulaire. |
| POST | `/api/users/me/erasure-receipt` | Avant l’effacement → `{ code, expires_at }`. |
| POST | `/api/public/erasure-status` | `{ code }` → `{ status, completed_at }`. |
| GET | `/api/users/me/support-cases` | `before?` → `{ cases, next_cursor }`. |
| GET | `/api/users/me/support-cases/:id` | Dossier non expiré du titulaire avec les champs de la liste, ou `404 case_not_found`. |
| POST | `/api/users/me/support-cases` | `{ category, message }` → `201 { id }`. |
| POST | `/api/public/support-cases` | Même corps, sans session → `201 { id, code }`. Quota global de 250 créations par 24 h et file limitée à 1 000 tickets actifs. |
| POST | `/api/public/support-cases/status` | `{ code }` → demande et dernière réponse. |

Les textes libres du suivi et de l’assistance contiennent au plus 1 000 caractères Unicode. Les catégories de support
sont `login | billing | appeal | privacy | other`. Un dossier invité ne prouve aucune identité et
ne donne accès à aucun compte. Les codes sont transmis dans le corps des requêtes, conservés côté serveur
sous forme d’empreinte et limités en débit. Le push `support_case_updated` transmet `support_case_id` pour ouvrir le dossier du titulaire. Le code d’effacement expire après 90 jours et ne donne que
l’état `not_started | in_progress | completed`. Un nouveau code remplace le précédent. Les dossiers
d’assistance expirent après 180 jours. L’autorisation de téléchargement expire après 24 heures et
double la limite d’export configurée dans la limite de 1 Gio lorsque celle-ci est inférieure à 1 Gio.
L’export est généré au téléchargement et la limite de génération simultanée reste commune.

### Administration du suivi

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| PATCH | `/api/admin/reports/:id/decision` | Signalement ouvert + `{ status: "reviewed" \| "dismissed", response }` → `204`. |
| GET | `/api/admin/data-subject-requests/:id/messages` | **Récente**, `before?`, `reason` → même forme que la lecture utilisateur. Accès journalisé. |
| POST | `/api/admin/data-subject-requests/:id/messages` | **Récente**, `{ message }` → `204` et notification RGPD. |
| GET | `/api/admin/data-subject-requests/:id/assisted-export` | **Récente**, `reason` → autorisation active ou `null`. Lecture de l’autorisation journalisée. |
| POST | `/api/admin/data-subject-requests/:id/assisted-export` | **Récente**, autorise un dossier d’accès ou de portabilité pris en charge. |
| GET | `/api/admin/support-cases` | `before?` → `{ cases, next_cursor }`. Métadonnées sans le texte des tickets. |
| GET | `/api/admin/support-cases/:id` | **Récente**, `reason` → `200` avec le contenu et la réponse. Accès journalisé. |
| PATCH | `/api/admin/support-cases/:id` | **Récente**, `{ status: "in_progress" \| "closed", response }` → `204` et décision journalisée. |

Pour les lectures journalisées du suivi, `reason` contient 3 à 1 000 caractères après retrait des espaces. Le superadmin peut omettre ce paramètre. Pour un ticket invité, le journal identifie le ticket par son UUID.

<a id="administration"></a>

## Administration

<a id="entree-webauthn"></a>

### Entrée WebAuthn

Ces quatre routes d’entrée ne demandent pas de session existante. La preuve WebAuthn est vérifiée contre l’origine admin ; bootstrap exige en plus le secret d’enrôlement. Limite : 10 requêtes/5 min/IP par défaut. Aucun SSO ni fournisseur d’identité externe.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| POST | `/api/admin/auth/login/options` | Aucun corps → `200 { challenge_id, options }`. |
| POST | `/api/admin/auth/login/verify` | `{ challenge_id, credential }` → `200` avec session publique et cookie. |
| POST | `/api/admin/auth/bootstrap/options` | `{ bootstrap_token }` → `200 { challenge_id, options }`. |
| POST | `/api/admin/auth/bootstrap/verify` | `{ bootstrap_token, challenge_id, credential, name }` → `201` avec session et cookie. |

Avec les valeurs locales par défaut, servir le client WebAuthn à `http://localhost:5173`
et relayer `/api` vers l’API. Le RP ID est `localhost`. En production, utiliser l’origine HTTPS
exacte et un RP ID valide pour son domaine. Voir [Administration](../features/administration.md).

Transmettre les options à l’API WebAuthn du navigateur et renvoyer le credential sérialisé. Passkey découvrable et vérification utilisateur obligatoires. Challenge valable cinq minutes, à usage unique. La session publique expose `user_id, role, authenticated_at, expires_at`, jamais son secret. Bootstrap, créé hors bande, expire après quinze minutes par défaut. Procédure d’enrôlement : [Administration](../features/administration.md#enregistrer-la-premiere-passkey).

### Sessions et passkeys

Toutes les routes suivantes exigent la session admin. Expiration inactive de 30 minutes et absolue de huit heures par défaut.

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/auth/session` | Vérification passive sans renouvellement. |
| POST | `/api/admin/auth/session/activity` | Sans corps, même réponse 200. Renouvelle uniquement l’inactivité sur interaction humaine. [Contrat administratif](admin-permissions.md). |
| GET | `/api/admin/auth/monitoring` | **Superadmin** ; contrôle du proxy → `204` avec `X-Histae-Monitoring-User`. Exige `X-Forwarded-Method` et `X-Forwarded-Uri` sous `/monitoring/grafana/` ou `/monitoring/prometheus/`. Tout autre préfixe renvoie `400 invalid_monitoring_request`. Toute Origin fournie doit être exacte ; obligatoire pour une méthode transférée non sûre. |
| GET | `/api/admin/me` | `200 { user_id, role }`, alias métier ; préférer la route session. |
| POST | `/api/admin/auth/logout` | Aucun corps → `204`, expire aussi le cookie. |
| GET | `/api/admin/auth/credentials` | Passkeys actives, marqueur de la passkey courante, sans clé publique. |
| PATCH | `/api/admin/auth/credentials/:id` | **Récente** ; `{ name }` → `200`, renommage audité. |
| POST | `/api/admin/auth/credentials/options` | **Récente** ; `201`, options d’une passkey supplémentaire. |
| POST | `/api/admin/auth/credentials/verify` | **Récente** ; `{ challenge_id, credential, name }` → `201`. |
| DELETE | `/api/admin/auth/credentials/:id` | **Récente** ; UUID → `204`. |
| GET | `/api/admin/auth/sessions` | Sessions actives du compte avec passkey, dates et `current`, sans token/hash. |
| DELETE | `/api/admin/auth/sessions/:id` | **Récente** ; UUID → `204`, sauf session courante. |
| POST | `/api/admin/auth/sessions/revoke-others` | **Récente** ; `201 { revoked_sessions }`, garde la session courante. |
| GET | `/api/admin/auth/events` | `limit, cursor` → `200 { events, next_cursor }`, récents d’abord. |

Un nom de passkey normalisé contient 1–100 caractères, au plus 200 octets. Interdit de révoquer la passkey courante ou la dernière active ; révoquer une autre passkey invalide les sessions qui en dépendent. Pour fermer la session courante, utiliser logout, pas la révocation ciblée.

Erreurs : `invalid_admin_auth_request`, `invalid_or_expired_admin_bootstrap`, `invalid_or_expired_webauthn_challenge`, `webauthn_registration_failed`, `webauthn_authentication_failed`, `admin_session_invalid`, `admin_reauthentication_required`, `invalid_admin_request_origin`, `last_admin_credential`, `current_admin_credential`, `current_admin_session`, `admin_session_not_found`, `admin_credential_not_found`, `admin_auth_rate_limit_exceeded`.

### Édition et lecture des textes juridiques

Les clients lisent `GET /api/public/legal?slug=terms-of-use&language=fr`.
Ajouter `version=ed-…` pour figer l'édition. Le serveur renvoie uniquement
`slug`, `language`, `version`, `markdown` et le `sha256` hexadécimal des octets UTF-8.
Une édition absente renvoie 404. La liste de consentement reste disponible via
`GET /api/legal/documents` et conserve les identifiants historiques.

Pour le superadmin, `GET /api/admin/legal/documents` fournit `documents` pour les quatre
règles de consentement et `overview` pour les six fiches du [catalogue](../database/legal-catalog.md).

| Champ de la fiche | Interprétation |
| --- | --- |
| `slug`, `consent_type` | Identifiant du texte et, le cas échéant, type de consentement |
| `active_version`, `content_version` | Version active et édition de contenu servie. Elles peuvent différer pour un identifiant historique ou avant publication |
| `document_date`, `published_at` | Date documentaire et instant de publication. Conserver les valeurs inconnues |
| `verified` | L’édition active correspond à l’archive vérifiée. Aucune conclusion sur les accords individuels |
| `draft_status` | `none`, `saved`, `review` ou `stale`. Dans ce dernier cas, la base du brouillon a changé |
| `publishable_versions` | Éditions complètes disponibles pour une publication depuis les archives. Le serveur contrôle à nouveau le choix à l’écriture |

Le corps des brouillons est réservé à l’éditeur. Pour les listes paginées, voir les
[historiques par document](admin-permissions.md#historiques-des-documents-légaux).

Le superadmin ouvre `GET /api/admin/legal/content?slug=terms-of-use`. Chaque
`PATCH /api/admin/legal/content` exige une authentification récente et transmet
le même `slug`, `expected_version` (valeur de `active_version`) et `draft_revision`
(valeur de `draft.revision`, ou `null` en son absence). Les quatre actions sont
`save` et `review` avec `translations` (fr, en, es et it, 65 536 octets par langue),
`discard` pour abandonner le brouillon et `publish` avec `review_reference` et
`document_date` facultative. Une publication utilise exclusivement le brouillon
validé en base et crée les quatre traductions de façon atomique. Relire après
204 ou en cas de conflit 409. Voir la [procédure de publication](../database/legal-catalog.md#installation-vierge-et-publications-suivantes).

### Publication des documents légaux

`PATCH /api/admin/legal/documents` reprend le cookie administrateur, l’origine
autorisée et une authentification WebAuthn récente. Seul le superadmin publie.
Exemple fictif, à ne pas envoyer sur une pile réelle.

```json
{
  "consent_type": "terms_of_service_acceptance",
  "expected_version": "v1",
  "document_version": "ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876",
  "document_date": "2026-12-17",
  "review_reference": "DPO-2026-42"
}
```

Cette opération sélectionne une édition archivée existante encore inutilisée.
Les cinq champs sont requis. `consent_type` accepte les mêmes quatre valeurs que
les consentements. Les identifiants doivent être distincts et respecter
`^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$`. Passer `expected_version: null` uniquement
pour une première publication. La date commune aux traductions est une date
civile valide `YYYY-MM-DD` (années 0001 à 9999) ou `null` pour supprimer la date.
La référence de validation juridique `review_reference` est une chaîne de 1 à 128
caractères, sans caractères de contrôle ni espaces en début ou fin.
Elle ne figure jamais dans les réponses publiques ou mobiles.

| HTTP | Traitement |
|---|---|
| 204 | Corps vide. Relire le catalogue. |
| 400 | Vérifier les champs, le type, les deux identifiants et la date. |
| 401 | `admin_session_invalid` ou `admin_reauthentication_required`. Se réauthentifier. |
| 403 | Origine interdite ou rôle insuffisant. |
| 409 | `legal_document_version_conflict` si la version lue a changé. Relire avant de décider. |
| 409 | `legal_document_version_reused` si cet identifiant a déjà servi pour ce type. Relire `publishable_versions` et choisir une édition disponible. |

Reprendre `required_document_version` du GET administratif comme `expected_version`.
Après une perte de réponse, relire avant toute nouvelle tentative.
Voir la [procédure](../database/legal-catalog.md).

### Correction de la référence juridique

`PATCH /api/admin/legal/documents/review-reference` exige le même cookie, la même
origine et une authentification WebAuthn récente du superadmin. Lire d’abord
`GET /api/admin/legal/documents`. Exemple fictif pour un document déjà publié.

```json
{
  "consent_type": "terms_of_service_acceptance",
  "expected_version": "v1",
  "expected_review_reference": "DPO-2026-42",
  "review_reference": "DPO-2026-43"
}
```

Les quatre champs sont obligatoires. Si la référence actuelle est absente,
envoyer explicitement `null` pour `expected_review_reference`. La nouvelle
référence suit les mêmes règles que lors de la publication. Le serveur
refuse les champs supplémentaires et les corrections sans changement (400).
Un document non publié ou une version périmée donne `409 legal_document_version_conflict`.
Une référence périmée donne `409 legal_review_reference_conflict`. Relire avant
toute nouvelle tentative. Les règles 401 et 403 sont les mêmes que pour la publication.

Le succès renvoie 204, sans corps. Seule la référence courante change et la
correction est journalisée. La publication originale, les dates, les versions
et les consentements restent intacts.

### Comptes, signalements et droits

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/users` | `status, role, search, limit, cursor` (offset déprécié) → `200 { users, next_cursor }`. |
| GET | `/api/admin/user-names` | `ids` : 1 à 100 UUID séparés par des virgules → `200 { users: [{ user_id, firstname }] }`. Comptes actifs uniquement. |
| GET | `/api/admin/legal/content` | Superadmin. Paramètre `slug`. Textes, édition active, brouillon et historique des textes. |
| PATCH | `/api/admin/legal/content` | Superadmin récent. `slug`, `expected_version`, `draft_revision` et `action`. Fournir les quatre `translations` pour `save` ou `review`, la référence `review_reference` et la date facultative `document_date` pour `publish`. `discard` supprime le brouillon. 204 ou 409 si la révision a changé ou si le texte a déjà été publié. |
| GET | `/api/admin/legal/documents` | Superadmin. Le champ `overview` décrit les six fiches (versions, dates, empreinte vérifiée, état du brouillon et éditions publiables). Le champ `documents` conserve les quatre documents du catalogue public avec `review_reference` (chaîne ou null) et `require_explicit` (booléen). Avant publication, version, date et référence sont nulles. |
| PATCH | `/api/admin/legal/documents` | Superadmin, WebAuthn récent. Corps décrit dans [Publication des documents légaux](#publication-des-documents-légaux). Succès 204. |
| GET | `/api/admin/legal/documents/history` | Superadmin. Historique par `slug` et `section`, paginé avec `limit` et `cursor`. [Sections](admin-permissions.md). |
| GET | `/api/admin/legal/documents/publications` | Superadmin, historique paginé des publications. [Pagination](admin-permissions.md). |
| GET | `/api/admin/legal/documents/review-references` | Superadmin, historique paginé des corrections internes. [Pagination](admin-permissions.md). |
| PATCH | `/api/admin/legal/documents/explicit-mode` | Superadmin récent, changement motivé et audité → 204. [Contrat](admin-permissions.md). |
| PATCH | `/api/admin/legal/documents/review-reference` | Superadmin, WebAuthn récent. [Corriger la référence interne](#correction-de-la-référence-juridique) sans republier. 204. |
| GET | `/api/admin/users/:id` | UUID + query `reason?` → détail administratif audité. |
| PATCH | `/api/admin/users/:id/status` | `{ is_banned, reason? }` → bannissement/débannissement. Motif requis pour bannir par un admin. |
| PATCH | `/api/admin/users/:id/profile-identity` | **Récente** ; `{ firstname, birthdate: "YYYY-MM-DD", sex: "male" \| "female" \| "other" \| null, reason }` → `200 { message: "profile identity corrected" }`. Les champs ainsi que `expected_identity_revision` (UUID `identity_revision` de la fiche du compte) sont obligatoires, même `sex: null`. Une révision obsolète donne `409 profile_identity_conflict`. Correction atomique et auditée ; majorité et consentement sensible courant contrôlés. |
| PATCH | `/api/admin/users/:id/role` | Superadmin uniquement : `{ role: "admin" \| "user", reason? }` → promotion ou retrait des droits admin. |
| PATCH | `/api/admin/users/:id/complimentary-premium` | Superadmin uniquement : `{ enabled: boolean, reason? }` → `200 { message }` ; active ou retire un Premium offert sans expiration. Idempotent et audité. |
| GET | `/api/matches/:userId` | UUID utilisateur + `reason?, limit, cursor` (offset déprécié) → `200 { matches, next_cursor }`. **Route admin malgré son chemin.** |
| GET | `/api/admin/matches/:id/messages` | UUID match + `reason?, limit, cursor` (offset déprécié) → conversation auditée uniquement si un signalement conservé référence ce match et ses deux participants (tous statuts de signalement). Sans signalement dans cette conversation, `404`, pour admin comme superadmin ; aucun message ni journal de consultation n’est produit. |
| GET | `/api/admin/reports` | `status?, limit, cursor` (offset déprécié) → `200 { reports, next_cursor }`. |
| PATCH | `/api/admin/reports/:id` | `{ status }` → `200 { message: "report updated" }` ; `404 report_not_found`. |
| GET | `/api/admin/data-subject-requests` | `status?, limit, cursor` (offset déprécié) → `200 { requests, next_cursor }`, avec progression `erasure` éventuelle. |
| PATCH | `/api/admin/data-subject-requests/:id` | **Récente** ; `{ status, notes?, response? }` → transition contrôlée et auditée. Pour clôturer/refuser une rectification, `response` est obligatoire ; les catégories retirées sont en lecture seule. |
| GET | `/api/admin/data-access-logs` | `user_id, limit, cursor` (offset déprécié) → `200 { logs, next_cursor }`. |

La liste administrative `/api/matches/:userId` ajoute `can_view_messages` à chaque match. Ce champ administratif est indicatif. Chaque lecture de messages revérifie l’autorisation. Un signalement de profil (`match_id` absent) ou lié à une autre conversation ne donne aucun droit de lecture.

Recherche utilisateurs : prénom ou UUID exact ; `status = active | banned`, `role = user | admin | superadmin`. La liste ne signe aucune photo (`photo: null`). Le détail expose compte, profil, préférences, traits, consentements et fraîcheur de présence ; jamais téléphone, empreinte ou coordonnées précises. Il expose aussi `complimentary_premium` (offre Histae enregistrée) et `is_review_account` (compte de revue automatique), deux booléens en lecture seule sur le détail. `continuation_quota` expose les compteurs et réservations du compte ciblé. Les motifs fournis mesurent 3–1 000 caractères ; une conversation est auditée pour les deux participants.

L’offre Histae est indépendante du rôle et du marqueur de revue. Une attribution ne crée ni achat,
facture ni revenu, n’annule aucun abonnement fournisseur et utilise la projection commune des droits.
Le retrait ne supprime que cette offre : un abonnement payant actif continue de donner Premium.
Un compte banni ne peut pas recevoir une offre mais peut se la voir retirer. Un compte supprimé
renvoie `404 account_not_found`. Un administrateur ordinaire, un acteur n’étant plus superadmin
en base ou une modification de l’offre automatique d’un compte de revue renvoie `403 admin_action_forbidden`.
Le motif est facultatif pour le superadmin ; l’API fournit un motif d’audit par défaut.
Seuls les changements d’état créent les événements `admin_grant_premium` / `admin_revoke_premium`.

Un bannissement invalide les sessions mobiles. Un admin n’agit que sur un rôle utilisateur ; un superadmin ne peut agir ni sur lui-même ni sur un autre superadmin. Statuts de signalement : `pending | reviewed | dismissed`.

Le rôle `superadmin` ne peut pas être attribué par l’API et un index PostgreSQL limite la base à un seul superadmin. Le retrait du rôle admin révoque les sessions, passkeys et jetons d’enrôlement administrateur ; le compte utilisateur reste actif. La première passkey d’un nouvel admin nécessite ensuite un jeton émis par `admin-bootstrap`.

Pour une demande RGPD, la mutation accepte `in_progress | completed | rejected`. Sur un effacement en cours, demander `completed` **programme** le workflow et répond `200 { "message": "account erasure scheduled" }` ; la demande reste `in_progress` jusqu’à réussite réelle. Le rejeu ne duplique pas le travail. Rejet d’un effacement commencé : `409 invalid_data_request_transition`. Autres transitions : `200 { "message": "data subject request updated" }`.

`erasure` peut être nul ; sinon il expose `step, updated_at, event_id, status, attempts, last_error_code`. Les étapes sont `photos | swipes | postgres | completed`. Après purge d’un événement résolu, `event_id/status` peuvent être nuls. Aucun payload, identifiant de paiement, clé objet ou URL.

<a id="catalogue-et-moderation"></a>

### Catalogue et modération

Les traits et questions admin ajoutent une carte `translations` (`fr`, `en`, `es`, `it`).
POST/PATCH acceptent ses traductions facultatives ; clé absente = conservation, `null` = suppression,
français non supprimable. `name` / `prompt` reste la source française. Voir [les règles de traduction](internationalization.md#traductions-du-catalogue).

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/traits` | `200 { traits: [...] }`, lecture du catalogue avec session administrateur. |
| POST | `/api/admin/traits` | `{ name }` → `201 { id, name }`. |
| PATCH | `/api/admin/traits/:id` | `{ name }` → `200 { message: "trait updated" }`. |
| DELETE | `/api/admin/traits/:id` | UUID → `204`, suppression définitive. |
| GET | `/api/admin/profile-questions` | `200 { questions: [...] }`, avec dates et `answer_count`. |
| POST | `/api/admin/profile-questions` | `{ prompt, category, display_order? }` → `201` avec la question. |
| PATCH | `/api/admin/profile-questions/:id` | Au moins un de ces trois champs → `200` avec la question. |
| DELETE | `/api/admin/profile-questions/:id` | UUID → `204`, supprime aussi toutes ses réponses. |
| GET | `/api/admin/content-moderation` | `status?, content_type?, limit, cursor` (offset déprécié) → `200 { cases, next_cursor }`. |
| GET | `/api/admin/content-moderation/:id` | UUID + query `reason?` → contenu audité. |
| PATCH | `/api/admin/content-moderation/:id` | `{ version, decision, reason? }` → `200 { message: "content moderation decision recorded" }`. |

Traits : nom non vide, au plus 100 octets ; doublon `409 trait_already_exists`. Questions : libellés et traductions de 3 à 1 000 caractères Unicode, catégories `daily_life | personality | interests | relationships | conversation`, ordre par défaut 100 ; doublon de libellé insensible à la casse : `409 profile_question_already_exists`. Modifier le libellé affecte aussi les réponses existantes. **Avant suppression, afficher `answer_count` et demander confirmation explicite** : les réponses ne sont pas conservées.

**Revoir un contenu.** Filtrer par `status = pending | approved | rejected` et `content_type = photo | bio | profile_answer`. La liste expose identifiants, utilisateur/prénom, statut/motifs, versions de politique et de revue, signaux/contrôles photo et dates ; pas le texte, la question, la clé objet, l’URL ou l’image. Ouvrir le détail fournit `content, question, photo` selon le type ; toute consultation est auditée avant signature photo.

La décision est `approved | rejected`, avec la `version` lue au préalable. Aucune liste de contrôles photo n’est requise. Un rejet retire la photo et programme sa suppression. En cas de `409 moderation_case_stale`, recharger plutôt que réappliquer aveuglément. Autres erreurs : `400 invalid_moderation_case_id`, `400 invalid_moderation_request`, `404 moderation_case_not_found`, `409 moderation_review_not_allowed`.

### Exploitation et reprises

| Méthode | Route | Entrée → résultat |
| --- | --- | --- |
| GET | `/api/admin/metrics` | `revenue_period?` → synthèse métier et `operations`. |
| GET | `/api/admin/revenue` | `revenue_period?` → estimation de chiffre d’affaires. |
| GET | `/api/admin/photo-reconciliation` | `status?, limit, cursor` (offset déprécié) → traitements photo à réconcilier. |
| POST | `/api/admin/photo-reconciliation/:id/retry` | UUID photo + `{ reason? }` → `202`. |
| GET | `/api/admin/outbox/dead-letters` | `limit, cursor` → `200 { events, next_cursor }`. |
| POST | `/api/admin/outbox/:id/retry` | **Récente** ; `{ reason? }` → `202`, relance auditée. |
| POST | `/api/admin/outbox/:id/discard` | **Récente** ; `{ reason? }` → `204`, abandon audité lorsque permis. |

`revenue_period = last_7_days | last_30_days | month_to_date | previous_month | year_to_date | all_time`, défaut `month_to_date`. Les bornes calendaires utilisent `Europe/Paris`, début inclus et fin exclue.

`GET /api/admin/metrics` expose `subscriptions: [{ plan, users }]` par niveau de droits et
`subscription_offers: [{ offer, users }]` avec quatre compteurs, toujours présents :
`free`, `premium_monthly`, `premium_annual`, `premium_unspecified`. Ce dernier regroupe les
accès Premium sans périodicité enregistrée ; il ne représente pas une quatrième offre vendue.
La ventilation suit les droits effectifs : achats natifs encore valables et accès internes non expirés.
Les cadeaux et accès de revue sans périodicité sont `premium_unspecified`. Les compteurs représentent
les accès actuels, indépendamment de `revenue_period`.

`revenue` expose `period, period_start, period_end, premium_subscriptions, financial_rows,
gross_revenue_cents, currency, excluded_currency_rows, basis`. La base `store_financial_reports`
somme les montants bruts des lignes importées depuis les rapports Apple/Google, selon leur date et
la devise du catalogue. Les autres devises ne sont pas additionnées ; leur nombre de lignes est
`excluded_currency_rows`. `premium_subscriptions` compte les abonnements natifs actifs à la fin de
la période. Sans rapport importé, le montant est nul : aucun prix catalogue ni nombre d’abonnés ne
sert à inventer un revenu. Ce montant brut ne constitue pas un bénéfice ou un versement bancaire.
Voir [Abonnements et revenus](../features/store-billing.md#rapports-financiers).

`operations` expose latences/compteurs HTTP et `401/403/429/5xx`, mémoire/uptime du processus Rust, résultats des dépendances, pool, outbox et maintenances. Les mesures du processus repartent à zéro au redémarrage ; les états outbox/maintenance sont persistants. Chaque maintenance fournit notamment `processed_count, batch_count, duration_ms, work_remaining` ; ce dernier signale qu’une passe a consommé son budget borné et doit être reprise. `operations.outbox.notification_push` détaille `pending, processing, completed, dead_letter, discarded, oldest_pending_at` ; `completed` signifie tâche acquittée encore conservée, pas réception par un terminal ni validation d’un paiement. Voir [Exploitation](../operations/operations.md) et [bornes de configuration](../development/configuration.md#groupes-de-variables).

L’export Prometheus n’est pas une route de ce contrat : lorsqu’il est activé, il écoute sur un serveur privé
distinct, authentifié par bearer token. Voir [supervision et runbooks](../operations/observability.md).

`operations.sms_delivery` expose `states` (`pending, accepted, sent, failed, unknown`), `awaiting_callback`,
`oldest_unresolved_age_seconds`, `average_acceptance_ms`, `average_sent_callback_ms`, `average_failure_ms`,
`webhook_enabled`, `handset_delivery: "not_confirmed"`, `retention: "otp_expiry"` et `callbacks`
(`applied, ignored, conflict, invalid_signature, invalid_event, unavailable, disabled`). Les états et délais
portent sur les OTP non expirés, pas sur un historique complet ; les compteurs de callbacks sont locaux au processus.

Maintenance des photos (routes `photo-reconciliation`) : filtre `all | stale_processing | deleting | dead_letter`
(défaut `all`). La liste contient les envois `pending`/`processing` incomplets depuis au moins trente minutes
et les photos `deleting` ; les photos `ready` sont uniquement comptées dans les métriques. UUID photo/utilisateur,
métadonnées techniques, diagnostics et état outbox uniquement ; aucune image ni clé objet.

`POST /api/admin/photo-reconciliation/:id/retry` place la photo en `deleting` et programme/reprogramme
`photo.delete`. Il supprime l’éventuel fichier d’un envoi abandonné ou reprend une suppression ; il ne
relance pas la conversion synchrone. Pour un envoi abandonné, la photo actuelle du profil est conservée
et l’utilisateur doit renvoyer sa photo depuis le client mobile. L’action est auditée avec le motif de l’admin ou
le motif automatique du superadmin. Une photo prête ou un traitement récent refuse la relance :
`409 photo_reconciliation_not_allowed` ; worker actif : `409 photo_reconciliation_in_progress` ;
photo absente : `404 photo_not_found`.

Les diagnostics sont `stale_processing`, `deletion_queued`, `deletion_processing`, `deletion_retry_scheduled`,
`deletion_dead_letter`, `deletion_event_missing`, `deletion_event_completed` et `deletion_event_discarded`.
La maintenance peut supprimer un objet même en l’absence de tâche outbox active. Vérifier l’état
de la photo et le diagnostic avant de programmer une reprise.

Les dead letters exposent type, tentatives et code normalisé, jamais payload/agrégat/clé objet. Une décision devenue obsolète renvoie `409 outbox_event_not_dead_letter`. L’abandon de `account.erase` et des événements `billing.*` est toujours interdit ; celui de `photo.delete` est interdit tant que sa trace existe : `409 outbox_discard_not_allowed`. `notification.push` peut être abandonné sans effacer la notification. Un `202` de reprise ne garantit pas que la dépendance sera disponible lors du prochain essai.

<a id="entretien-du-contrat"></a>

## Validation du contrat

`cargo test --locked --test route_inventory` compare les couples méthode–chemin déclarés dans
Axum à ceux des tableaux, de la matrice de vérification et des collections Postman.
Le [test sur PostgreSQL isolé](../../tests/README.md#postgresql-isolé) appelle le routeur assemblé. Les réponses automatiques à HEAD et aux
preflights CORS sont hors inventaire. Les suites HTTP et PostgreSQL testent les corps, statuts,
autorisations et règles de rejeu. Voir [Tests](../../tests/README.md).
