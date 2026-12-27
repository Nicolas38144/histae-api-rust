# Raccorder l’API, le dashboard, le site et l’application

[Documentation](../README.md) · [Déploiement Docker](container-deployment.md) · [Opérations](../operations/operations.md)

## Choisir les composants à livrer

| Changement | Action | Vérification |
| --- | --- | --- |
| Modifier une traduction juridique existante | Préparer les quatre traductions et publier dans le dashboard | Ouvrir le texte courant et une ancienne édition sur le site. Relire le catalogue mobile si le document demande une décision |
| Corriger une référence de validation | Modifier la référence sur la fiche concernée | La version reste identique et l’historique privé retrace la correction |
| Modifier le mode strict | Vérifier les clients en circulation puis confirmer le réglage avec son motif | Vérifier la règle sur le document concerné et l’historique des modes |
| Ajouter un document, une langue ou un champ obligatoire | Vérifier le schéma, le contrat et les clients qui énumèrent les valeurs. Adapter le routage si le chemin change | Tester les applications déjà distribuées avant de rendre un nouveau champ obligatoire |
| Modifier une offre commerciale | Vérifier les plans de droits, les offres API, les produits des stores et les textes du site | Comparer le catalogue du dashboard, le prix affiché par le store et les pages publiques |
| Modifier uniquement la présentation d’un client | Livrer le client concerné | Vérifier son parcours sur la même API |

Une publication de texte dans le catalogue existant prend effet en base. Les clients chargent le
contenu à la prochaine lecture. Aucun nouveau binaire mobile ni build du site n’est requis pour
cette seule opération. Une session déjà ouverte peut encore présenter une ancienne édition.

## Repères par client

| Client | Trajet de la requête | Configuration à vérifier |
| --- | --- | --- |
| Flutter | API publique sur `api.histae.com`, puis origine de stockage pour les photos signées | Origine de l’API dans l’app, accès au domaine des photos depuis le téléphone, langue de présentation |
| Dashboard | `dashboard.histae.com/api/admin/…` via Caddy | Origine et identifiant WebAuthn, cookie de session, droits du compte |
| Site vitrine | `www.histae.com/api/public/legal` sur la même origine | Requête publique sans cookie, paramètres préservés, lecteur de textes et chemins versionnés |
| Espace personnel du site | `/api/web/account/…` et `/api/web/privacy/…` | Origine autorisée et session web distincte de la session administrative |

Pour travailler localement, commencer par le [guide de développement](../development/development.md).
L’API écoute par défaut sur `127.0.0.1:8080`, Vite sur `localhost:5173` et le site sur `localhost:3000`.
Sur un appareil, vérifier l’adresse réellement accessible depuis celui-ci. Les variables de build
des clients sont publiques. Conserver les clés des fournisseurs et les secrets de session sur le serveur.

## Première installation

1. Préparer les [secrets](production-secrets.md), les [rôles](../database/postgres-roles.md),
   le bucket et les [réseaux Docker](container-deployment.md#production). Limiter l’accès aux exploitants.
2. Démarrer les services, contrôler la migration, l’initialisation du stockage et la disponibilité
   de l’API. Vérifier la synchronisation des [numéros publics](../features/phone-blocklist.md).
3. Si la base est vide, suivre [l’amorçage du catalogue](../database/legal-catalog.md#installation-vierge-et-publications-suivantes).
   Le premier compte d’exploitation peut passer par les appels OTP avant l’ouverture du parcours Flutter.
4. Enrôler la clé d’accès du superadmin et contrôler les six textes. Publier les quatre documents
   de consentement validés. Vérifier les deux politiques informatives séparément.
5. Effectuer les contrôles ci-dessous avant d’ouvrir les inscriptions. Planifier la maintenance et
   vérifier les alertes et la sauvegarde hors hôte.

## Mettre à jour une installation existante

Conserver la base, ses sauvegardes et les références des images précédentes. Identifier d’abord la
[version de départ](../database/legal-catalog.md#base-déjà-migrée). Pour une base 011, exécuter
la [procédure dédiée](../database/legal-content-012.md) avant de reprendre le flux normal.
Pour une base 012, le migrateur normal installe la 013. Aucune republication systématique.

Sur une pile déjà raccordée, avec les dépôts à jour sous le même répertoire, exécuter chaque commande
séparément depuis ce répertoire. S’arrêter à la première erreur. Pour livrer les six fiches,
commencer par l’API. Appliquer les changements de proxy et de site nécessaires avant le dashboard.
Sauter les composants inchangés.

```bash
cd ~/Projects/Histae
sudo bash histae-scripts/reset-api.sh --production
sudo bash histae-scripts/reset-reverse-proxy.sh --production
sudo bash histae-scripts/reset-site.sh --production
sudo bash histae-scripts/reset-dashboard.sh --production
```

Ces commandes concernent les services Docker. L’application Flutter suit son propre circuit de
diffusion. Pour une rupture de contrat, prévoir la coexistence des versions mobiles pendant le
déploiement. En cas d’échec de migration, examiner les journaux et la procédure de reprise avant de
relancer. Une restauration de base exige de traiter séparément les écritures intervenues depuis la sauvegarde.

## Vérifier la livraison

- **Docker** — vérifier la sortie de `migrate`, `rustfs-init` et `storage-init`. Un état `Exited (0)` est attendu
  à la fin de ces tâches. Contrôler séparément l’API, le worker et les dépendances permanentes.
- **Site** — comparer la langue, la version et l’empreinte de la réponse à celles de l’édition
  consultée. Ouvrir un lien d’archive fourni par le serveur. Une édition absente doit produire une 404.
- **Dashboard** — avec une session superadmin, lire les six fiches et l’historique d’une fiche.
  Vérifier la cohérence de `overview` et `documents`. Réserver les essais de publication à la recette.
- **Flutter** — contrôler les quatre décisions en début d’inscription. En recette, changer une édition
  entre la lecture et la confirmation. Vérifier que le client relit le catalogue sans confirmer à la
  place de l’utilisateur. Tester séparément le retrait d’une autorisation facultative.
- **Fournisseurs** — suivre les [contrôles de livraison](container-deployment.md#validation-de-la-livraison)
  adaptés aux intégrations actives. Un état sain du conteneur ne valide pas les achats ni la remise d’un SMS.

Ces deux lectures publiques permettent de comparer la version à accepter et le texte servi.
La seconde peut fonctionner avant l’ouverture du catalogue. Pour un ancien identifiant sans
empreinte, ne jamais déduire une preuve à partir de l’édition affichée aujourd’hui.

```bash
curl -fsS -H 'Accept-Language: fr' https://api.histae.com/api/legal/documents \
  | jq '.documents[] | {consent_type, required_document_version, document_language}'
curl -fsS 'https://www.histae.com/api/public/legal?slug=terms-of-use&language=fr' \
  | jq '{slug, language, version, sha256}'
```

Pour le détail des interfaces, consulter `docs/README.md` dans `histae-app`,
`histae-dashboard` et `histae-site`.
