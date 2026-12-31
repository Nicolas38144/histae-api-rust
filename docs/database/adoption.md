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
| 5 | `005_consistency.sql` impose la publication explicite des éditions pour les accords versionnés, ajoute `require_explicit`, la table `realtime_loss` et quatre triggers de cohérence. |
| 6 | `006_legal_versions.sql` ajoute la date, le marqueur `managed`, les fonctions de publication et le registre des éditions utilisées. Aucun accord existant ne change. |
| 7 | `007_legal_catalog.sql` importe les éditions initiales, supprime `managed` et exige une référence de validation pour chaque nouvelle publication. |
| 8 | `008_legal_review_reference.sql` ajoute la correction et son historique privé. Aucun changement de version ou de preuve. |
| 9 | `009_authorization.sql` ajoute la garde administrative, le lien des enrôlements avec leur session, le filtre juridique, le mode strict par défaut pour les nouvelles lignes et le journal des changements de mode. |
| 10 | Verrouillage des champs d’identité historiques et révision du profil. |
| 11 | Registre des traductions archivées pour les quatre documents de consentement. |
| 12 | [Migration des textes juridiques](legal-content-012.md), éditions immuables et brouillons. |
| 13 | [Fiches et historiques par document](legal-catalog.md), fonctions de lecture administratives. |
| 14 | [Maintenance](../../db/014_maintenance.sql), échecs partiels et planification par boutique. |
| 15 | [Rétention et photos](../../db/015_retention_and_uploads.sql), verrouillage des décisions expirées et reprise des envois après erreur de stockage. |
| 16 | [Verrous de rétention](../../db/016_retention_locks.sql) pour les abonnements et les marqueurs de bannissement. |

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
  PostgreSQL 18 peut regrouper autrement les conditions `AND` après
  `pg_dump` et `pg_restore`. Deux empreintes complètes supplémentaires sont
  reconnues pour la contrainte de longueur de l’identifiant WebAuthn et le
  prédicat de latitude de l’index géographique de découverte. Les autres
  définitions restent contrôlées et les sommes des migrations restent strictes.
- Base avec registre, les migrations connues sont ignorées après contrôle
  de leurs empreintes. Des contrôles de présence et de privilèges complètent
  la vérification à l’ouverture des connexions applicatives. Les sommes de
  contrôle des migrations ne détectent pas toute modification manuelle ultérieure.

Les index concurrents sont indépendants du rollback SQL. Une réparation
peut subsister si le contrôle final refuse la base. Un index invalide connu
est reconstruit au prochain lancement. Un écart hors de cette liste doit
faire l’objet d’une analyse sur copie. Ne pas forcer de ligne dans le registre.

## Passage de 008 à 009

Pour une base en 008, aucune capture de catalogue ni nouvelle variable n’est nécessaire. Conserver la clé de hachage téléphonique. Vérifier les modes et les preuves avant et après la migration. Déployer l’API avant le dashboard et mettre à jour le [contrat des sessions](../api/admin-permissions.md). Les enrôlements supplémentaires déjà commencés sans identifiant de session doivent être relancés.

Pour répéter le passage sur une archive synthétique avec un mélange de modes strict et compatible, fournir au script l’image contenant le migrateur 008 après les deux images cibles. Les trois valeurs sont des identifiants locaux d’images.

```bash
sudo bash scripts/verify-migration-copy.sh --fixture-v8 "$PG" "$API" "$API_008"
```

## Répétition locale sur une sauvegarde existante

Utiliser une machine de test autorisée, avec Docker local sur disque chiffré.
Prévoir la place pour la base décompressée, ses index et son journal WAL.
Avant 007, placer à côté de l’archive le [fichier compagnon](legal-catalog.md)
du catalogue de l’ancienne API. Pour `avant-migration.dump`, utiliser
`avant-migration.dump.legal.json`. Le catalogue doit correspondre à la sauvegarde.
Choisir une archive de confiance `pg_dump -Fc` complète, avec propriétaires et
droits, sans registre ou avec une version comprise entre 004 et 016. Conserver cette archive hors du dépôt et du
contexte de build. Ne pas copier le fichier `.env` de production.
Si `phone_blocklist_control` contient déjà une empreinte, disposer de la
`PHONE_HASH_KEY` d’origine via le coffre de sauvegarde sur une machine
autorisée à la manipuler. Saisir uniquement sa valeur dans l’invite masquée
du script, sans guillemets. La clé est transmise sur l’entrée standard
du conteneur de migration. Ne jamais la mettre dans une commande, un fichier
de test, les journaux ou la conversation. Sans cette clé, interrompre le test
plutôt que de modifier ou de supprimer l’empreinte.

Depuis la racine du dépôt cible, dans le même terminal Bash, exécuter chaque
étape après réussite de la précédente. Les images ne sont pas taguées.

```bash
LOCAL=(sudo docker --host unix:///var/run/docker.sock)
PG=$("${LOCAL[@]}" build --quiet docker/postgres)
API=$("${LOCAL[@]}" build --quiet .)
sudo bash scripts/verify-migration-copy.sh --fixture "$PG" "$API"

DUMP="$HOME/histae-backups/avant-migration.dump"
test -s "$DUMP" && sudo bash scripts/verify-migration-copy.sh "$DUMP" "$PG" "$API"
```

Le [script](../../scripts/verify-migration-copy.sh) crée un PostgreSQL sans
réseau externe ni port publié. Le migrateur partage uniquement son réseau
isolé. Les identifiants de connexion PostgreSQL sont temporaires. Aucun worker, fournisseur ou service
applicatif n’est lancé. Le premier essai génère une archive fictive contenant
un accord historique. Le second lit l’archive indiquée, sans la modifier.

La restauration transactionnelle conserve les propriétaires et ACL. Le script
contrôle le niveau du registre quand il existe, vérifie le propriétaire de `user_account`,
compare les comptages des tables historiques avant et après chacun des deux
passages, puis contrôle versions, empreintes, dates du registre, triggers et
absence de preuve explicite fabriquée. Si le contrôle des numéros ne comportait
aucune empreinte, la seule variation attendue est son initialisation à une
ligne avec une clé aléatoire sur la copie jetable. Les comptages ne comparent pas chaque
valeur métier. Le test ne valide ni le stockage objet ni les accès TLS réels.
Le script compare l’empreinte de tous les événements de consentement dans l’ordre,
y compris les retraits. Avant 003, il tient compte de l’ajout de la colonne
`document_confirmed` avec la valeur `false`. Sur une archive versionnée, il vérifie
aussi les anciennes lignes du registre, les publications et le nombre de révisions. Pour simuler
l’évolution depuis 006, 005 ou 004, fournir également l’identifiant complet d’une image
locale de confiance contenant le migrateur source, dans `API_V6`, `API_V5` ou `API_V4` selon le cas.

```bash
sudo bash scripts/verify-migration-copy.sh --fixture-v6 "$PG" "$API" "$API_V6"
sudo bash scripts/verify-migration-copy.sh --fixture-v5 "$PG" "$API" "$API_V5"
sudo bash scripts/verify-migration-copy.sh --fixture-v4 "$PG" "$API" "$API_V4"
```

Le conteneur temporaire et son volume anonyme sont supprimés à la sortie.
Après une interruption brutale de l’hôte, vérifier leur suppression à partir
de l’identifiant affiché. En cas d’écart, interrompre la livraison.

## Recette puis livraison

Répéter cette procédure en staging avant toute fenêtre de production.
Le script précédent détruit sa copie jetable. Pour tester les services,
restaurer une autre copie isolée. Un succès sur les fixtures ne valide pas
une sauvegarde réelle.

1. Relever les images par empreinte, le registre, les extensions PostgreSQL 18/PostGIS, les rôles et les quatre éditions validées. Prévoir espace, délai et responsables de reprise. Identifier la [procédure correspondant à la version source](legal-catalog.md).
2. Sauvegarder la base avec propriétaires et droits, les objets privés et les clés associées. Chiffrer hors hôte et consigner les sommes de contrôle. Voir [sauvegarde et restauration](database.md#sauvegarde-et-restauration).
3. Vérifier les sommes et le catalogue par `pg_restore --list`, puis tester une restauration complète avec le script ci-dessus. La liste seule ne prouve pas la restaurabilité.
4. Restaurer en staging avec les rôles d’origine et les mêmes extensions. Bloquer les sorties vers les fournisseurs, désactiver les tâches et utiliser des comptes de recette.
5. Uniquement pour une base antérieure à 007, capturer les éditions avec le [catalogue historique](legal-catalog.md#sauvegardes-antérieures-à-007). Suspendre les écritures, l’ancienne API, les workers et tâches planifiées. En production, prendre une sauvegarde finale après cette suspension. Exécuter le migrateur cible sous `histae_migrate` avec la capture pour le premier passage en 007, puis une seconde fois en staging. Mesurer attente des verrous et durée.
6. Contrôler le registre et les triggers avec les requêtes ci-dessous. Attendre les versions 1 et 3 à 13, les mêmes empreintes historiques, puis un registre identique au second passage. `processed_count=1` indique une installation initiale, 0 une adoption ou une mise à niveau.
7. Comparer les comptages, les preuves témoins et les droits des rôles. Contrôler également les objets référencés. Ne jamais lancer les tests destructifs de schéma sur cette copie ni sur la base de production.
8. Vérifier la reprise des quatre éditions et des modes stricts. Comparer les versions et traductions réellement proposées par chaque instance. Ne pas supposer que les lignes préexistantes, potentiellement créées par un premier accord en 003, ont été approuvées.
9. Démarrer l’API cible sans trafic public, puis son worker compatible. Garder les tâches et sorties réelles coupées en staging. Une ancienne version pourrait mal interpréter les invalidations.
10. En staging, tester sur comptes fictifs les contrats de consentement valide, conflit 409, retrait, pagination, reconnexion SSE et relecture des droits. En production, limiter le contrôle à des lectures autorisées et aux sondes.
11. Contrôler `/health/live`, `/health/ready`, les métriques du relais Valkey, les délais de file et les échecs définitifs. Réouvrir le trafic et reprendre les tâches seulement si les contrôles sont conformes.
12. Arrêter en cas d’écart de schéma, empreinte, droits, preuves, éditions, délai excessif ou échec de sonde. Garder le trafic fermé. Comparer le catalogue historique à `db/baseline_catalog.sql` avant 003 sur une copie avec `SET search_path=public,pg_catalog`. Ne jamais forcer le registre.
13. Avant commit, corriger la cause et relancer après inspection des index. Après commit, privilégier un correctif en avant. Si une restauration s’impose, conserver l’état en échec, restaurer sur une cible séparée et réconcilier achats, effacements et objets depuis la sauvegarde. Répéter les contrôles avant bascule. Aucun retour arrière automatique.

```sql
SELECT version, checksum, applied_at FROM public.histae_migration ORDER BY version;
SELECT tgfoid::regprocedure, count(*) FROM pg_trigger
WHERE tgenabled='O' AND tgfoid IN (
 'public.fct_invalidate_conversations()'::regprocedure,
 'public.fct_invalidate_subscription()'::regprocedure,
 'public.fct_mark_realtime_loss()'::regprocedure)
GROUP BY tgfoid; -- respectivement 5, 3 et 1
SELECT consent_type,document_version,document_date,require_explicit
FROM public.legal_publication ORDER BY consent_type;
```

## Correction d’une référence de validation

Déployer l’API avant le dashboard.
La correction se fait depuis **Documents légaux → Modifier la référence**.
Les publications conservent leur référence d’origine. Pour vérifier le journal
en tant que propriétaire de la base, utiliser la requête suivante.

```sql
SELECT consent_type, document_version, previous_reference, review_reference,
       changed_at, changed_by
FROM public.legal_review_reference_history
ORDER BY changed_at DESC, id DESC;
```

## Publications et mode strict

Voir [la migration et la publication depuis le dashboard](legal-catalog.md).
Depuis 009, utiliser [le changement de mode audité](../api/admin-permissions.md) après [recette des clients](../api/mobile-transition.md). Un changement direct en SQL contournerait le journal. Le défaut strict concerne uniquement les nouvelles lignes. La migration et les republications conservent les modes existants. Une modification de mode laisse intactes les éditions et les preuves.

Pour contrôler l’historique sous le rôle propriétaire, consulter les publications effectives.

```sql
SELECT consent_type,previous_version,document_version,document_date,review_reference,published_by,published_at
FROM public.legal_publication_history WHERE published_at IS NOT NULL ORDER BY published_at DESC;
```

Une réservation historique a un horodatage nul. Une première publication depuis
le dashboard a un horodatage, une référence et une version précédente nulle.
Les publications importées de 006 peuvent avoir une référence nulle.


## Adoption des versions 010 et 011

Pour tester depuis 009 avec un profil historique dont le sexe est absent, reprendre les identifiants locaux des images PostgreSQL et API cible du guide ci-dessus. Fournir en dernier l’image contenant le migrateur 009. La copie de test vérifie les valeurs, le verrouillage, la révision, les preuves et la stabilité au second passage.

```bash
sudo bash scripts/verify-migration-copy.sh --fixture-v9 "$PG" "$API" "$API_009"
```

Utiliser le migrateur normal sur une copie de la sauvegarde. La version 010 verrouille
par prudence les profils historiques (y compris les champs sexe nuls) et ajoute une
révision d’identité opaque. Les nouveaux profils dont le sexe est absent restent
éligibles à une première saisie. La version 011 installe le registre des traductions
archivées et impose leur présence pour toute nouvelle publication. Les preuves et
les modes de consentement précédents sont conservés.

Avant la bascule, contrôler les comptages, les valeurs historiques, les empreintes des
preuves et le registre de migrations. Répéter la migration sur base vide et sur la
copie. En cas de retour arrière après publication, suspendre les écritures, identifier
les nouvelles opérations à préserver et restaurer la sauvegarde complète avec les images
compatibles. Une ancienne API ne doit pas servir un nouveau catalogue archivé avec des
URL génériques. Toute restauration entraînant la perte de nouvelles preuves ou opérations
nécessite un traitement et une validation explicites.
