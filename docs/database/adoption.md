# Adoption de l’historique PostgreSQL

## Ce que le migrateur vérifie

Le verrou consultatif de session 86302003 couvre la détection, les réparations et la validation.
Le registre `public.histae_migration` contient la version, le SHA-256 du SQL et la date d’application.

- Sur base vide, le migrateur installe le [socle consolidé](database.md) avec
  `histae.seed_fake_users=off`. Il vérifie les empreintes des colonnes, contraintes, index,
  fonctions de `public` hors extensions, triggers et vues, les extensions, les plans et les
  privilèges sensibles. [baseline_catalog.sql](../../db/baseline_catalog.sql) inclut aussi
  `effective_subscription_at`, `legal_content_valid` et `legal_content_version`. Le migrateur
  inscrit une ligne 017 avec l’empreinte du SQL d’installation dans la même transaction.
- Sur base 016, il accepte la ligne consolidée ou les 15 empreintes originales (1 puis 3 à 16).
  Il conserve les dates et empreintes et ajoute la ligne 017 avec le SHA-256 du SQL de
  mise à niveau, y compris les fonctions et triggers partagés avec l’installation.
- En 017, le migrateur exige l’empreinte correspondant à la séquence complète, sans rejouer
  la migration. Toute autre séquence, une empreinte modifiée ou l’absence de registre sur
  une base peuplée bloquent la migration avant réparation des index. Le contrôle final
  vérifie notamment les contraintes validées et les déclencheurs actifs.
- Sur une ancienne installation, utiliser d’abord le migrateur et les guides de la révision
  `40423d8` sur une copie isolée pour atteindre 016. Conserver les clés, les rôles et, avant
  007, le [catalogue historique](legal-catalog.md#sauvegardes-antérieures-à-007).
  Vérifier la copie et sa sauvegarde avant de passer au migrateur consolidé.
  Un ancien migrateur ne reconnaît pas le registre à une ligne des installations neuves.

Les index concurrents sont indépendants du rollback SQL. Une réparation peut subsister si le
contrôle final échoue. Les empreintes du registre ne détectent pas toutes les modifications
manuelles du schéma. Ne jamais forcer de ligne dans le registre.

## Préparer la migration 017

### Script de production

Le [script 017](../../scripts/migrate-production-017.sh) cible la pile Compose locale
`histae-api-production` avec un seul conteneur actif par service PostgreSQL, API et
outbox. Il utilise le dépôt déjà livré. Récupérer la révision validée avant de le lancer.
Prévoir un terminal interactif, Docker Compose, systemd, Bash, jq, flock et OpenSSL.
Suspendre les autres déploiements et les écritures externes à cette pile.

Depuis la racine du dépôt, le contrôle seul est facultatif. Il constitue aussi la première
étape du mode `--apply`. Sans option, le script effectue uniquement ce contrôle.

```bash
sudo bash scripts/migrate-production-017.sh --check-only
```

Pour effectuer la bascule, choisir une fenêtre de maintenance. Utiliser un disque
chiffré disposant de la place pour deux archives, une restauration Docker et la compilation.
Les archives restent dans un répertoire privé sous `$HOME/histae-backups` du compte
d’exécution. Pour un autre emplacement, ajouter `env HISTAE_BACKUP_DIR=/chemin/prive`
entre `sudo` et `bash`. Avec la pile sans supervision intégrée, ajouter
`--without-observability` aux commandes.

```bash
sudo bash scripts/migrate-production-017.sh --apply
```

1. Le script exige un registre 016 reconnu et huit compteurs nuls. En 017, il vérifie
   les données, les 13 contraintes et les quatre déclencheurs, puis quitte sans déployer.
2. Il construit l’image et lance la [répétition sur une copie](#répétition-locale-sur-une-sauvegarde-existante).
   Si une empreinte téléphonique existe, saisir la `PHONE_HASH_KEY` d’origine uniquement
   à l’invite masquée. Les services restent actifs pendant cette étape.
3. Il prend le verrou partagé avec les scripts Histae, suspend les timers actifs de
   maintenance et de synchronisation téléphonique, puis arrête l’API et le worker.
   Il sauvegarde `before-017.dump`, vérifie l’archive et répète le contrôle d’intégrité.
4. Il exécute deux fois le migrateur testé, contrôle le registre, les contraintes,
   les déclencheurs et les données. Il conserve les anciennes images sous des tags locaux
   de reprise et associe l’image vérifiée au tag local configuré par `HISTAE_API_IMAGE`.
   Utiliser un tag de livraison, les références verrouillées par digest sont refusées.
   Aucun changement du fichier `.env` ni envoi au registre distant.
5. Il lance l’API et le worker, contrôle leur image, la disponibilité interne de l’API et
   les quatre documents juridiques, puis relance les seuls timers précédemment actifs.
   Conserver une copie chiffrée hors hôte de la sauvegarde et des clés associées.

**En cas d’échec**, le script quitte avec un code non nul. Avant le premier appel au
migrateur de production, il tente de relancer les anciens conteneurs et timers qu’il
a arrêtés. Dès le premier appel, il ne restaure aucune donnée et ne relance pas les
timers en cas d’erreur. Vérifier le registre, les conteneurs et les fichiers du dossier
affiché, notamment `timers`, `api.id` et les références `*.old-image`. Un échec HTTP peut
survenir après le redémarrage. Suivre la [procédure de reprise](#recette-puis-livraison)
avant de rouvrir le trafic. Relancer le script en 017 ne termine pas un déploiement interrompu.

### Contrôle SQL manuel

Sur une copie 016 isolée, avec la connexion `psql` du rôle de migration déjà configurée,
lancer le [contrôle en lecture seule](../../scripts/check-postgres-integrity.sql).

```bash
psql -X -v ON_ERROR_STOP=1 -f scripts/check-postgres-integrity.sql
```

Les huit compteurs doivent être à zéro. Cette requête lit notamment les messages et les
matchs. Elle ne renvoie ni contenu ni identifiant. En cas d’écart, examiner la cause et
valider la correction avec le responsable des données avant de reprendre.

Répéter la migration sur la copie pour mesurer la durée et l’espace disque. Planifier
l’arrêt des écritures de l’API et des workers. Les `ALTER TABLE` peuvent bloquer aussi les
lectures jusqu’au commit. Le migrateur verrouille les tables filles du match pendant leur
contrôle, construit trois index uniques et valide les contraintes dans la transaction.
Un conflit de verrou de plus de cinq secondes peut interrompre l’opération.
Une incohérence annule le lot 017, sans correction automatique. Après vérification
de la sauvegarde, utiliser exclusivement `db-migrate`, puis contrôler le registre et
répéter la commande avant de redémarrer les services.

Pour une évolution ultérieure, préserver les octets déjà enregistrés, y compris les
sections partagées de 002 et 003, et tester les trois parcours d’installation.

## Historique du socle 016

Les noms ci-dessous désignent les fichiers de la révision `40423d8`.
Le bootstrap administratif et le script de suppression restent hors du socle.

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
| 14 | [Maintenance](../../db/003_function_postgres.sql), échecs partiels et planification par boutique. |
| 15 | [Rétention et photos](../../db/003_function_postgres.sql), verrouillage des décisions expirées et reprise des envois après erreur de stockage. |
| 16 | [Verrous de rétention](../../db/003_function_postgres.sql) pour les abonnements et les marqueurs de bannissement. |

## Répétition locale sur une sauvegarde existante

Utiliser une machine de test autorisée, avec Docker local sur disque chiffré.
Prévoir la place pour la base décompressée, ses index et son journal WAL.
Choisir une archive de confiance `pg_dump -Fc` complète en version 016 ou 017, avec propriétaires,
droits et registre. Conserver cette archive hors du dépôt et du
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
contrôle le niveau du registre, vérifie le propriétaire de `user_account`,
exécute le contrôle d’intégrité avant toute mise à niveau de 016,
compare les comptages des tables historiques avant et après chacun des deux
passages, puis contrôle versions, empreintes, dates du registre, triggers et
absence de preuve explicite fabriquée. Si le contrôle des numéros ne comportait
aucune empreinte, la seule variation attendue est son initialisation à une
ligne avec une clé aléatoire sur la copie jetable. Les comptages ne comparent pas chaque
valeur métier. Le test ne valide ni le stockage objet ni les accès TLS réels.
Le script compare l’empreinte de tous les événements de consentement dans l’ordre,
y compris les retraits. Il vérifie les anciennes lignes du registre, les publications et le
nombre de révisions. Pour tester une archive issue de l’ancien migrateur 016, fournir en
dernier l’identifiant local de l’image construite à partir de `40423d8` (historique) ou `581cf33` (consolidée).

```bash
sudo bash scripts/verify-migration-copy.sh --fixture-v16 "$PG" "$API" "$API_016"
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
5. Suspendre les écritures, l’ancienne API, les workers et les tâches planifiées. Prendre une sauvegarde finale. Lancer le migrateur cible sous `histae_migrate`, puis une seconde fois en staging.
6. Contrôler le registre et les triggers avec les requêtes ci-dessous. Le registre doit rester identique aux deux passages. `processed_count=1` indique une installation initiale, 0 une base existante.
7. Comparer les comptages, les preuves témoins et les droits des rôles. Contrôler également les objets référencés. Ne jamais lancer les tests destructifs de schéma sur cette copie ni sur la base de production.
8. Vérifier la reprise des quatre éditions et des modes stricts. Comparer les versions et traductions réellement proposées par chaque instance. Ne pas supposer que les lignes préexistantes, potentiellement créées par un premier accord en 003, ont été approuvées.
9. Démarrer l’API cible sans trafic public, puis son worker compatible. Garder les tâches et sorties réelles coupées en staging. Une ancienne version pourrait mal interpréter les invalidations.
10. En staging, tester sur comptes fictifs les contrats de consentement valide, conflit 409, retrait, pagination, reconnexion SSE et relecture des droits. En production, limiter le contrôle à des lectures autorisées et aux sondes.
11. Contrôler `/health/live`, `/health/ready`, les métriques du relais Valkey, les délais de file et les échecs définitifs. Réouvrir le trafic et reprendre les tâches seulement si les contrôles sont conformes.
12. Arrêter en cas d’écart de schéma, empreinte, droits, preuves, éditions, délai excessif ou échec de sonde. Garder le trafic fermé. Ne jamais forcer le registre.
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

Ces changements relèvent du migrateur historique de la révision `40423d8`. La version 010 verrouille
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
