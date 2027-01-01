# Autorisations et intégration de l’interface d’administration

Chaque ligne indique le rôle minimum. Le superadmin conserve les droits admin. « Récente » impose en plus une authentification WebAuthn récente. Les quatre cérémonies initiales ont leurs propres contrôles de challenge, de preuve ou de jeton. Le [contrat HTTP](http-contract.md) décrit les motifs, paramètres et erreurs par opération.

Les mutations sous session exigent un seul `Origin` conforme. Envoyer un seul en-tête `Cookie`
avec une seule occurrence du cookie de session. Pour la supervision, le proxy doit fournir
une seule valeur de `X-Forwarded-Method` et de `X-Forwarded-Uri`. Toute origine transmise
doit être unique et conforme.

Le contrôle de supervision autorise uniquement les chemins sous `/monitoring/grafana/`
et `/monitoring/prometheus/` pour un superadmin.

| Méthode | Route | Accès | Récente |
|---|---|---|---|
| POST | `/api/admin/auth/bootstrap/options` | Cérémonie | Non |
| POST | `/api/admin/auth/bootstrap/verify` | Cérémonie | Non |
| GET | `/api/admin/auth/credentials` | Admin | Non |
| DELETE | `/api/admin/auth/credentials/:id` | Admin | Oui |
| PATCH | `/api/admin/auth/credentials/:id` | Admin | Oui |
| POST | `/api/admin/auth/credentials/options` | Admin | Oui |
| POST | `/api/admin/auth/credentials/verify` | Admin | Oui |
| GET | `/api/admin/auth/events` | Admin | Non |
| POST | `/api/admin/auth/login/options` | Cérémonie | Non |
| POST | `/api/admin/auth/login/verify` | Cérémonie | Non |
| POST | `/api/admin/auth/logout` | Admin | Non |
| GET | `/api/admin/auth/monitoring` | Superadmin | Non |
| GET | `/api/admin/auth/session` | Admin | Non |
| POST | `/api/admin/auth/session/activity` | Admin | Non |
| GET | `/api/admin/auth/sessions` | Admin | Non |
| DELETE | `/api/admin/auth/sessions/:id` | Admin | Oui |
| POST | `/api/admin/auth/sessions/revoke-others` | Admin | Oui |
| GET | `/api/admin/content-moderation` | Admin | Non |
| GET | `/api/admin/content-moderation/:id` | Admin | Non |
| PATCH | `/api/admin/content-moderation/:id` | Admin | Non |
| GET | `/api/admin/data-access-logs` | Admin | Non |
| GET | `/api/admin/data-subject-requests` | Admin | Non |
| PATCH | `/api/admin/data-subject-requests/:id` | Admin | Oui |
| GET | `/api/admin/data-subject-requests/:id/assisted-export` | Admin | Oui |
| POST | `/api/admin/data-subject-requests/:id/assisted-export` | Admin | Oui |
| GET | `/api/admin/data-subject-requests/:id/messages` | Admin | Oui |
| POST | `/api/admin/data-subject-requests/:id/messages` | Admin | Oui |
| GET | `/api/admin/legal/content` | Superadmin | Non |
| PATCH | `/api/admin/legal/content` | Superadmin | Oui |
| GET | `/api/admin/legal/documents` | Superadmin | Non |
| PATCH | `/api/admin/legal/documents` | Superadmin | Oui |
| PATCH | `/api/admin/legal/documents/explicit-mode` | Superadmin | Oui |
| GET | `/api/admin/legal/documents/history` | Superadmin | Non |
| GET | `/api/admin/legal/documents/publications` | Superadmin | Non |
| PATCH | `/api/admin/legal/documents/review-reference` | Superadmin | Oui |
| GET | `/api/admin/legal/documents/review-references` | Superadmin | Non |
| GET | `/api/admin/matches/:id/messages` | Admin | Non |
| GET | `/api/admin/me` | Admin | Non |
| GET | `/api/admin/metrics` | Admin | Non |
| POST | `/api/admin/outbox/:id/discard` | Admin | Oui |
| POST | `/api/admin/outbox/:id/retry` | Admin | Oui |
| GET | `/api/admin/outbox/dead-letters` | Admin | Non |
| GET | `/api/admin/photo-reconciliation` | Admin | Non |
| POST | `/api/admin/photo-reconciliation/:id/retry` | Admin | Non |
| GET | `/api/admin/profile-questions` | Admin | Non |
| POST | `/api/admin/profile-questions` | Admin | Non |
| DELETE | `/api/admin/profile-questions/:id` | Admin | Non |
| PATCH | `/api/admin/profile-questions/:id` | Admin | Non |
| GET | `/api/admin/reports` | Admin | Non |
| PATCH | `/api/admin/reports/:id` | Admin | Non |
| PATCH | `/api/admin/reports/:id/decision` | Admin | Non |
| GET | `/api/admin/revenue` | Admin | Non |
| GET | `/api/admin/sms-safety` | Admin | Non |
| PATCH | `/api/admin/sms-safety` | Superadmin | Oui |
| GET | `/api/admin/sms-safety/phone-blocklist` | Admin | Non |
| PATCH | `/api/admin/sms-safety/phone-blocklist` | Admin | Oui |
| POST | `/api/admin/sms-safety/phone-blocklist/lookup` | Admin | Non |
| GET | `/api/admin/store-billing` | Admin | Non |
| POST | `/api/admin/store-billing/finance` | Superadmin | Oui |
| GET | `/api/admin/support-cases` | Admin | Non |
| GET | `/api/admin/support-cases/:id` | Admin | Oui |
| PATCH | `/api/admin/support-cases/:id` | Admin | Oui |
| GET | `/api/admin/traits` | Admin | Non |
| POST | `/api/admin/traits` | Admin | Non |
| DELETE | `/api/admin/traits/:id` | Admin | Non |
| PATCH | `/api/admin/traits/:id` | Admin | Non |
| GET | `/api/admin/user-names` | Admin | Non |
| GET | `/api/admin/users` | Admin | Non |
| GET | `/api/admin/users/:id` | Admin | Non |
| PATCH | `/api/admin/users/:id/complimentary-premium` | Superadmin | Non |
| PATCH | `/api/admin/users/:id/profile-identity` | Admin | Oui |
| PATCH | `/api/admin/users/:id/role` | Superadmin | Non |
| PATCH | `/api/admin/users/:id/status` | Admin | Non |
| GET | `/api/matches/:userId` | Admin | Non |

## Restrictions et transactions

- Un admin peut bannir ou corriger l’identité d’un utilisateur ordinaire. Nul ne peut se bannir ou bannir le superadmin. Le superadmin peut aussi bannir un admin. Un sexe non nul exige un consentement sensible courant.
- Seul le superadmin gère les promotions et rétrogradations entre utilisateur et admin. Pas de modification de son propre rôle, de promotion d’un compte banni ni d’attribution du rôle superadmin. Le compte de revue est exclu des cadeaux Premium et un compte banni ne peut recevoir de cadeau.
- Les passkeys et sessions gérées sont celles de l’acteur. On ne révoque ni la passkey courante ni la dernière active. Utiliser logout pour la session courante. Une nouvelle passkey exige la même session du début à la fin.
- L’accès aux messages reste limité aux conversations signalées autorisées, même pour le superadmin. Conserver les motifs exigés par le contrat, notamment pour l’identité et le mode de consentement.
- La garde HTTP lie à la requête le compte, le rôle, la session, la passkey et le délai éventuel. Les mutations via `Database::transaction` les revérifient sous verrou avant validation. Les transactions manuelles doivent appeler la même garde avant commit. Ne jamais détacher la mutation dans une autre tâche Tokio qui perdrait le contexte. Les cérémonies publiques et la fermeture de sa propre session ont un traitement spécifique.

## Session de l’interface d’administration

Utiliser le cookie HttpOnly avec `credentials: include` et l’origine exacte autorisée pour les mutations. Aucun JWT mobile. `GET /api/admin/auth/session` répond 200 avec `user_id`, `role`, `authenticated_at`, `expires_at`. La consultation et les requêtes de fond, supervision comprise, ne déplacent ni `last_seen_at` ni `idle_expires_at`.

Envoyer `POST /api/admin/auth/session/activity` sans corps sur interaction humaine dans un onglet visible. Regrouper les interactions rapprochées, par exemple un appel au plus par minute tant que l’utilisateur agit. Ne pas déclencher cet appel sur un minuteur seul. Même réponse que le GET. Seule l’échéance inactive avance, dans la limite absolue. La date WebAuthn ne change pas. Par défaut, inactivité de 30 minutes et durée absolue de 8 heures.

Associer chaque requête à la génération locale de la session. Ignorer les réponses d’une génération antérieure après reconnexion, y compris les 401. Un 401 ne supprime pas le cookie. Pour `admin_reauthentication_required`, demander une nouvelle preuve, pour `admin_session_invalid`, revenir à la connexion. Un 403 refuse l’action. Attendre la fin du logout explicite avant une nouvelle connexion car son succès expire le cookie.

## Catalogue et mode de consentement

`GET /api/admin/legal/documents` renvoie les quatre règles de consentement dans `documents` et
les six fiches dans `overview`. Associer les règles aux fiches par `consent_type`, jamais par position.
Les politiques informatives ont un type nul. Elles permettent la lecture, l’édition et l’historique
des textes. Les commandes de correction de référence, de mode strict et de sélection d’archive
concernent uniquement les quatre règles.

Le champ `require_explicit` indique la règle appliquée à chaque document de consentement. Une première publication est stricte. Pour basculer une édition existante, relire la version et le mode, puis envoyer `PATCH /api/admin/legal/documents/explicit-mode` avec une justification réelle de 3 à 1 000 caractères sans caractère de contrôle.

```json
{
  "consent_type": "terms_of_service_acceptance",
  "expected_version": "v1",
  "expected_require_explicit": false,
  "require_explicit": true,
  "reason": "Compatibilité des versions mobiles vérifiée"
}
```

La désactivation exige une confirmation distincte dans l’interface et `confirm_disable: true` avec un passage de true à false. Pour l’activation, omettre cette clé ou envoyer false. Une absence de changement ou une confirmation incohérente donne 400. Sur 409 `legal_document_version_conflict` ou `legal_explicit_mode_conflict`, relire et faire reconfirmer. Sur 204, rafraîchir le catalogue. Le journal privé conserve acteur, date, motif, version et modes. Aucune republication ni conversion de preuve.

<a id="historiques-juridiques-pour-dash-04"></a>

## Historiques des documents légaux

Utiliser la lecture par fiche pour le client administratif. Les deux autres lectures restent disponibles pour
les listes transversales. Les [champs de la synthèse](http-contract.md#édition-et-lecture-des-textes-juridiques)
décrivent la situation courante.

Les trois lectures sont réservées au superadmin, sans authentification récente supplémentaire. Paramètres facultatifs `limit` de 1 à 100 (20 par défaut) et `cursor`. La réponse 200 contient `items` et `next_cursor`. Transmettre la valeur opaque de `next_cursor` encodée dans la requête suivante, arrêter à null. Sur 400 `invalid_history_page`, reprendre sans curseur. Les références restent internes.

- `GET /api/admin/legal/documents/history?slug=terms-of-use&section=editions` filtre le document avant pagination. Utiliser `editions` pour les archives des six documents. Pour les quatre documents de consentement, `publications`, `references` et `modes` donnent respectivement les publications, les corrections de référence et les changements de mode strict (ancien et nouveau mode, motif, date et auteur). Conserver le même document et la même section pour chaque curseur.
- `GET /api/admin/legal/documents/publications` renvoie les publications effectives, par date décroissante puis type et version décroissants. Chaque ligne contient `consent_type`, `document_version`, `previous_version`, `document_date`, `review_reference`, `published_by`, `published_at`. Les réservations sans date de publication sont exclues. La référence est celle de la publication initiale.
- `GET /api/admin/legal/documents/review-references` renvoie les corrections par UUIDv7 décroissant. Chaque ligne contient `id`, `consent_type`, `document_version`, `previous_reference`, `review_reference`, `changed_by`, `changed_at`.

Les identifiants d’acteur peuvent être nuls après suppression du compte. Prévoir aussi des valeurs nulles pour la version précédente, la date documentaire, la référence historique importée et l’ancienne référence. Les dates documentaires sont au format YYYY-MM-DD et les horodatages incluent le fuseau.
