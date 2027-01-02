# Initialisation et déploiement PostgreSQL

## Ce que le migrateur vérifie

Le service Compose `migrate` exécute `db-migrate` sous le rôle `histae_migrate`.
Un verrou consultatif de session sérialise les exécutions. Le schéma consolidé
dans [db](database.md) contient directement les règles de la dernière version.

- Sur une base vide, l’installation assemble les objets dans l’ordre des dépendances,
  charge les données initiales sans comptes fictifs, puis compare les six empreintes de
  [baseline_catalog.sql](../../db/baseline_catalog.sql) dans la même transaction.
- Sur une base existante, elle vérifie directement les objets, les permissions et les
  déclencheurs attendus avant de réparer les index manquants ou invalides.
  Les réparations concurrentes d’index peuvent subsister en cas d’échec ultérieur.
- Sur une ancienne installation 017, elle retire automatiquement l’ancienne table
  de suivi si ses colonnes et l’empreinte de son historique correspondent à l’un des
  trois formats livrés. Cette suppression est transactionnelle et sans cascade.
  La sauvegarde antérieure reste la source des dates et empreintes de cette installation.
  Un historique inconnu ou un schéma incomplet bloque l’opération.

### Installations antérieures

Pour une base 016, terminer d’abord le passage à 017 avec le script et les sources de
la révision `9aa82e9` sur une copie isolée puis pendant une fenêtre de maintenance.
Le nouveau déploiement vérifie les contraintes déjà installées. Il ne rejoue pas le SQL de 017.
Pour une base plus ancienne, utiliser d’abord la révision `40423d8` pour atteindre 016
et suivre les précautions du [catalogue](legal-catalog.md#sauvegardes-antérieures-à-007).
Ne jamais forcer ni supprimer manuellement un historique pour contourner un refus.

## Script de production

[deploy-production.sh](../../scripts/deploy-production.sh) utilise le projet Compose local
`histae-api-production` avec un conteneur PostgreSQL, une API et un worker outbox actifs.
Prévoir Docker Compose, Bash, systemd, jq, flock, OpenSSL et un terminal interactif.
Depuis le dépôt livré, effectuer un contrôle en lecture seule ou lancer le déploiement.
Le mode par défaut vérifie uniquement les huit compteurs, les 13 contraintes et les quatre déclencheurs.

```bash
sudo bash scripts/deploy-production.sh --check-only
sudo bash scripts/deploy-production.sh --apply
```

Ajouter `--without-observability` si la supervision intégrée est absente.
Prévoir une fenêtre sans autres déploiements ni écritures externes. Utiliser un disque
chiffré disposant de la place pour deux archives, une restauration Docker et la compilation.
Le dossier privé est créé sous `$HOME/histae-backups` du compte d’exécution.
Pour choisir un autre emplacement, ajouter `env HISTAE_BACKUP_DIR=/chemin/prive`
entre `sudo` et `bash`.

1. Le [contrôle d’intégrité](../../scripts/check-postgres-integrity.sql) doit renvoyer huit
   compteurs nuls. Une erreur SQL ou un résultat incomplet bloque l’opération.
2. Le script prépare les permissions des fichiers publics de Caddy et valide la passerelle
   interne et son certificat avant la coupure. Il construit l’image et répète l’installation sur une copie isolée.
   Saisir la `PHONE_HASH_KEY` d’origine uniquement à l’invite masquée si elle est demandée.
3. Sous le verrou de maintenance, il suspend les timers actifs et arrête l’API et le worker.
   Il crée `before-deploy.dump`, vérifie l’archive et répète le contrôle d’intégrité.
4. Il exécute deux fois le migrateur testé et compare les empreintes des objets entre les passages.
   Il conserve les anciennes images sous des tags locaux et associe la nouvelle image au tag
   de livraison configuré par `HISTAE_API_IMAGE`. Le script refuse les références par digest.
5. Il recrée `storage-internal` et, sauf avec `--without-observability`, `grafana`.
   Il attend leur disponibilité sans recréer leurs dépendances, puis relance l’API et le worker
   et contrôle leurs images.
6. Les [contrôles de production](../../scripts/production-services.sh) vérifient l’accès au bucket,
   le refus des lectures anonymes de photos, les routes de santé et les quatre publications juridiques.
   Avec supervision, ils vérifient la base de Grafana et attendent une nouvelle collecte
   réussie de l’API par Prometheus. Les services permanents doivent être sains et le worker actif.
   Le script relance les timers précédemment actifs seulement après ces vérifications.
   Conserver une copie chiffrée hors hôte de la sauvegarde et des clés associées.

## Répétition locale sur une sauvegarde existante

Sur une machine de recette autorisée, avec Docker local et une archive de confiance
`pg_dump -Fc` complète conservant propriétaires et droits, utiliser le
[script de restauration](../../scripts/verify-migration-copy.sh). Les images sont
désignées par leurs identifiants complets. La première commande de vérification
utilise une archive fictive. La seconde utilise le chemin fourni dans `DUMP`.

```bash
PG=$(sudo docker build --quiet docker/postgres)
API=$(sudo docker build --quiet .)
sudo bash scripts/verify-migration-copy.sh --fixture "$PG" "$API"
sudo bash scripts/verify-migration-copy.sh "$DUMP" "$PG" "$API"
```

Le PostgreSQL jetable reste sans accès réseau externe. La restauration transactionnelle
et les deux passages contrôlent les comptages, les preuves, les publications, les
brouillons et la stabilité du schéma. Les objets privés et le TLS réel restent à vérifier séparément.

## Recette puis livraison

En cas d’échec avant le premier appel au migrateur de production, le script tente de
relancer les conteneurs et timers précédemment arrêtés. Dès le premier appel, vérifier
l’état des services, le schéma et les sauvegardes dans le répertoire affiché avant toute
reprise. Un échec HTTP peut survenir après le redémarrage. Le script ne restaure aucune donnée.
Une ancienne image qui exige la table de suivi nécessite une sauvegarde compatible.
Réconcilier toute nouvelle écriture avant une restauration. Vérifier les sessions, les
droits, les publications et les [contrôles de livraison](../deployment/integration.md#vérifier-la-livraison).

## Correction d’une référence de validation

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

Voir [la procédure de publication](legal-catalog.md).
Depuis 009, utiliser [le changement de mode audité](../api/admin-permissions.md) après [recette des clients](../api/mobile-transition.md). Un changement direct en SQL contournerait le journal. Le défaut strict concerne uniquement les nouvelles lignes. La migration et les republications conservent les modes existants. Une modification de mode laisse intactes les éditions et les preuves.

Pour contrôler l’historique sous le rôle propriétaire, consulter les publications effectives.

```sql
SELECT consent_type,previous_version,document_version,document_date,review_reference,published_by,published_at
FROM public.legal_publication_history WHERE published_at IS NOT NULL ORDER BY published_at DESC;
```

Une réservation historique a un horodatage nul. Une première publication depuis
l’API a un horodatage, une référence et une version précédente nulle.
Les publications importées de 006 peuvent avoir une référence nulle.
