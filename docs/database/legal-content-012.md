# Migrer les textes juridiques de 011 vers 012

> **Reprise historique** — cette procédure concerne une base 011 et les scripts de la révision
> `40423d8`. Utiliser cette révision pour atteindre 016 avant le [parcours normal](legal-catalog.md#base-déjà-migrée).
> Pour une installation vide, suivre le [premier démarrage](../deployment/integration.md#première-installation).

La migration importe les six éditions initiales, désormais conservées dans
[`db/005_legal_seed.json`](../../db/005_legal_seed.json), en français,
anglais, espagnol et italien. PostgreSQL conserve les brouillons séparément
des éditions immuables. Les quatre documents de consentement gardent leur
version active et leur mode. Les deux politiques informatives ont leur propre
version courante. `user_consent`, les publications et leurs historiques restent
intacts. Une ancienne version comme `v1` conserve son identifiant et utilise toujours
l’URL de configuration.
Le contenu initial sert à la lecture courante. Il ne constitue pas une preuve
rétroactive du texte présenté à l'époque.

## 1. Contrôler la production

Après livraison des commits, exécuter chaque bloc séparément dans le même Bash
sur le serveur. S'arrêter à la première erreur. Prévoir un espace privé sur
disque chiffré hors Git pour deux sauvegardes. Conserver les clés existantes,
les images de l'ancienne pile et une copie de l'ancien .env. Pour les versions
historiques hébergées par Histae, vérifier que les URL ne pointent plus vers les
anciennes pages françaises retirées du site. Après vérification du contenu,
utiliser les [quatre URL canoniques](../development/configuration.md#documents-juridiques).
Conserver les URL personnalisées en service et contrôler les éventuelles
surcharges par langue.
Aucune nouvelle variable n'est nécessaire. Ne lancer ni reset ni publication
avant la répétition.

```bash
cd ~/Projects/Histae
for repo in histae-api-rust histae-site histae-dashboard histae-reverse-proxy; do
  git -C "$repo" pull --ff-only origin main || break
done
cd histae-api-rust
umask 077
set -o pipefail
SAFE=$(mktemp -d "$HOME/histae-012-XXXXXXXX")
printf 'Sauvegardes privées dans %s\n' "$SAFE"
FILES=(--env-file .env -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml)
PROD=(sudo docker compose "${FILES[@]}")
histae_sql() {
  "${PROD[@]}" exec -T postgres sh -ec 'exec psql -X -qAt -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"'
}
histae_backup() {
  "${PROD[@]}" exec -T postgres sh -ec 'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > "$1" &&
  "${PROD[@]}" exec -T postgres pg_restore --list < "$1" >/dev/null &&
  sha256sum "$1" > "$1.sha256" && sha256sum -c "$1.sha256"
}
histae_fingerprint() {
  histae_sql <<'SQL' | sha256sum
SET TIME ZONE 'UTC';
COPY (SELECT to_jsonb(c) FROM public.user_consent c ORDER BY event_sequence) TO STDOUT;
COPY (SELECT to_jsonb(p) FROM public.legal_publication p ORDER BY consent_type) TO STDOUT;
COPY (SELECT to_jsonb(h) FROM public.legal_publication_history h ORDER BY consent_type,document_version) TO STDOUT;
COPY (SELECT to_jsonb(r) FROM public.legal_review_reference_history r ORDER BY id) TO STDOUT;
COPY (SELECT to_jsonb(m) FROM public.legal_mode_history m ORDER BY id) TO STDOUT;
COPY (SELECT to_jsonb(t) FROM public.legal_translation t ORDER BY consent_type,document_version,document_language) TO STDOUT;
SQL
}
"${PROD[@]}" config --quiet &&
sudo docker inspect -f '{{.Image}}' "$("${PROD[@]}" ps -q api)" > "$SAFE/old-api.id" &&
histae_sql <<'SQL'
SELECT max(version) FROM public.histae_migration;
SELECT consent_type,document_version,require_explicit FROM public.legal_publication ORDER BY 1;
SELECT count(*) FROM public.legal_translation;
SELECT count(*) FROM public.user_consent;
SQL
```

Attendre 11, quatre publications, 16 traductions et le nombre actuel de preuves.
Si 12 est déjà appliquée, suivre [la mise à niveau normale vers 016](legal-catalog.md#base-déjà-migrée). En cas d'autre écart,
identifier les éditions manquantes avant de migrer. Ne pas supprimer de ligne
pour forcer le passage. Comparer les textes réellement servis aux archives,
en particulier pour les anciennes URL génériques.

## 2. Répéter sur une copie isolée

```bash
PG=$(sudo docker inspect -f '{{.Image}}' "$("${PROD[@]}" ps -q postgres)") &&
sudo docker build -t histae-api:legal-012 . &&
API=$(sudo docker image inspect -f '{{.Id}}' histae-api:legal-012) &&
histae_backup "$SAFE/rehearsal.dump" &&
sudo bash scripts/verify-migration-copy.sh "$SAFE/rehearsal.dump" "$PG" "$API"
```

Saisir la valeur exacte de `PHONE_HASH_KEY` associée à la sauvegarde à l'invite
masquée. L'outil restaure le dump dans un PostgreSQL temporaire sans accès au
réseau de production, applique les migrations deux fois et compare les données.
Attendre le message de succès. Une base 011 ne requiert aucun import JSON.

## 3. Faire la bascule pendant une courte maintenance

Suspendre tout autre processus qui écrit dans cette base. Le bloc mémorise
les timers actifs pour les réactiver ensuite. Attendre la fin de toute tâche
déjà lancée avant de prendre la sauvegarde définitive.

```bash
systemctl list-units --type=timer --state=active --no-legend --plain \
  histae-maintenance.timer histae-phone-blocklist.timer | awk '{print $1}' > "$SAFE/timers"
while read -r timer; do sudo systemctl stop "$timer" || break; done < "$SAFE/timers"
systemctl is-active histae-maintenance.service histae-phone-blocklist.service
```

La commande `is-active` renvoie normalement un code non nul quand les deux
services sont inactifs. Vérifier la sortie avant de lancer le migrateur de
l'image testée.

```bash
"${PROD[@]}" stop api outbox-worker &&
histae_backup "$SAFE/before-012.dump" &&
histae_fingerprint > "$SAFE/before.sha256" &&
test "$(sudo docker image inspect -f '{{.Id}}' histae-api:legal-012)" = "$API" &&
sudo env HISTAE_API_IMAGE=histae-api:legal-012 docker compose "${FILES[@]}" run --rm --no-deps -T migrate &&
histae_fingerprint > "$SAFE/after.sha256" &&
cmp "$SAFE/before.sha256" "$SAFE/after.sha256" &&
histae_sql <<'SQL'
SELECT max(version) FROM public.histae_migration;
SELECT count(*) FROM public.user_consent;
SELECT c.slug,c.active_version,c.content_version,
       e.version=public.legal_content_version(e.slug,e.translations) AS intact
FROM public.legal_current c JOIN public.legal_edition e
 ON e.slug=c.slug AND e.version=c.content_version ORDER BY 1;
SQL
```

Attendre une comparaison silencieuse, la version 16 avec le migrateur de `40423d8`, le même nombre de preuves
et six lignes avec `intact=t`. En cas d'écart, garder les écritures suspendues.

## 4. Relancer et contrôler

```bash
sudo bash ../histae-scripts/reset-api.sh --production &&
"${PROD[@]}" ps api outbox-worker &&
"${PROD[@]}" exec -T api node -e 'fetch("http://127.0.0.1:8080/health/ready").then(async r=>{if(!r.ok|| (await r.json()).status!=="ready")process.exit(1);console.log("ready")})' &&
sudo bash ../histae-scripts/reset-reverse-proxy.sh --production &&
sudo bash ../histae-scripts/reset-site.sh --production &&
sudo bash ../histae-scripts/reset-dashboard.sh --production
```

```bash
while read -r timer; do sudo systemctl start "$timer" || break; done < "$SAFE/timers"
systemctl list-timers --all 'histae-*'
curl -fsS 'https://www.histae.com/api/public/legal?slug=terms-of-use&language=fr' |
  python3 -c 'import json,sys,hashlib; d=json.load(sys.stdin); assert d["language"]=="fr" and d["slug"]=="terms-of-use" and hashlib.sha256(d["markdown"].encode()).hexdigest()==d["sha256"]; print(d["version"])'
```

Vérifier sur le site `/fr/legal/terms-of-use/` puis `/fr/legal/terms-of-use/{version}/`
en remplaçant `{version}` par la valeur affichée par la commande précédente.
Le lecteur vérifie l’empreinte sans afficher les identifiants techniques. Dans le dashboard,
ouvrir **Documents légaux → Modifier** sur une fiche et vérifier les langues et
l'historique sans publier. Vérifier qu'un compte déjà à jour peut toujours
utiliser l'app sans nouvel accord. Distribuer la mise à jour mobile après ces
contrôles. Une nouvelle publication d'un document en mode strict peut déclencher
une demande d'accord. Utiliser uniquement la correction de référence pour une
modification administrative.

## Échec et retour arrière

Si la répétition échoue, la production continue sur l'ancienne image.
Après un échec du migrateur, contrôler le registre et comparer l'empreinte avant
toute reprise. Si le registre est toujours en 011 et les données intactes, les
anciens conteneurs arrêtés peuvent être redémarrés avec
`"${PROD[@]}" start api outbox-worker`. Réactiver les timers mémorisés.
Après validation de 012, privilégier la correction en avant. Ne jamais retirer
une entrée du registre ni exécuter 012 manuellement. Pour un retour complet,
restaurer le dump final dans une base distincte et vérifier les empreintes avec
l'ancienne image avant toute bascule. Après réouverture des écritures, préserver
et rapprocher les nouvelles preuves et opérations avant une restauration.
