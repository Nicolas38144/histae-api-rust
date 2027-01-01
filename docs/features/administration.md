# Administration et passkeys

[Index](../README.md) · [Contrat HTTP](../api/http-contract.md#administration) · [Postman](../../postman/README.md)

Les routes d’administration exigent une session WebAuthn transmise par cookie opaque.
Les [autorisations par route](../api/http-contract.md#administration) figurent dans le contrat.

## Origine et cookie

| Installation | Origine WebAuthn | RP ID |
| --- | --- | --- |
| Locale | `http://localhost:5173` | `localhost` |
| Origine HTTPS | `https://admin.example.test` | `admin.example.test` |

Configurer l’origine exacte dans `ADMIN_WEBAUTHN_ORIGIN`, sans chemin, et le RP ID correspondant.
Servir le client WebAuthn et son proxy `/api` sur la même origine. Utiliser
HTTPS à distance et `localhost` pour la configuration HTTP locale.
Une passkey enrôlée pour `localhost` ne devient pas automatiquement une passkey du domaine production.

Sur HTTPS, le cookie s’appelle `__Host-histae_admin_session`, avec `Secure`, `HttpOnly`, `SameSite=Strict`,
`Path=/` et sans `Domain`. En HTTP local, son nom est `histae_admin_session`.
Chaque mutation admin exige `Origin: <ADMIN_WEBAUTHN_ORIGIN>`. Le contrat détaille les actions qui exigent
une authentification récente, dix minutes par défaut.

## Initialiser le premier superadmin

Créer d’abord un compte par le parcours mobile OTP. Le rôle `superadmin` n’est attribuable par aucune route.
Un index unique PostgreSQL impose **un seul superadmin**, y compris si plusieurs opérateurs agissent simultanément.

Choisir la pile et lire les comptes. Exemple dev :

```bash
COMPOSE=(sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml)
"${COMPOSE[@]}" exec -T postgres sh -c \
  'exec psql -X -U "$POSTGRES_USER" -d "$POSTGRES_DB" -c "SELECT user_id, role, is_banned, deleted_at FROM user_account"'
```

Pour une base contenant **un seul compte actif non banni**, la commande ci-dessous effectue le bootstrap
initial hors API. Elle refuse les situations ambiguës et la présence d’un superadmin :

```bash
"${COMPOSE[@]}" exec -T postgres sh -c \
  'exec psql -X -v ON_ERROR_STOP=1 -U "$POSTGRES_USER" -d "$POSTGRES_DB"' <<'SQL'
BEGIN;
LOCK TABLE user_account IN SHARE ROW EXCLUSIVE MODE;
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM user_account WHERE role = 'superadmin')
     OR (SELECT count(*) FROM user_account WHERE deleted_at IS NULL) <> 1
     OR EXISTS (SELECT 1 FROM user_account WHERE deleted_at IS NULL AND is_banned) THEN
    RAISE EXCEPTION 'Initial superadmin setup requires exactly one active, unbanned account and no superadmin';
  END IF;
  UPDATE user_account SET role = 'superadmin' WHERE deleted_at IS NULL;
END $$;
COMMIT;
SQL
```

Pour une base déjà peuplée, identifier explicitement le compte propriétaire avant toute opération SQL.
La gestion courante des administrateurs passe par les routes auditées de l’API.

<a id="enregistrer-la-premiere-passkey"></a>

## Enregistrer la première passkey

Le compte doit déjà être `admin` ou `superadmin`, actif et non banni. Générer son jeton temporaire :

```bash
read -r -p 'UUID du compte administrateur : ' admin_user_id
"${COMPOSE[@]}" exec api /app/bin/admin-bootstrap "$admin_user_id"
```

Le jeton est affiché une seule fois, au format `identifiant:secret`, et expire après quinze minutes par défaut.
Utiliser le jeton avec les [routes d’enrôlement WebAuthn](../api/http-contract.md#entree-webauthn)
depuis l’origine configurée et transmettre la preuve de l’authentificateur. Celui-ci doit fournir une
passkey découvrable avec vérification utilisateur. Un succès crée la passkey et ouvre la session.
Si le jeton expire, relancer le binaire pour cet UUID.

## Sessions et récupération

Voir la [matrice des permissions et le contrat de l’interface d’administration](../api/admin-permissions.md). Seul un appel explicite à `POST /api/admin/auth/session/activity` renouvelle l’inactivité. Un bannissement révoque les sessions mobiles, web et administratives, ainsi que les enrôlements en cours. Les passkeys enregistrées restent disponibles après débannissement pour une nouvelle authentification.

Les durées par défaut sont trente minutes d’inactivité et huit heures absolues. Une passkey supplémentaire
se crée depuis une session récemment authentifiée. Conserver un second moyen d’accès réduit le risque de
blocage lors de la perte du premier.

La passkey courante et la dernière passkey active ne peuvent pas être révoquées. Révoquer une autre passkey
ferme les sessions qui en dépendent. Le logout ferme la session courante ; la révocation des autres sessions
la conserve. Si toutes les passkeys sont perdues, un opérateur disposant de l’accès serveur peut émettre
un nouveau jeton de bootstrap pour ce compte administratif.

## Corriger l’identité d’un profil

Le prénom, la date de naissance et le sexe ne sont modifiables par le mobile
qu’à la création du profil. Une modification ultérieure, même depuis une session
mobile administrateur, reçoit `409 profile_identity_locked` ; la bio reste modifiable.

`PATCH /api/admin/users/:id/profile-identity` utilise une authentification WebAuthn
récente et l’origine administrative configurée. Envoyer `firstname`, `birthdate` au format
`YYYY-MM-DD`, `sex` (valeur ou `null` explicite) et un `reason` de 3 à 1 000 caractères. La
majorité est vérifiée ; renseigner un sexe exige le consentement sensible courant.
Un admin peut corriger les comptes utilisateurs ; le superadmin peut aussi corriger
les comptes administrateurs. Les droits de l’acteur sont revérifiés dans la transaction.
L’action `admin_correct_profile_identity` est auditée avec son motif, sans recopier
les anciennes/nouvelles valeurs d’identité dans le journal. La bio reste intacte.

Le retrait du consentement sensible continue d’effacer le sexe et les préférences.
Une nouvelle acceptation ne contourne pas le verrouillage : le sexe d’un profil
existant doit alors être renseigné par l’administrateur sur demande de l’utilisateur.
Les profils créés sans sexe suivent la même règle. Aucune ancienne donnée n’est restaurée.

Les règles de prénom, date stricte et majorité sont communes à la création mobile et à la
correction administrative, dans `profiles/identity.rs`. Le DTO et le handler de correction sont
isolés dans `administration/http/identity.rs` ; les écritures et l’audit restent dans
`administration/pg/identity.rs`, dans une seule transaction avec verrouillage des comptes.

La suppression explicite du champ `sex` reste possible sans consentement aux données sensibles.

## Promouvoir ou retirer un administrateur

Seul le superadmin peut appeler `PATCH /api/admin/users/:id/role` :

```json
{ "role": "admin" }
```

Pour retirer les droits : `{ "role": "user" }`. Cette action conserve le compte utilisateur et révoque ses
sessions, passkeys et jetons admin. La promotion nécessite ensuite un enrôlement par `admin-bootstrap`.
L’API ne permet ni de promouvoir un second superadmin, ni d’agir sur soi-même ou sur le superadmin.
Le bannissement d’un compte et le retrait de son rôle sont deux actions distinctes.

Les consultations sensibles restent auditées. Un admin fournit un motif lorsque le contrat l’exige ; le
superadmin peut l’omettre, auquel cas l’API inscrit un motif automatique. Un motif fourni reste validé.
Les corrections d’identité exigent toujours un motif explicite, y compris pour le superadmin.

## Consulter une conversation signalée

La liste administrative `GET /api/matches/:userId` expose `can_view_messages` sur chaque match.
Cet indicateur figure uniquement dans la liste administrative.

`GET /api/admin/matches/:id/messages` exige un signalement conservé qui référence cette conversation
et ses deux participants, dans l'un ou l'autre sens. La règle s'applique aux admins et au superadmin,
avec les statuts de signalement `pending`, `reviewed` et `dismissed`. Un signalement de profil ou d'une
autre conversation n'autorise pas la lecture. Sans signalement correspondant, la réponse est
`404 match_not_found`, comme pour une conversation inexistante.

Le contrôle est répété sur chaque page, y compris avec un curseur ou un offset : un indicateur déjà
affiché ne donne pas un droit durable. Chaque lecture autorisée est auditée pour les deux participants
dans la transaction de lecture. Un refus n'ajoute pas de journal de consultation ; un échec d'audit
empêche le renvoi des messages. Les règles de justification habituelles s'appliquent.

## Gérer les publications

Pour une base neuve, suivre [la première publication](../database/legal-catalog.md#installation-vierge-et-publications-suivantes).
Sur une base existante, ouvrir la fiche et choisir la commande selon le changement attendu.

- Pour le texte, utiliser l’[éditeur de traductions](../api/http-contract.md#édition-et-lecture-des-textes-juridiques).
- Pour une édition complète disponible en archive, utiliser la [publication depuis les archives](../api/http-contract.md#publication-des-documents-légaux).
- Pour une erreur dans la référence interne, effectuer une [correction ciblée](../api/http-contract.md#correction-de-la-référence-juridique).
- Pour la règle de confirmation, consulter les [conditions du mode strict](../api/admin-permissions.md#catalogue-et-mode-de-consentement).

Chaque écriture exige le rôle superadmin et une authentification récente. Après un conflit ou une
interruption, relire la fiche et son historique avant de reprendre.

## Diagnostic d’accès

| Symptôme | Vérification |
| --- | --- |
| `401 admin_session_invalid` | Cookie admin présent pour le bon hôte, session non expirée, compte/passkey encore actifs |
| `403 invalid_admin_request_origin` | `Origin` égal à `ADMIN_WEBAUTHN_ORIGIN` sur la mutation |
| `admin_reauthentication_required` | Refaire la connexion WebAuthn avant l’action exigeant une session récente |
| `404 match_not_found` lors d'une lecture admin | Match existant et signalement conservé lié à cette conversation et à ses deux participants |
| Challenge / bootstrap invalide | Expiration, consommation antérieure, jeton complet et origine/RP ID |
| Dialogue attendant une clé | Authentificateur disponible et vérification utilisateur, pas l’état de la session mobile |

Dans Postman, utiliser le cookie complet `nom=valeur` et `adminOrigin`. Postman ne produit pas une preuve
WebAuthn à la place du navigateur ; voir [les instructions d’import](../../postman/README.md).

Pour les opérations de catalogue et de crédit, voir le
[contrat d’administration](../api/http-contract.md#administration) et les
[traductions du catalogue](../api/internationalization.md#traductions-du-catalogue).
