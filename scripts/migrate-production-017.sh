#!/usr/bin/env bash
# Depuis la racine du dépôt livré. Le mode par défaut ne modifie aucun service.
set +x
set -euo pipefail
umask 077

die() { printf 'Arrêt — %s\n' "$*" >&2; exit 1; }
usage() {
  echo 'Usage: sudo bash scripts/migrate-production-017.sh [--check-only | --apply] [--without-observability]'
}
mode=
observe=true
for arg in "$@"; do
  case "$arg" in
    --check-only|--apply) [[ -z $mode ]] || die 'Choisir un seul mode'; mode=$arg ;;
    --without-observability) observe=false ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done
[[ -f .env && -f db/017_integrity.sql && -f scripts/check-postgres-integrity.sql &&
   -f scripts/verify-migration-copy.sh ]] || die 'Vérifier le dépôt livré et le fichier .env'
docker_local=(docker --host unix:///var/run/docker.sock)
prod=("${docker_local[@]}" compose -p histae-api-production --env-file .env
      -f compose.yaml -f compose.production.yaml)
if $observe; then prod+=(-f compose.production-observability.yaml); fi

histae_sql() {
  "${prod[@]}" exec -T postgres sh -ec \
    'exec psql -X -qAt -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"'
}

# Une sortie vide, tronquée, répétée ou non numérique doit également bloquer.
check_integrity() {
  local results expected
  results=$(histae_sql < scripts/check-postgres-integrity.sql)
  printf '%s\n' "$results"
  expected=$(printf '%s|0\n' billing_store_subscription chat_message content_moderation_case \
    continuation_reservation match_init match_state photo_upload_request user_presence)
  [[ $(LC_ALL=C sort <<<"$results") == "$expected" ]] ||
    die 'Intégrité 017 en échec. Huit tables avec zéro anomalie sont attendues.'
}

ledger() {
  histae_sql <<'SQL'
SET TIME ZONE 'UTC';
SELECT version,checksum,applied_at FROM public.histae_migration ORDER BY version;
SQL
}

verify_schema() {
  local result
  result=$(histae_sql <<'SQL'
SELECT count(*) FROM pg_constraint
WHERE connamespace='public'::regnamespace AND convalidated
AND (conrelid, conname) IN (
  ('public.match_init'::regclass,'chk_match_initiator'),
  ('public.content_moderation_case'::regclass,'chk_moderation_bio_owner'),
  ('public.content_moderation_case'::regclass,'fk_moderation_photo_owner'),
  ('public.content_moderation_case'::regclass,'fk_moderation_answer_owner'),
  ('public.photo_upload_request'::regclass,'fk_upload_photo_owner'),
  ('public.billing_store_subscription'::regclass,'fk_subscription_owner'),
  ('public.user_presence'::regclass,'chk_presence_pair'),
  ('public.user_presence'::regclass,'chk_presence_fresh'),
  ('public.user_presence'::regclass,'chk_presence_latitude'),
  ('public.user_presence'::regclass,'chk_presence_longitude'),
  ('public.user_photo'::regclass,'uq_photo_owner'),
  ('public.user_profile_answer'::regclass,'uq_answer_owner'),
  ('public.billing_store_account'::regclass,'uq_store_account_owner'));
SELECT count(*) FROM pg_trigger WHERE tgenabled='O' AND NOT tgisinternal
AND (tgrelid,tgname,tgfoid) IN (
  ('public.match_init'::regclass,'trg_keep_match_pair','public.fct_keep_match_pair()'::regprocedure),
  ('public.chat_message'::regclass,'trg_live_message','public.fct_require_live_match()'::regprocedure),
  ('public.match_state'::regclass,'trg_live_match_state','public.fct_require_live_match()'::regprocedure),
  ('public.continuation_reservation'::regclass,'trg_live_continuation_reservation','public.fct_require_live_match()'::regprocedure));
SQL
)
  [[ $result == $'13\n4' ]] || die 'Contraintes ou déclencheurs 017 absents ou désactivés'
  echo '13 contraintes validées et 4 déclencheurs actifs.'
}

backup() {
  local archive="$safe/$1.dump"
  "${prod[@]}" exec -T postgres sh -ec \
    'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > "$archive.partial"
  "${prod[@]}" exec -T postgres pg_restore --list < "$archive.partial" >/dev/null
  mv "$archive.partial" "$archive"
  sha256sum "$archive" > "$archive.sha256"
  sha256sum -c "$archive.sha256"
}

running_container() {
  local id
  id=$("${prod[@]}" ps --status running -q "$1")
  [[ $id =~ ^[0-9a-f]{12,64}$ ]] || die "Un seul conteneur $1 actif est attendu"
  printf '%s\n' "$id"
}

echo 'Contrôle du registre PostgreSQL de production'
"${prod[@]}" config --quiet
before=$(ledger)
versions=$(cut -d'|' -f1 <<<"$before" | paste -sd, -)
case "$versions" in
  16|1,3,4,5,6,7,8,9,10,11,12,13,14,15,16) echo 'Version 016 détectée.' ;;
  17|16,17|1,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17)
    check_integrity
    verify_schema
    echo 'Version 017 déjà présente. Aucun déploiement ni redémarrage effectué.'
    exit 0 ;;
  *) die 'Registre inattendu. Vérifier la version de départ.' ;;
esac
check_integrity
if [[ $mode != --apply ]]; then
  echo 'Contrôle terminé. Utiliser --apply pour la migration.'
  exit 0
fi

[[ -t 0 ]] || die 'Utiliser un terminal interactif pour la saisie masquée lors de la répétition'
for tool in jq flock systemctl sha256sum openssl; do
  command -v "$tool" >/dev/null || die "Commande requise absente — $tool"
done
exec 8<"$0"
flock -n 8 || die 'Une migration 017 est déjà en cours'
# Le migrateur Compose et les sauvegardes doivent cibler la même base.
database=$("${prod[@]}" exec -T postgres printenv POSTGRES_DB)
target=$("${prod[@]}" config --format json | jq -er --arg db "$database" '
  .services | select(.migrate.environment.POSTGRES_DB == $db and
    .migrate.environment.POSTGRES_HOST == "postgres" and
    .migrate.image == .api.image and .api.image == .["outbox-worker"].image) | .api.image
') || die 'Configuration incohérente de la base ou des images Compose'
[[ $target != *@* && ${target##*/} == *:* ]] ||
  die 'Configurer HISTAE_API_IMAGE avec un tag local de livraison avant la bascule'

base=$(realpath -m "${HISTAE_BACKUP_DIR:-$HOME/histae-backups}")
repo=$(pwd -P)
[[ $base != "$repo" && $base != "$repo/"* ]] || die 'Stocker les sauvegardes hors du dépôt'
mkdir -p "$base"
safe=$(mktemp -d "$base/017-XXXXXXXX")
echo "Dossier privé à conserver — $safe"
pg_container=$(running_container postgres)
pg=$("${docker_local[@]}" inspect -f '{{.Image}}' "$pg_container")
running_container api > "$safe/api.container"
running_container outbox-worker > "$safe/outbox-worker.container"

echo 'Construction et répétition sur une copie isolée'
candidate="histae-api:integrity-${safe##*/}"
"${docker_local[@]}" build -t "$candidate" .
api=$("${docker_local[@]}" image inspect -f '{{.Id}}' "$candidate")
printf '%s\n' "$api" > "$safe/api.id"
backup rehearsal
bash scripts/verify-migration-copy.sh "$safe/rehearsal.dump" "$pg" "$api"

# Le verrou est partagé avec les scripts de déploiement et les jobs Histae.
# Le prendre seulement après la répétition pour ne pas bloquer les jobs pendant le build.
[[ ! -L .maintenance-production.lock ]] || die 'Verrou de maintenance invalide'
exec 9>>.maintenance-production.lock
flock -w 300 9 || die 'Maintenance ou déploiement en cours'
for service in api outbox-worker; do
  id=$(running_container "$service")
  [[ $id == "$(cat "$safe/$service.container")" ]] || die "Conteneur $service remplacé pendant la répétition"
  "${docker_local[@]}" inspect -f '{{.Image}}' "$id" > "$safe/$service.old-image"
done
current=$(ledger)
[[ $(running_container postgres) == "$pg_container" && $current == "$before" ]] ||
  die 'PostgreSQL ou le registre a changé pendant la répétition'
systemctl list-units --type=timer --state=active --no-legend --plain \
  histae-maintenance.timer histae-phone-blocklist.timer | awk '{print $1}' > "$safe/timers"
mapfile -t timers < "$safe/timers"

resume_timers() {
  flock -u 9 || return 1
  if (( ${#timers[@]} )); then systemctl start "${timers[@]}"; fi
}

stopped=false
migration_started=false
on_exit() {
  local status=$?
  trap - EXIT
  if (( status != 0 )); then
    echo "Échec. Sauvegardes et liste des timers dans $safe" >&2
    if $migration_started; then
      echo 'Vérifier le registre, les services et les timers avant toute reprise. Aucune restauration automatique.' >&2
    else
      if $stopped; then
        "${docker_local[@]}" start "$(cat "$safe/api.container")" "$(cat "$safe/outbox-worker.container")" ||
          echo 'Vérifier le redémarrage des anciens conteneurs.' >&2
      fi
      resume_timers || echo 'Vérifier les timers désactivés.' >&2
    fi
  fi
  exit "$status"
}
trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

echo 'Suspension des écritures et sauvegarde finale'
if (( ${#timers[@]} )); then systemctl stop "${timers[@]}"; fi
jobs=$(systemctl list-units --type=service --state=active,activating,deactivating \
  --no-legend --plain histae-maintenance.service histae-phone-blocklist.service)
[[ -z $jobs ]] || die 'Un job est encore en cours. Attendre sa fin.'
stopped=true
"${prod[@]}" stop api outbox-worker
backup before-017
check_integrity
current=$(ledger)
[[ $current == "$before" ]] || die 'Le registre de production a changé'
printf '%s\n' "$before" > "$safe/ledger-016"

migrate() {
  [[ $("${docker_local[@]}" image inspect -f '{{.Id}}' "$candidate") == "$api" ]] ||
    die 'Image différente de celle testée'
  migration_started=true
  HISTAE_API_IMAGE="$candidate" "${prod[@]}" run --rm --no-deps --pull never -T migrate
}

echo 'Migration 017 et vérification du second passage'
migrate
after=$(ledger)
[[ ${after%$'\n'*} == "$before" && ${after##*$'\n'} =~ ^17\|[a-f0-9]{64}\|.+$ ]] ||
  die 'Registre inattendu après migration'
printf '%s\n' "$after" > "$safe/ledger-017"
verify_schema
check_integrity
migrate
current=$(ledger)
[[ $after == "$current" ]] || die 'Registre modifié au deuxième passage'

echo 'Démarrage de l’image vérifiée'
# Conserver les anciennes images même si le tag Compose est réutilisé localement.
for service in api outbox-worker; do
  "${docker_local[@]}" image tag "$(cat "$safe/$service.old-image")" "$candidate-previous-$service"
done
"${docker_local[@]}" image tag "$api" "$target"
"${prod[@]}" up -d --no-build --no-deps --pull never --wait --wait-timeout 180 api outbox-worker
for service in api outbox-worker; do
  id=$(running_container "$service")
  [[ $("${docker_local[@]}" inspect -f '{{.Image}}' "$id") == "$api" ]] ||
    die "Image inattendue pour $service"
done
"${prod[@]}" exec -T api node -e '
async function check() {
  const read = async path => {
    const response = await fetch("http://127.0.0.1:8080" + path, {signal: AbortSignal.timeout(10000)});
    if (!response.ok) throw new Error();
    return response.json();
  };
  if ((await read("/health/ready")).status !== "ready") throw new Error();
  const {documents} = await read("/api/legal/documents");
  if (!Array.isArray(documents) || documents.length !== 4) throw new Error();
}
(async () => {
  for (let attempt = 0; attempt < 5; attempt++) {
    try { await check(); return; } catch {}
    await new Promise(resolve => setTimeout(resolve, 2000));
  }
  console.error("Échec du contrôle HTTP de production");
  process.exitCode = 1;
})();'
resume_timers
"${prod[@]}" ps api outbox-worker
echo "Migration 017 vérifiée. Sauvegardes conservées dans $safe"
