# Catalogue juridique

PostgreSQL contient les six documents et les quatre langues. Le catalogue
de consentement couvre les conditions d’utilisation, la confidentialité,
les données sensibles et la localisation. Les deux autres textes sont
informatifs. Les publier ne demande aucun accord.

## Lecture publique

Le site et l’application chargent les textes depuis PostgreSQL via
`GET /api/public/legal?slug=…&language=…`. Le paramètre `version=ed-…`
désigne une édition précise. Le site conserve les anciennes URL et propose
de réessayer si l’API est indisponible ou si l’empreinte est incorrecte.
Une édition inconnue renvoie 404.

Le fichier `db/005_legal_seed.json` reste la source des six éditions initiales. Le conserver
intact pour les installations et les contrôles d’intégrité. Le site ne contient
aucun texte de secours. Pour restaurer les publications, les brouillons et les
preuves de consentement, utiliser une sauvegarde de la base.

## Base déjà migrée

- En 016, [préparer la migration 017](adoption.md#préparer-la-migration-017). En 017, le migrateur vérifie le registre existant.
  Pour une version antérieure, atteindre 016 avec le migrateur de la révision `40423d8`.
  La [migration 013](../../db/003_function_postgres.sql)
  ajoute deux fonctions de lecture réservées au superadmin. Elle conserve publications,
  brouillons et preuves. Déployer l’API avant le dashboard. Le champ `overview` contient
  les six fiches sans les textes privés. Un brouillon peut être absent (`none`), enregistré
  (`saved`), en relecture (`review`) ou basé sur une version remplacée (`stale`).
  Seules les éditions complètes et inutilisées apparaissent dans `publishable_versions`.
  La publication vérifie à nouveau la version et la disponibilité de l’édition. Conserver les
  [quatre URL configurées](../development/configuration.md#documents-juridiques)
  pour les identifiants historiques comme `v1`. Une version historique sans
  empreinte reste sans empreinte. Ne pas lui attribuer le contenu d’une édition
  plus récente.
- En 011, suivre [la procédure de reprise et de contrôle des preuves](legal-content-012.md).
- Pour une sauvegarde plus ancienne, voir la [répétition sur copie](adoption.md).
  Les sauvegardes antérieures à 007 exigent aussi le catalogue historique.

## Installation vierge et publications suivantes

Le migrateur installe les textes initiaux sans recueillir d’accord ni publier
les quatre éditions de consentement. Le catalogue public reste indisponible
jusqu’à la quatrième publication.

1. Garder l’accès externe fermé pendant l’amorçage. Préparer Sweego et la
   première synchronisation des numéros publics. Si aucun compte n’existe,
   créer uniquement celui de l’exploitant avec les [deux appels OTP](../api/http-contract.md#connexion-mobile-et-catalogue)
   de Postman (`registration: true`, `challenge_bound: true`, puis vérification
   du code). L’inscription Flutter dépend du catalogue.
2. Vérifier l’identité de l’unique utilisateur puis lancer
   `sudo bash ../histae-scripts/bootstrap-superadmin.sh --production` depuis
   le dépôt API. Enregistrer la première passkey.
3. Dans **Modération → Documents légaux**, sélectionner **⋮ → Première publication**
   pour utiliser une édition archivée déjà validée. Vérifier les quatre
   traductions et leurs empreintes, renseigner la référence de validation
   réelle et, si elle est connue, la date du document.
4. Si les textes doivent changer, ouvrir **Modifier** sur la fiche, préparer les
   quatre traductions, choisir **Vérifier et publier** et
   publier après validation juridique. Le serveur calcule l’identifiant
   immuable de l’édition. Vérifier les liens publics dans chaque langue.

Pour les modifications suivantes, utiliser cet éditeur. Une nouvelle édition
peut exiger de renouveler l’accord. Pour une simple correction de référence,
utiliser [Modifier la référence](adoption.md#correction-dune-référence-de-validation).
Le [changement de mode](../api/admin-permissions.md) est une opération distincte.
Une restauration ne doit déclencher aucune nouvelle publication.

## Sauvegardes antérieures à 007

Pour `archive.dump`, conserver le fichier privé `archive.dump.legal.json` qui
contient le catalogue effectif au moment de la sauvegarde. Utiliser le migrateur de
la révision `40423d8` avec `--legal-import` pour atteindre la version 016. Le migrateur
consolidé ne lit cet instantané que pour initialiser un catalogue vide.

Si une ancienne installation 005 ou 006 doit encore être exportée, récupérer
les instructions et l’outil de capture correspondant à cette génération
depuis l’historique Git du dépôt API avant d’arrêter cette ancienne API.

```bash
git show 0e9006bb6052905eb4b369df96f48172a0e2e9cb:docs/database/legal-catalog.md
git show 0e9006bb6052905eb4b369df96f48172a0e2e9cb:scripts/export-legal-snapshot.cjs
```

En l’absence d’un instantané fiable et de l’ancienne API, suspendre la reprise.
Ne jamais reconstituer les versions ou les dates depuis le dernier consentement
d’un utilisateur.
