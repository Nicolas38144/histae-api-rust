# Développement local

Prévoir Docker avec le plugin Compose, Python 3 et les utilitaires `curl`, `jq` et `openssl`.
Sur Debian 13, le script [install-debian-13.sh](../../scripts/install-debian-13.sh) installe les
outils Docker et de compilation avec un compte disposant de `sudo`. Le
[toolchain](../../rust-toolchain.toml) fixe Rust 1.100.0 et les composants de développement.

```bash
bash scripts/install-debian-13.sh
source "$HOME/.profile"
```

Les anciennes versions de l’installateur imposaient une version de Rust au dossier du dépôt.
Le script retire désormais ce réglage local. Pour mettre à jour uniquement Rust après un pull,
exécuter ces commandes à la racine du dépôt avec le compte de développement.

```bash
rustup override unset
rustup toolchain install --no-self-update
rustup show active-toolchain
```

La dernière commande doit indiquer `rust-toolchain.toml`. Si elle mentionne la variable
`RUSTUP_TOOLCHAIN`, exécuter `unset RUSTUP_TOOLCHAIN` dans ce terminal puis relancer les commandes.

Le build Rust natif nécessite aussi les outils C et Perl pour OpenSSL. Le codec photo
utilise Node et Sharp. Une image Docker inclut son runtime et les dépendances verrouillées.
La feature `webauthn-probe` est activée par défaut. L’API complète exige cette feature.

## Démarrer avec Compose

Créer `.env` à partir de la [configuration locale](configuration.md#configuration-locale-minimale).
Puis préparer les rôles et les secrets de supervision.

```bash
python3 scripts/prepare-postgres-roles-env.py .env
bash scripts/prepare-observability-secrets.sh
DEV=(sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml)
"${DEV[@]}" up -d --build --wait
bash scripts/smoke-api.sh
```

Pour une base existante antérieure à 014, préparer `POSTGRES_MAINTENANCE_PASSWORD`
avec le script ci-dessus et [activer le rôle de maintenance](../database/postgres-roles.md#réappliquer-les-droits-sur-un-volume-existant)
avec `DEV` après recréation du conteneur PostgreSQL. Conserver le volume. Ce mot de passe est
nécessaire pour lancer la tâche `maintenance` du profil `jobs`.
Le projet Compose s’appelle `histae-rust-dev`. Les services sont compilés dans les images.
Relancer `up -d --build --wait` après une modification de code. Le smoke test couvre les routes
de santé, la validation HTTP et les contrôles d’accès sur loopback.
Lors du passage au service `valkey`, arrêter l’ancien conteneur `histae-rust-dev-redis-1` s’il
occupe encore le port hôte `6379`.
Pour une ancienne pile, [vérifier la version puis migrer](../database/legal-catalog.md)
avant de recréer les services, en adaptant les fichiers Compose à DEV.
Sur base vierge, publier les quatre documents dans le dashboard avant les premiers
accords et avant le chargement des utilisateurs synthétiques.

### Raccorder les clients

```bash
curl -fsS http://127.0.0.1:8080/health/ready
curl -fsS -H 'Accept-Language: fr' http://127.0.0.1:8080/api/legal/documents | jq '.documents | length'
```

Le premier appel vérifie la disponibilité technique. Le second doit renvoyer `4` après les premières
publications. En cas de `503 legal_documents_unavailable`, vérifier le [catalogue](../database/legal-catalog.md)
avant de relancer une inscription. Voir [Postman](../../postman/README.md) pour explorer les requêtes
et les [repères par client](../deployment/integration.md#repères-par-client) pour choisir les origines.

Si Sweego est activé pour un essai d’OTP, exécuter au préalable le
[premier import des numéros publics](../features/phone-blocklist.md#installation-et-mise-à-jour).
Le mode `SMS_PROVIDER=disabled` convient au démarrage et aux tests qui simulent le fournisseur.

## Compiler et exécuter Rust sur l’hôte

```bash
DEV=(sudo docker compose --env-file .env -f compose.yaml -f compose.dev.yaml)
"${DEV[@]}" up -d --build --wait postgres valkey rustfs
"${DEV[@]}" run --rm --no-deps rustfs-init
pnpm --dir tools/photo-codec install --frozen-lockfile
"${DEV[@]}" run --rm --no-deps migrate
MAINTENANCE_MODE=disabled cargo run --locked --bin api
```

Arrêter les conteneurs `api` et `outbox-worker` s’ils tournent déjà. Démarrer
`MAINTENANCE_MODE=worker cargo run --locked --bin outbox` dans un autre terminal pour exécuter
les effets asynchrones. Pour une passe de maintenance avec son rôle dédié,
utiliser `"${DEV[@]}" --profile jobs run --rm --no-deps maintenance` après compilation de l’image.
L’API native lit les coordonnées hôte de `.env`, par exemple `POSTGRES_PORT=5433` si la pile
expose ce port. L’API conteneurisée utilise `postgres:5432`.
Les [tests](../../tests/README.md) détaillent isolation et dépendances par suite.

<a id="charger-des-donnees-fictives"></a>

## Données fictives

Le script [seed-dev-load.sh](../../scripts/seed-dev-load.sh) se limite à `ENV=development`,
au projet `histae-rust-dev` et à la base `histae-dev`. Il accepte un multiple de 100 entre 5 000 et
10 000. Il crée profils et sessions de test sans SMS, puis utilise les routes métier pour alimenter
matchs, messages et signalements. Il reprend les identifiants et intentions déterministes lors d’une relance.

Pour ce chargement, définir temporairement `RATE_LIMIT_GLOBAL=20000` et
`RATE_LIMIT_GLOBAL_WINDOW=1m` dans `.env`, puis recréer l’API.

```bash
"${DEV[@]}" up -d --force-recreate api
sudo bash scripts/seed-dev-load.sh 5000
```

Rétablir les limites habituelles et recréer l’API après le chargement. Pour préparer une campagne
indépendante avec sessions dédiées, suivre le [guide k6](../testing/load-testing.md).
Le script [purge-dev-users.sh](../../scripts/purge-dev-users.sh) efface tous les comptes de la pile
dev sauf le superadmin et refuse la purge si des photos associées subsistent dans S3.

## Conventions de développement

Formater le Rust avec `cargo fmt --all`. Utiliser des enums pour les états fermés et conserver les
noms Serde du contrat public. Appliquer les validations HTTP au bord de l’application et les invariants
métier dans les services et transactions qui les possèdent. Garder les données personnelles et les
secrets hors des logs et des fixtures. Voir [Architecture](architecture.md) et [Tests](../../tests/README.md).
