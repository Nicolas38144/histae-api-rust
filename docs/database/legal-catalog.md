# Catalogue juridique PostgreSQL et migration 007

**Si la migration 011 est déjà appliquée**, suivre le [guide 012](legal-content-012.md).
La reprise ci-dessous concerne uniquement les versions 005 et 006.
Pour une référence erronée ou manquante sur un texte inchangé, utiliser
[Modifier la référence](adoption.md#correction-dune-référence-de-validation).
Réserver la publication aux nouvelles éditions.

## Avant de commencer

**Garder l’ancienne API en marche avec son ancien environnement jusqu’à la capture.**
Ne pas lancer le reset général, supprimer de volume ou publier une édition pendant
la bascule. Ces commandes supposent une pile Compose de production existante avec
supervision, le port interne 8080, le rôle propriétaire `histae_migrate`, le dépôt à
jour sur `main` et un terminal Bash sur le serveur. Exécuter un bloc à la fois
dans le même terminal. En cas d’erreur, arrêter la procédure.

007 prend les quatre éditions renvoyées par l’ancienne API. Elle contrôle les
versions des lignes 005 et, pour les lignes gérées en 006, les dates, y compris
les dates nulles. Elle conserve le mode strict, les anciennes publications et
les preuves. Elle récupère l’ancienne référence globale pour les seules éditions
issues de la configuration. Les publications antérieures du dashboard restent
sans référence si elle est inconnue. Une référence fournie ne prouve pas à elle
seule la réalité de la validation.

### 1. Identifier la pile et prendre une première sauvegarde

Après livraison des deux commits, depuis le serveur de production, utiliser
un dossier privé sur disque chiffré hors du dépôt. Prévoir également une
sauvegarde des objets, des clés et des fichiers Compose selon le
[guide de sauvegarde](database.md#sauvegarde-et-restauration).

```bash
cd ~/Projects/Histae
git -C histae-api-rust pull --ff-only origin main &&
git -C histae-dashboard pull --ff-only origin main &&
cd histae-api-rust
umask 077
set -o pipefail
SAFE=$(mktemp -d "$HOME/histae-007-XXXXXXXX")
printf 'Répertoire de reprise %s\n' "$SAFE"
PROD=(sudo docker compose --env-file .env -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml)
"${PROD[@]}" config --quiet &&
"${PROD[@]}" ps &&
sudo docker inspect --format '{{.Image}}' "$("${PROD[@]}" ps -q api)" > "$SAFE/old-api.id" &&
sudo install -m 600 .env "$SAFE/old.env"
```

Définir les fonctions suivantes. La capture n’exporte que les quatre métadonnées
et l’ancienne référence. Elle lit le conteneur encore actif. Le fichier contient
une information interne et doit rester privé.

```bash
histae_owner() {
  "${PROD[@]}" exec -T postgres sh -ec 'exec psql -X -qAt -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"'
}
histae_snapshot() {
  "${PROD[@]}" exec -T api node - < scripts/export-legal-snapshot.cjs > "$1.legal.json" &&
  test -s "$1.legal.json"
}
histae_backup() {
  "${PROD[@]}" exec -T postgres sh -ec 'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > "$1" &&
  "${PROD[@]}" exec -T postgres pg_restore --list < "$1" >/dev/null &&
  sha256sum "$1" "$1.legal.json"
}
histae_proofs() {
  histae_owner <<'SQL' | sha256sum
COPY (SELECT sha256(convert_to(to_jsonb(c)::text,'UTF8')) FROM public.user_consent c ORDER BY event_sequence) TO STDOUT;
SQL
}
histae_owner <<'SQL'
SELECT version,checksum FROM public.histae_migration ORDER BY version;
SELECT consent_type,document_version,require_explicit FROM public.legal_publication ORDER BY consent_type;
SQL
histae_snapshot "$SAFE/rehearsal.dump" &&
histae_backup "$SAFE/rehearsal.dump"
```

Attendre un registre qui termine en 005 ou 006 pour cette procédure.
Vérifier que le catalogue affiché sur chaque instance correspond bien aux
textes validés. Si l’ancienne API est indisponible, la remettre en marche avec
son image et son environnement sauvegardés avant de reprendre. Ne pas deviner
les versions à partir du dernier consentement d’un utilisateur.

### 2. Répéter sur une copie

Transférer en sécurité les deux fichiers `rehearsal.dump` et
`rehearsal.dump.legal.json` ensemble, sans les renommer séparément, vers
une machine de recette autorisée. Vérifier leurs sommes. Depuis le dépôt API
de cette machine avec le même commit, suivre [la répétition sur copie](adoption.md#répétition-locale-sur-une-sauvegarde-existante).
Le vérificateur consomme le fichier compagnon avant 007, exécute deux passages
et supprime sa copie isolée. Ne continuer qu’après succès. Ne jamais transmettre
la clé de hachage du téléphone dans une commande.

### 3. Fermer les écritures et figer l’état final

Sur le serveur, suspendre toute publication du dashboard et les tâches externes. Pour les deux timers fournis, mémoriser
les actifs et attendre que les services soient inactifs avant de poursuivre.

```bash
TIMERS=()
for task in histae-maintenance histae-phone-blocklist; do
  if sudo systemctl is-active --quiet "$task.timer"; then TIMERS+=("$task.timer"); fi
done
if (( ${#TIMERS[@]} )); then sudo systemctl stop "${TIMERS[@]}"; fi
sudo systemctl show -p Id -p ActiveState histae-maintenance.service histae-phone-blocklist.service
```

Construire l’image après suspension des tâches pour éviter qu’un job utilise
la nouvelle image avec l’ancien schéma. L’ancienne API reste en service.

```bash
"${PROD[@]}" build api
```

Bloquer ensuite le trafic public en gardant la sonde locale accessible.

```bash
DUMP="$SAFE/before-007.dump"
histae_snapshot "$DUMP" &&
cmp "$SAFE/rehearsal.dump.legal.json" "$DUMP.legal.json" &&
"${PROD[@]}" stop api outbox-worker &&
histae_backup "$DUMP" &&
histae_proofs > "$SAFE/before.sha256" &&
histae_owner > "$SAFE/modes" <<'SQL'
SELECT consent_type,document_version,require_explicit FROM public.legal_publication ORDER BY consent_type;
SQL
```

Si le catalogue a changé, recommencer la recette. Conserver une copie chiffrée
hors hôte de la sauvegarde finale, du fichier compagnon et des secrets avant
de poursuivre. Une simple lecture du catalogue de l’archive ne suffit pas
pour établir la restaurabilité.

### 4. Appliquer et vérifier avant remise en service

```bash
"${PROD[@]}" run --rm --no-deps -T migrate --legal-import < "$DUMP.legal.json" &&
histae_proofs > "$SAFE/after.sha256" &&
cmp "$SAFE/before.sha256" "$SAFE/after.sha256" &&
histae_owner <<'SQL'
SELECT version,checksum FROM public.histae_migration ORDER BY version;
SELECT consent_type,document_version,document_date,review_reference IS NOT NULL AS has_reference
FROM public.legal_publication ORDER BY consent_type;
SQL
```

Comparer également les modes. Une ligne déjà présente doit toujours exister
avec la même version et la même exigence de confirmation.

```bash
histae_owner > "$SAFE/modes-after" <<'SQL'
SELECT consent_type,document_version,require_explicit FROM public.legal_publication ORDER BY consent_type;
SQL
test "$(wc -l < "$SAFE/modes-after")" -eq 4 &&
LC_ALL=C sort "$SAFE/modes" > "$SAFE/modes.sorted" &&
LC_ALL=C sort "$SAFE/modes-after" > "$SAFE/modes-after.sorted" &&
LC_ALL=C comm -23 "$SAFE/modes.sorted" "$SAFE/modes-after.sorted" > "$SAFE/missing" &&
test ! -s "$SAFE/missing" && echo 'Versions et modes conservés'
```

Exiger un code de sortie nul du migrateur, deux empreintes de preuves identiques,
les versions 1, 3, 4, 5, 6, 7, 8, 9 dans le registre, le message « Versions et modes conservés »
et quatre éditions au total. Les lignes absentes de
l’ancienne table sont initialisées depuis la capture. Aucune nouvelle décision
utilisateur ni publication attribuée au superadmin n’est créée.

### 5. Retirer les neuf clés et démarrer

Cette commande conserve les quatre URL et les éventuelles traductions.
Elle retire les quatre clés `*_VERSION`, les quatre `*_DOCUMENT_DATE` du
catalogue et `LEGAL_REVIEW_REFERENCE`. Le script auxiliaire de préparation
initiale de `histae-scripts` peut encore exiger les anciennes clés. Cette
procédure n’utilise pas `prepare-production.sh`.
Elle conserve le propriétaire et les permissions du fichier existant.

```bash
sudo sed -i -E '/^[[:blank:]]*(export[[:blank:]]+)?((TERMS_OF_SERVICE|PRIVACY_POLICY|SENSITIVE_DATA_CONSENT|LOCATION_CONSENT)_(VERSION|DOCUMENT_DATE)|LEGAL_REVIEW_REFERENCE)[[:blank:]]*=/d' .env &&
"${PROD[@]}" config --quiet &&
"${PROD[@]}" up -d --no-deps --no-build --wait --wait-timeout 180 api outbox-worker &&
"${PROD[@]}" exec -T api node -e '
(async () => {
  const local = "http://127.0.0.1:8080";
  for (const path of ["/health/live","/health/ready"]) {
    const r = await fetch(local+path);
    if (!r.ok) throw Error(path+" "+r.status);
    console.log(path,await r.text());
  }
  const old = JSON.parse(require("node:fs").readFileSync(0,"utf8")).documents;
  for (const lang of ["fr","en","es","it"]) {
    const r = await fetch(local+"/api/legal/documents",{headers:{"Accept-Language":lang}});
    if (!r.ok) throw Error("Catalogue HTTP "+r.status);
    const {documents} = await r.json();
    if (documents.length !== 4 || old.some(d => !documents.some(n =>
      n.consent_type === d.consent_type && n.required_document_version === d.required_document_version &&
      n.document_date === d.document_date && !("review_reference" in n)))) throw Error(lang+" catalogue mismatch");
    console.log(lang,"OK");
  }
})().catch(err => {console.error(err); process.exitCode = 1})' < "$DUMP.legal.json"
```

Après ces contrôles, déployer le dashboard. Vérifier en lecture seule les
quatre cartes, les traductions, le proxy et la santé du worker. La bascule
ne nécessite aucune nouvelle publication.

```bash
sudo bash ../histae-scripts/reset-dashboard.sh --production &&
"${PROD[@]}" ps api outbox-worker
```

Réouvrir ensuite le trafic et réactiver les tâches précédemment suspendues.

```bash
if (( ${#TIMERS[@]} )); then sudo systemctl start "${TIMERS[@]}"; fi
```

Les prochaines mises à jour utilisent le migrateur normal, sans fichier
d’import. Garder les sauvegardes selon la politique de rétention.

## Reprise après erreur

Garder le trafic fermé et les tâches arrêtées. Inspecter le registre avant toute
décision. Si 007 a échoué avant validation, l’import transactionnel a été annulé.
Vérifier le catalogue et reprendre avec la bonne capture. Si la reprise de service
ancienne est indispensable, utiliser l’ancienne révision Compose et l’image
conservée, avec l’ancien environnement et seulement un schéma encore compatible.
Après validation de 007, corriger en avant. En dernier recours, restaurer sur
une autre base avec les images et secrets correspondants et réconcilier toute
écriture ultérieure avant bascule. Ne jamais modifier le registre ni les preuves
à la main pour contourner une erreur.

## Installation vierge et publications suivantes

Une installation vierge démarre avec un catalogue vide. Garder l’accès externe
fermé pendant l’amorçage. Si aucun compte n’existe, préparer Sweego et le premier
import des numéros publics, puis créer uniquement le compte de l’exploitant via les
[deux requêtes OTP](../api/http-contract.md#connexion-mobile-et-catalogue) dans
Postman (`registration: true`, `challenge_bound: true`, puis vérification du code).
Le compte est créé avant l’onboarding. Le parcours Flutter peut nécessiter un
catalogue déjà publié. Vérifier l’identité de l’unique compte avant d’utiliser
`sudo bash ../histae-scripts/bootstrap-superadmin.sh --production` depuis le dépôt
API. Enregistrer la première passkey et ouvrir **Modération → Documents légaux** avec une passkey récente.
Pour chaque texte, vérifier les URL et les traductions, saisir une version neuve,
la date facultative et une référence de validation réelle. Confirmer la publication.
La date est informative. Le catalogue public et la collecte des consentements
restent indisponibles (503) jusqu’à la quatrième publication.

Après chaque changement, vérifier le catalogue. Corriger une erreur avec un
nouvel identifiant. Ne jamais recycler une édition. L’API ne vérifie pas le contenu
des pages distantes ni l’existence de la validation référencée. Les identifiants
historiques disparus de toutes les sources avant la reprise sont indétectables.


## Registre des archives (011)

La table `public.legal_translation` est en lecture seule pour le rôle applicatif.
Elle associe chaque type, version et langue à une URL immuable et à une empreinte complète
SHA-256. La migration 011 initialise uniquement des archives candidates du site. Elle
ne publie pas d’édition, ne change pas `require_explicit` et ne remplit aucune preuve
historique. Une collision avec une version déjà réservée conduit à l'arrêt de la migration.

Une publication ultérieure requiert quatre traductions archivées de la version cible
et conserve les protections SQL existantes (WebAuthn récent, verrou, version attendue et audit).
Depuis [012](legal-content-012.md), le superadmin prépare et valide les quatre
traductions dans le dashboard. La publication insère les empreintes des documents
de consentement dans ce registre dans la même transaction que les textes.
Les références de revue restent distinctes. Les anciens identifiants dépourvus de contenu
authentifié restent lisibles avec les paramètres historiques et ne reçoivent pas de hash.

Vérifier sur une copie de la base les preuves et les modes avant/après, puis les quatre
URL immuables de l'édition pressentie. Le passage de version juridique est une décision
administrative explicite, distincte du redémarrage technique.
