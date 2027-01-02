# Initialisation et déploiement PostgreSQL

## Ce que le migrateur vérifie

Le service Compose `migrate` exécute `db-migrate` sous le rôle `histae_migrate`.
Un verrou consultatif de session sérialise les exécutions. Le schéma consolidé
dans [db](database.md) contient directement les règles de la dernière version.

- Sur une base vide, l’installation assemble les objets dans l’ordre des dépendances,
  charge les données initiales sans comptes fictifs, puis compare les six empreintes de
  [baseline_catalog.sql](../../db/baseline_catalog.sql) dans la même transaction.
- Sur une base 016 reconnue, il applique les règles de la 017 dans une transaction.
  Les contraintes PostgreSQL valident les lignes existantes. Le contrôle des participants
  s’effectue sous verrou avant la pose des déclencheurs. Aucune ligne métier n’est corrigée.
- Sur une base 016 ou 017, il retire l’ancien registre dans la même transaction, après
  vérification du schéma, des permissions, des 13 contraintes et des quatre déclencheurs.
  Une erreur avant validation de la transaction conserve le registre et le schéma initial.
- Sur une base existante, la réparation concurrente des index vient ensuite, toujours sous
  verrou consultatif. Si elle échoue, la transaction précédente reste validée.
  Relancer le migrateur après diagnostic pour terminer la réparation.

### Installations antérieures

Le [contrôle de l’historique](../../src/infra/migrations/history.sql) reconnaît deux formats
016 (15 lignes historiques ou une ligne consolidée) et trois formats 017. Le migrateur
répète ce contrôle sous verrou avant toute modification. Un registre inconnu, tronqué ou
altéré bloque la reprise. Un schéma sans registre doit déjà être à jour.

Pour reprendre après un échec en 016, mettre à jour le code et reconstruire l’image.
Prévoir une fenêtre sans écritures. Les [fonctions de déploiement](../../scripts/production-services.sh)
permettent de contrôler les huit compteurs et de sauvegarder une base avec registre même
si l’API et le worker sont arrêtés. La sauvegarde privée contient les dates et les empreintes
qui disparaîtront du registre. Vérifier la place disponible sur un disque chiffré.
Conserver l’archive et son fichier SHA-256 hors du dépôt.

Pour une base plus ancienne, utiliser d’abord la révision `40423d8` pour atteindre 016
et suivre les précautions du [catalogue](legal-catalog.md#sauvegardes-antérieures-à-007).
Ne jamais forcer ni supprimer manuellement un historique pour contourner un refus.

## Script de production

[deploy-production.sh](../../scripts/deploy-production.sh) utilise le projet Compose local
`histae-api-production` avec un conteneur PostgreSQL, une API et un worker outbox actifs.
Prévoir Docker Compose, Bash, systemd, jq, flock, OpenSSL et un terminal interactif.
Depuis le dépôt livré, effectuer un contrôle en lecture seule ou lancer le déploiement.
Le mode par défaut contrôle les huit compteurs et l’historique. Il vérifie aussi les
13 contraintes et les quatre déclencheurs, sauf sur une 016 reconnue où ce contrôle
est différé jusqu’à la mise à niveau. Le mode de contrôle seul ne migre aucune donnée.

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
