# Vérification des 170 routes assemblées

Chaque ligne fixe un résultat attendu sur l’API de test sans session. Les chemins et méthodes
suivent le [contrat HTTP](http-contract.md). Les rôles indiqués viennent de la
[matrice administrative](admin-permissions.md). Ces contrôles complètent les parcours
authentifiés des suites de domaine.

Le [lanceur PostgreSQL](../../tests/README.md#postgresql-isolé) prépare une base jetable.
Les paramètres de chemin sont des UUID fictifs. L’origine web ou admin est valide.
La lecture publique du texte utilise les conditions en français. Le catalogue des boutiques
utilise `provider=app_store` avec la boutique désactivée. Les mutations publiques
qui attendent un objet reçoivent `{}`. Les fournisseurs sont désactivés et la sonde S3 est
simulée sur loopback. La déconnexion web efface le cookie même sans session.

| Méthode | Route | Accès ou contexte | HTTP | Code d’erreur |
| --- | --- | --- | --- | --- |
| POST | `/api/admin/auth/bootstrap/options` | Cérémonie | 400 | invalid_admin_auth_request |
| POST | `/api/admin/auth/bootstrap/verify` | Cérémonie | 400 | invalid_admin_auth_request |
| GET | `/api/admin/auth/credentials` | Admin | 401 | admin_session_invalid |
| DELETE | `/api/admin/auth/credentials/:id` | Admin (récente) | 401 | admin_session_invalid |
| PATCH | `/api/admin/auth/credentials/:id` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/auth/credentials/options` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/auth/credentials/verify` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/auth/events` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/auth/login/options` | Cérémonie | 200 | — |
| POST | `/api/admin/auth/login/verify` | Cérémonie | 400 | invalid_admin_auth_request |
| POST | `/api/admin/auth/logout` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/auth/monitoring` | Superadmin | 401 | admin_session_invalid |
| GET | `/api/admin/auth/session` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/auth/session/activity` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/auth/sessions` | Admin | 401 | admin_session_invalid |
| DELETE | `/api/admin/auth/sessions/:id` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/auth/sessions/revoke-others` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/content-moderation` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/content-moderation/:id` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/content-moderation/:id` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/data-access-logs` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/data-subject-requests` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/data-subject-requests/:id` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/data-subject-requests/:id/assisted-export` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/data-subject-requests/:id/assisted-export` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/data-subject-requests/:id/messages` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/data-subject-requests/:id/messages` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/legal/content` | Superadmin | 401 | admin_session_invalid |
| PATCH | `/api/admin/legal/content` | Superadmin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/legal/documents` | Superadmin | 401 | admin_session_invalid |
| PATCH | `/api/admin/legal/documents` | Superadmin (récente) | 401 | admin_session_invalid |
| PATCH | `/api/admin/legal/documents/explicit-mode` | Superadmin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/legal/documents/history` | Superadmin | 401 | admin_session_invalid |
| GET | `/api/admin/legal/documents/publications` | Superadmin | 401 | admin_session_invalid |
| PATCH | `/api/admin/legal/documents/review-reference` | Superadmin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/legal/documents/review-references` | Superadmin | 401 | admin_session_invalid |
| GET | `/api/admin/matches/:id/messages` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/me` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/metrics` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/outbox/:id/discard` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/outbox/:id/retry` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/outbox/dead-letters` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/photo-reconciliation` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/photo-reconciliation/:id/retry` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/profile-questions` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/profile-questions` | Admin | 401 | admin_session_invalid |
| DELETE | `/api/admin/profile-questions/:id` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/profile-questions/:id` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/reports` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/reports/:id` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/reports/:id/decision` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/revenue` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/sms-safety` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/sms-safety` | Superadmin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/sms-safety/phone-blocklist` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/sms-safety/phone-blocklist` | Admin (récente) | 401 | admin_session_invalid |
| POST | `/api/admin/sms-safety/phone-blocklist/lookup` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/store-billing` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/store-billing/finance` | Superadmin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/support-cases` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/support-cases/:id` | Admin (récente) | 401 | admin_session_invalid |
| PATCH | `/api/admin/support-cases/:id` | Admin (récente) | 401 | admin_session_invalid |
| GET | `/api/admin/traits` | Admin | 401 | admin_session_invalid |
| POST | `/api/admin/traits` | Admin | 401 | admin_session_invalid |
| DELETE | `/api/admin/traits/:id` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/traits/:id` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/user-names` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/users` | Admin | 401 | admin_session_invalid |
| GET | `/api/admin/users/:id` | Admin | 401 | admin_session_invalid |
| PATCH | `/api/admin/users/:id/complimentary-premium` | Superadmin | 401 | admin_session_invalid |
| PATCH | `/api/admin/users/:id/profile-identity` | Admin (récente) | 401 | admin_session_invalid |
| PATCH | `/api/admin/users/:id/role` | Superadmin | 401 | admin_session_invalid |
| PATCH | `/api/admin/users/:id/status` | Admin | 401 | admin_session_invalid |
| GET | `/api/auth/admob/webhook` | AdMob | 503 | advertising_disabled |
| POST | `/api/auth/logout` | Mobile | 401 | authentication_required |
| POST | `/api/auth/logout-all` | Mobile | 401 | authentication_required |
| GET | `/api/auth/me` | Mobile | 401 | authentication_required |
| POST | `/api/auth/otp/send` | Entrée publique | 400 | invalid_request_body |
| POST | `/api/auth/otp/verify` | Entrée publique | 400 | invalid_request_body |
| POST | `/api/auth/refresh` | Entrée publique | 400 | invalid_request_body |
| GET | `/api/auth/sessions` | Mobile | 401 | authentication_required |
| DELETE | `/api/auth/sessions/:id` | Mobile | 401 | authentication_required |
| POST | `/api/auth/sweego/webhook` | Sweego | 503 | sweego_webhook_unavailable |
| POST | `/api/billing/apple/webhook` | Boutique | 422 | invalid_store_purchase |
| POST | `/api/billing/google-play/webhook` | Boutique | 422 | invalid_store_purchase |
| GET | `/api/billing/store-products` | Lecture publique | 503 | store_unavailable |
| GET | `/api/feed` | Mobile | 401 | authentication_required |
| GET | `/api/legal/documents` | Lecture publique | 200 | — |
| PATCH | `/api/matches/:id/continue` | Mobile | 401 | authentication_required |
| PATCH | `/api/matches/:id/end` | Mobile | 401 | authentication_required |
| GET | `/api/matches/:id/messages` | Mobile | 401 | authentication_required |
| POST | `/api/matches/:id/messages` | Mobile | 401 | authentication_required |
| PATCH | `/api/matches/:id/messages/:msgId/read` | Mobile | 401 | authentication_required |
| PATCH | `/api/matches/:id/messages/read` | Mobile | 401 | authentication_required |
| GET | `/api/matches/:id/notification-preferences` | Mobile | 401 | authentication_required |
| PUT | `/api/matches/:id/notification-preferences` | Mobile | 401 | authentication_required |
| DELETE | `/api/matches/:id/reveal` | Mobile | 401 | authentication_required |
| PATCH | `/api/matches/:id/reveal` | Mobile | 401 | authentication_required |
| GET | `/api/matches/:userId` | Admin | 401 | admin_session_invalid |
| GET | `/api/matches/me` | Mobile | 401 | authentication_required |
| GET | `/api/plans` | Lecture publique | 200 | — |
| GET | `/api/profile-questions` | Mobile | 401 | authentication_required |
| POST | `/api/public/erasure-status` | Entrée publique | 400 | invalid_request_body |
| GET | `/api/public/legal` | Lecture publique | 200 | — |
| POST | `/api/public/support-cases` | Entrée publique | 400 | invalid_request_body |
| POST | `/api/public/support-cases/status` | Entrée publique | 400 | invalid_request_body |
| POST | `/api/reports` | Mobile | 401 | authentication_required |
| POST | `/api/swipes` | Mobile | 401 | authentication_required |
| GET | `/api/traits` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me` | Mobile | 401 | authentication_required |
| GET | `/api/users/me` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/advertising-rewards` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me/advertising-rewards/:id` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/advertising-rewards/:id` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/assisted-exports/:id` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/blocks` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me/blocks/:userId` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/blocks/:userId` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/consents` | Mobile | 401 | authentication_required |
| PUT | `/api/users/me/consents` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/continuation-quota` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/data-export` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/data-subject-requests` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/data-subject-requests` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/data-subject-requests/:id/assisted-export` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/data-subject-requests/:id/messages` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/data-subject-requests/:id/messages` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/deletion-token` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/devices` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/devices` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me/devices/:id` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/discovery-settings` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/discovery-settings` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/discovery-status` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/erasure-receipt` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/events` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/language` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/language` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/notification-preferences` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/notification-preferences` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me/photo` | Mobile | 401 | authentication_required |
| PUT | `/api/users/me/photo` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/preferences` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/preferences` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/presence` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/profile` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/profile-answers` | Mobile | 401 | authentication_required |
| PUT | `/api/users/me/profile-answers` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/profile/bio` | Mobile | 401 | authentication_required |
| PATCH | `/api/users/me/profile/sex` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/reports` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/subscription` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/subscription/apple/verify` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/subscription/google-play/verify` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/subscription/purchase-intents` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/support-cases` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/support-cases` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/support-cases/:id` | Mobile | 401 | authentication_required |
| GET | `/api/users/me/traits` | Mobile | 401 | authentication_required |
| POST | `/api/users/me/traits` | Mobile | 401 | authentication_required |
| DELETE | `/api/users/me/traits/:traitId` | Mobile | 401 | authentication_required |
| POST | `/api/web/account/otp/send` | OTP web | 400 | invalid_request_body |
| POST | `/api/web/account/otp/verify` | OTP web | 400 | invalid_request_body |
| DELETE | `/api/web/account/session` | Déconnexion web | 204 | — |
| GET | `/api/web/account/session` | Session web | 401 | web_authentication_failed |
| DELETE | `/api/web/privacy/account` | Session web | 401 | web_authentication_failed |
| DELETE | `/api/web/privacy/data` | Session web | 401 | web_authentication_failed |
| POST | `/api/web/privacy/deletion-token` | Session web | 401 | web_authentication_failed |
| GET | `/health/live` | Lecture publique | 200 | — |
| GET | `/health/ready` | Lecture publique | 200 | — |

## Résultats et corrections du 29 décembre 2026

Sur Debian 13, le routeur Axum assemblé a rendu les 170 réponses attendues sur 138 chemins.
Les 147 refus sans session se répartissent entre le mobile (73), l’administration (70)
et le web (4). Les 23 autres opérations couvrent les lectures publiques, les entrées de
connexion, la déconnexion web et les intégrations. Les statuts 400, 422 et 503 de ces lignes
correspondent aux entrées fictives ou à la configuration de test.

Le [test](../../src/app/api/contract.rs) vérifie également les en-têtes communs, le corps vide
des 73 réponses `HEAD` et la liste `Allow` des 138 réponses `405` à `OPTIONS` hors prérequête CORS.
Les [deux sessions de test](../../src/app/api/contract/permissions.rs) appartiennent à un admin
ordinaire. La plus ancienne reste valide et date de vingt minutes. Les 23 routes marquées
« récente » renvoient `401 admin_reauthentication_required` avec cette session. Avec la session
récente, les 14 routes réservées au superadmin renvoient `403`. Six routes cumulent les deux contrôles.
Pour les 36 mutations administratives sous session, une origine répétée doit produire
`403 invalid_admin_request_origin` avant toute recherche de session. Le contrôle Google Play
attend `422 invalid_store_purchase` pour une notification fictive avec deux en-têtes d’autorisation.

| Constat | Correction | Vérification |
| --- | --- | --- |
| Les déclarations pouvaient rester documentées sans être montées dans le routeur final. | Exécuter chaque ligne sur le routeur assemblé et comparer les méthodes autorisées. | `assembled_routes` |
| La comparaison par ensembles masquait les doublons et ne comparait pas les intitulés de rôles. | Refuser les doublons, les déclarations illisibles et les écarts de rôle ou de fraîcheur. | `route_inventory` et sessions fictives |
| Certains lecteurs retenaient le premier en-tête d’autorisation. | Exiger un champ unique pour le mobile, les notifications Google Play et le serveur de métriques séparé. | `mobile_auth_contract`, `assembled_routes` et tests unitaires des métriques |
| Les envois de messages et d’OTP web ne traitaient pas les clés d’idempotence répétées comme les autres parcours. | Refuser une clé ambiguë avant l’enregistrement. | `matches_contract` et `web_privacy_postgres` |
| La lecture de session, d’origine et des paramètres du proxy admin dépendait de l’ordre des en-têtes. | Exiger une valeur unique pour chaque champ utilisé par ces contrôles. | `assembled_routes` et tests unitaires de `identity::admin::http` |
| Plusieurs identifiants de requête pouvaient imposer le premier identifiant au journal. | Générer un nouvel UUID v4 en cas de doublon. | Tests unitaires de `http::lifecycle` |
| Les prérequêtes CORS ne recevaient pas les protections communes du navigateur. | Appliquer les mêmes en-têtes de protection et de cache, en conservant la réponse 204 hors quota. | `http_contract` |
| La documentation omettait des erreurs WebAuthn et le cas d’une boutique désactivée. | Préciser le paramètre du catalogue et les erreurs observées. | [Contrat HTTP](http-contract.md) et réponses ci-dessus |

Les parcours authentifiés complets dépendent des suites de domaine. Cette matrice ne couvre
pas toutes les combinaisons de données, le déploiement derrière un proxy réel ou les
communications avec les prestataires externes. Le serveur interne de métriques a sa propre
suite et ne fait pas partie des 170 routes.
