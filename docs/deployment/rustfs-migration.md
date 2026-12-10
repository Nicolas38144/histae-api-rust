# Migrer le bucket SeaweedFS vers RustFS

En production, conserver le domaine S3, le nom du bucket et les deux clés
`OBJECT_STORAGE_ACCESS_KEY` et `OBJECT_STORAGE_SECRET_KEY`. Les références en PostgreSQL sont
des clés d’objets. RustFS démarre sur un volume distinct et les deux passerelles Caddy gardent
leurs certificats existants. Les [identifiants racine](production-secrets.md#initialiser-le-bucket-privé)
sont créés séparément dans `.secrets/rustfs/`.

## Avant la bascule

- Conserver la référence Git du déploiement SeaweedFS et une sauvegarde exploitable du bucket.
- Mettre à jour `histae-api-rust` et `histae-scripts`. Garder le conteneur SeaweedFS actuel démarré.
- Prévoir un créneau pour la copie et la relecture. Le script suspend les écritures des photos
  en arrêtant l’API, le worker et la passerelle d’écriture. Il tient le même verrou que
  `run-maintenance.sh`. Suspendre aussi les éventuels jobs lancés directement en dehors de ce script.

## Copier, vérifier et basculer

Depuis `histae-api-rust` sur l’hôte de production, avec l’image API déjà déployée :

```bash
sudo bash scripts/migrate-seaweedfs-to-rustfs.sh --production
```

Le script prépare le bucket privé et copie les objets avec leurs métadonnées via un lecteur
SeaweedFS provisoire. Son identité peut uniquement lister et lire le bucket source. Le lecteur
est isolé sur l’hôte et retiré après la copie. `rclone check --download` compare la liste des clés
et le contenu des deux copies. Les passerelles changent de backend après cette vérification.
Le contrôle `storage-init` passe par la passerelle interne TLS avant le redémarrage de l’API.
Le volume SeaweedFS et son conteneur arrêté sont conservés.

Contrôler l’accès via Cloudflare, puis lire, remplacer et retirer une photo d’un compte de test.

```bash
curl -fsS --max-time 10 -o /dev/null -w 'HTTP %{http_code}\n' \
  https://api.histae.com/api/legal/documents
```

Attendre `HTTP 200` et vérifier qu’une URL photo autorisée expire après 60 secondes. Effectuer
une sauvegarde RustFS et vérifier sa restauration avant de retirer la sauvegarde ou le volume précédent.

## Reprise et retour arrière

Avant la permutation des passerelles, un échec rétablit les services qui tournaient sur SeaweedFS.
La copie est réessayable. Une divergence de clés empêche la bascule. Examiner le volume cible
avant de reprendre si des suppressions sont intervenues dans le bucket source entre deux tentatives.

Après la permutation, conserver les deux volumes et arrêter les consommateurs avant toute reprise.
Pour un retour avant les premières écritures dans RustFS, reprendre le précédent déploiement avec
son `.env` et ses secrets, démarrer l’ancien conteneur SeaweedFS et recréer ses passerelles.
Une fois des photos écrites ou supprimées dans RustFS, réconcilier et vérifier les objets et
la base avant de remettre SeaweedFS en service.
