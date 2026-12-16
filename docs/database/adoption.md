# Adoption de l’historique PostgreSQL

## Ce que le migrateur vérifie

Le verrou consultatif de session 86302003 couvre la détection, les réparations,
les migrations et leur validation. L’historique `public.histae_migration` est
réservé au migrateur. Chaque ligne contient la version, le SHA-256 du SQL
embarqué et la date d’application. Le registre accepte uniquement un préfixe
ordonné du manifeste compilé. Une version future, un trou, une empreinte
modifiée ou une table d’historique vide bloquent le démarrage du migrateur.

| Version | Effet |
|---|---|
| 1 | Socle historique, SHA-256 de 001, d’un saut de ligne et de 002. Les deux fichiers forment un seul lot. |
| 3 | `document_confirmed` initialisé à faux et `legal_publication` pour coordonner les versions. |
| 4 | Invalidation transactionnelle des conversations par cinq triggers. |

Ne plus éditer ces migrations une fois déployées. Ajouter les futures versions
au manifeste, avec leur contrôle final et un test de reprise. Les scripts 000
et de suppression ne font jamais partie des migrations de l’application.

- Base vide avec rôles installés via 000, le migrateur installe 001 et 002
  avec `histae.seed_fake_users=off`, contrôle le catalogue puis ajoute les
  évolutions dans la même transaction.
- Base historique sans registre, le migrateur vérifie les objets connus.
  Il répare séparément certains index par `CONCURRENTLY`, puis complète
  la variante historique sans rétention de localisation. Il compare le
  catalogue à celui de PostgreSQL 18 de référence, avec les colonnes,
  contraintes, index, fonctions `fct_*`, triggers et vues. Il contrôle
  quatre extensions, les deux plans et huit fonctionnalités, les rôles
  d’exécution et des privilèges sensibles. Ce contrôle ne compare pas chaque
  ligne de traduction ni l’intégralité des ACL. Aucun rejeu du catalogue.
- Base avec registre, les migrations connues sont ignorées après contrôle
  de leurs empreintes. Des contrôles de présence et de privilèges complètent
  la vérification à l’ouverture des connexions applicatives. Les sommes de
  contrôle des migrations ne détectent pas toute modification manuelle ultérieure.

Les index concurrents sont indépendants du rollback SQL. Une réparation
peut subsister si le contrôle final refuse la base. Un index invalide connu
est reconstruit au prochain lancement. Un écart hors de cette liste doit
faire l’objet d’une analyse sur copie. Ne pas forcer de ligne dans le registre.

## Avant toute livraison

1. Relever l’image PostgreSQL/PostGIS, les rôles, la révision applicative et
   les versions des documents. Sauvegarder la base, les objets privés et
   les clés associées. Chiffrer et vérifier la sauvegarde hors hôte.
   [Commandes de sauvegarde et de restauration](database.md#sauvegarde-et-restauration).
2. Restaurer dans une pile séparée avec les rôles d’origine, les mêmes extensions
   et aucun accès aux fournisseurs. Vérifier les propriétaires, les droits et
   les comptages métier. Un dump restauré avec tous les objets au nom de
   l’administrateur ne reproduit pas les droits de la base initiale.
3. Sur cette copie, lancer deux fois le service `migrate` de la version cible
   sous `histae_migrate`, puis vérifier le résultat ci-dessous. Mesurer la
   durée et les attentes de verrou. Valider le parcours sur des données de test.
   Une restauration de la base réelle reste à réaliser par l’exploitant.
4. Si la comparaison échoue, relever uniquement le code et la catégorie,
   comparer `db/baseline_catalog.sql` avec une base neuve avant 003 sous
   `SET search_path=public,pg_catalog`. Vérifier les index supplémentaires,
   le niveau de PostgreSQL et les fonctions de rétention. Préparer une
   migration explicite si une version historique manque. Ne supprimer
   ni données ni registre pour contourner ce refus.

```sql
SELECT version, length(checksum), applied_at
FROM public.histae_migration ORDER BY version;
SELECT tgname, tgenabled FROM pg_trigger
WHERE tgfoid='public.fct_invalidate_conversations()'::regprocedure ORDER BY tgname;
SELECT consent_type,document_version FROM public.legal_publication ORDER BY consent_type;
```

Résultat attendu après migration, versions 1, 3 et 4 avec 64 caractères
chacune et cinq triggers activés. Les contrôles se font avec le propriétaire.
La première installation donne `processed_count=1`. Une adoption ou une
nouvelle exécution donne 0 même si des migrations additionnelles ont été appliquées.

## Ordre et retour arrière

Sur une fenêtre validée par l’exploitant, suspendre les écritures, l’ancien
worker et les tâches planifiées. Les anciens workers ignorent le nouveau
type `realtime.invalidate` et pourraient le classer en erreur définitive.
Exécuter le migrateur cible. Ne pas mélanger de serveurs qui enregistrent
les accords selon des règles différentes pendant le changement d’édition.

Avant la reprise, fixer ensemble les quatre éditions dans une transaction
sous le rôle de migration. Exemple psql à adapter à la publication validée.
Les variables psql correspondent aux versions du catalogue de cette livraison.

```sql
BEGIN;
INSERT INTO public.legal_publication(consent_type,document_version) VALUES
 ('location_consent', :'location_version'),
 ('privacy_notice_acknowledgement', :'privacy_version'),
 ('sensitive_data_consent', :'sensitive_version'),
 ('terms_of_service_acceptance', :'terms_version')
ON CONFLICT(consent_type) DO UPDATE SET document_version=excluded.document_version;
COMMIT;
```

Sans préparation, le premier accord explicite épingle chaque édition. Une
instance avec une autre version recevra ensuite un conflit. Utiliser une
nouvelle version si un texte ou sa traduction change. Le serveur ne calcule
pas d’empreinte sur le site distant et ne peut pas attester de la lecture.

Démarrer les nouvelles instances API avec l’accès public encore fermé, puis
le worker compatible et la maintenance. Vérifier la readiness, le relais,
la file des échecs définitifs, les métriques et les lectures authentifiées.
Rouvrir les écritures après validation. Aucun changement de variable requis.

En cas d’erreur avant commit, corriger la cause et relancer le migrateur
après inspection des index. Après commit, privilégier une correction en avant.
L’ancien binaire n’interprète ni les preuves ni le nouveau type outbox.
Éviter de le remettre en service avec des événements en attente. Si une
restauration s’impose, couper les écritures, conserver une copie du nouvel état,
restaurer sur une cible séparée et réconcilier les écritures intervenues
depuis le dump, notamment les achats, les suppressions et les objets S3,
avant de basculer le trafic. Le dépôt n’effectue aucune restauration automatique.
