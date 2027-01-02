# Catalogue juridique

PostgreSQL contient les six documents et les quatre langues. Le catalogue
de consentement couvre les conditions d’utilisation, la confidentialité,
les données sensibles et la localisation. Les deux autres textes sont
informatifs. Les publier ne demande aucun accord.

## Lecture publique

`GET /api/public/legal?slug=…&language=…` lit le contenu depuis PostgreSQL.
Le paramètre `version=ed-…` désigne une édition précise.
Une édition inconnue renvoie 404.

Le fichier `db/005_legal_seed.json` reste la source des six éditions initiales. Le conserver
intact pour les installations et les contrôles d’intégrité. Pour restaurer les publications, les brouillons et les
preuves de consentement, utiliser une sauvegarde de la base.

## Base existante

Le champ `overview` contient les six fiches sans les textes privés. Un brouillon peut
être absent (`none`), enregistré (`saved`), en relecture (`review`) ou basé sur une version
remplacée (`stale`). Seules les éditions complètes et inutilisées apparaissent dans
`publishable_versions`. La publication vérifie à nouveau la version et la disponibilité
de l’édition.

Conserver les [quatre URL configurées](../development/configuration.md#documents-juridiques)
pour les identifiants historiques comme `v1`. Une version historique sans empreinte
reste sans empreinte. Ne pas lui attribuer le contenu d’une édition plus récente.

Pour restaurer le catalogue, suivre la [répétition sur copie](adoption.md#répétition-locale-sur-une-sauvegarde-existante)
avec une sauvegarde complète. Conserver les preuves, les textes archivés et les clés
associées. Ne jamais déduire les versions ou les dates du dernier consentement d’un utilisateur.

## Installation vierge et publications suivantes

Le migrateur installe les textes initiaux sans recueillir d’accord ni publier
les quatre éditions de consentement. Le catalogue public reste indisponible
jusqu’à la quatrième publication.

1. Garder l’accès externe fermé pendant l’amorçage. Préparer Sweego et la
   première synchronisation des numéros publics. Si aucun compte n’existe,
   créer uniquement celui de l’exploitant avec les [deux appels OTP](../api/http-contract.md#connexion-mobile-et-catalogue)
   de Postman (`registration: true`, `challenge_bound: true`, puis vérification
   du code). L’inscription dépend du catalogue.
2. Vérifier l’identité de l’unique utilisateur, suivre le [guide du premier superadmin](../features/administration.md)
   et enregistrer la première passkey.
3. Utiliser les [routes administratives](../api/admin-permissions.md) pour publier une
   édition archivée déjà validée. Vérifier les quatre
   traductions et leurs empreintes, renseigner la référence de validation
   réelle et, si elle est connue, la date du document.
4. Si les textes doivent changer, ouvrir **Modifier** sur la fiche, préparer les
   quatre traductions, choisir **Vérifier et publier** et
   publier après validation juridique. Le serveur calcule l’identifiant
   immuable de l’édition. Vérifier les liens publics dans chaque langue.

Pour les modifications suivantes, utiliser les mêmes routes. Une nouvelle édition
peut exiger de renouveler l’accord. Pour une simple correction de référence,
utiliser [Modifier la référence](adoption.md#correction-dune-référence-de-validation).
Le [changement de mode](../api/admin-permissions.md) est une opération distincte.
Une restauration ne doit déclencher aucune nouvelle publication.
