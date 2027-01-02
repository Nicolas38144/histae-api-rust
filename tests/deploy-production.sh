#!/usr/bin/env bash
# Simulation sans moteur Docker, service systemd, secret ni accès réseau.
set -euo pipefail
root=$PWD
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/repo"
cd "$work/repo"
mkdir -p db scripts bin docker/storage-gateway src/infra/migrations
cp "$root/src/infra/migrations/history.sql" src/infra/migrations/
touch .env
cp "$root/db/baseline_catalog.sql" db/
cp "$root/scripts/"{deploy-production.sh,production-services.sh,check-postgres-integrity.sql} scripts/
cp "$root/docker/storage-gateway/"{Caddyfile,internal.Caddyfile,common.caddy} docker/storage-gateway/
export PATH="$PWD/bin:$PATH" SHELL=/bin/bash
cat > scripts/verify-migration-copy.sh <<'COPY'
echo rehearsal >> events
[[ -s $1 && $CASE != rehearsal_failure ]]
COPY
cat > bin/systemctl <<'SYSTEMD'
#!/usr/bin/env bash
case "$*" in
  'list-units --type=timer '*) if [[ $CASE != no_timer ]]; then echo 'histae-maintenance.timer loaded active waiting'; fi ;;
  'list-units --type=service '*) if [[ $CASE == busy ]]; then echo histae-maintenance.service; fi ;;
  *) echo "$*" >>events ;;
esac
SYSTEMD
cat > bin/docker <<'DOCKER'
#!/usr/bin/env bash
set -eu
[[ $1 == --host && $2 == unix:///var/run/docker.sock ]]
shift 2
if [[ $1 == compose ]]; then
  [[ $2 == -p && $3 == histae-api-production ]]
  shift 5
  observe=false
  while [[ $1 == -f ]]; do
    if [[ $2 == compose.production-observability.yaml ]]; then observe=true; fi
    shift 2
  done
fi
case "$*" in
  'config --quiet') ;;
  'config --format json')
    echo '{"services":{"api":{"image":"api:test"},"outbox-worker":{"image":"api:test"},"migrate":{"image":"api:test","environment":{"POSTGRES_DB":"demo","POSTGRES_HOST":"postgres"}}}}' ;;
  'exec -T postgres printenv POSTGRES_DB') echo demo ;;
  'exec -T postgres sh -ec exec psql '*)
    sql=$(cat)
    if [[ $sql == *'WITH relations AS'* ]]; then
      if [[ $CASE == changed && -f repeated ]]; then echo changed; else echo schema; fi
    elif [[ $sql == *'WITH history AS'* ]]; then
      case $CASE in
        upgrade|cold|backup_error) echo 16 ;;
        unknown) echo 0 ;;
        *) echo none ;;
      esac
    elif [[ $sql == *'FROM pg_constraint'* ]]; then
      echo schema >>events
      if [[ $CASE == old || ( $CASE == missing_trigger && -f migrated ) ]]; then
        printf '13\n3\n'
      else
        printf '13\n4\n'
      fi
    else
      [[ $sql == *'BEGIN READ ONLY'* ]]
      echo check >>events
      n=$(grep -cx check events)
      if [[ $CASE == sql_failure ]]; then exit 1; fi
      for t in billing_store_subscription chat_message content_moderation_case continuation_reservation match_init match_state photo_upload_request user_presence; do
        if [[ $t == chat_message ]]; then
          [[ $CASE != missing ]] || continue
          if [[ $CASE == duplicate ]]; then t=match_state; fi
          if [[ $CASE == "bad$n" ]]; then echo "$t|1"; continue; fi
        fi
        echo "$t|0"
      done
    fi ;;
  'ps --status running -q '*) if [[ $CASE != cold ]]; then echo abcdef123456; fi ;;
  'up -d --no-deps --no-build --no-recreate --wait --wait-timeout 180 postgres') echo postgres >>events ;;
  'ps --status running --format '*)
    echo services >>events
    for service in postgres valkey rustfs storage-gateway storage-internal photo-codec store-verifier api; do
      echo "$service healthy"
    done
    if [[ $CASE != worker_failure ]]; then echo 'outbox-worker '; fi
    if "$observe"; then echo 'grafana healthy'; echo 'prometheus healthy'; fi ;;
  'ps api outbox-worker') ;;
  'inspect '*|'image inspect '*) printf 'sha256:%064d\n' 17 ;;
  'build '*) echo build >>events ;;
  'run --rm --no-deps -T storage-internal validate '*)
    [[ $(stat -c %a docker/storage-gateway/internal.Caddyfile) == 644 ]]
    echo validate >>events
    [[ $CASE != invalid_caddy ]] ;;
  'exec -T postgres sh -ec exec pg_dump '*)
    echo dump >>events
    if [[ -f stopped && $CASE == failed_backup ]]; then exit 1; fi
    echo PGDMP ;;
  'exec -T postgres pg_restore --file=/dev/null') grep -q PGDMP && [[ $CASE != backup_error ]] ;;
  'stop api outbox-worker') echo stop >>events; touch stopped ;;
  'start '*) echo resume_old >>events ;;
  'run --rm --no-deps --pull never -T migrate')
    [[ $HISTAE_API_IMAGE == histae-api:release-* && -f stopped ]]
    echo migrate >>events
    [[ $CASE != migration_failure ]]
    if [[ -f migrated ]]; then touch repeated; fi
    touch migrated ;;
  'image tag '*-previous-*) echo preserve >>events ;;
  'image tag '*api:test) echo tag >>events ;;
  'up -d --no-build --no-deps --force-recreate --wait --wait-timeout 180 storage-internal'*)
    [[ -f repeated ]]
    if "$observe"; then
      [[ ${!#} == grafana ]]
      echo recreate-both >>events
    else
      [[ ${!#} == storage-internal ]]
      echo recreate-storage >>events
    fi
    [[ $CASE != recreate_failure ]] ;;
  'up -d --no-build --no-deps --pull never --wait --wait-timeout 180 api outbox-worker') echo deploy >>events ;;
  'exec -T api /app/bin/storage-init') echo storage >>events; [[ $CASE != storage_failure ]] ;;
  'exec -T grafana wget '*)
    "$observe"
    echo grafana >>events
    if [[ $CASE == grafana_failure ]]; then echo '{"database":"failed"}'; else echo '{"database":"ok"}'; fi ;;
  'exec -T api node - '*)
    [[ ${!#} == "$observe" ]]
    code=$(cat)
    [[ $code == *'/health/ready'* && $code == *'/api/legal/documents'* && $code == *'/api/v1/targets'* &&
       $code == *'denied.status !== 403'* ]]
    echo health >>events
    [[ $CASE != http_failure ]] ;;
  *) echo "Commande Docker inattendue — $*" >&2; exit 2 ;;
esac
DOCKER
chmod +x bin/{docker,systemctl}
scenario() {
  export CASE=$1 HISTAE_BACKUP_DIR="$work/backups"
  local expect=$2 events=$3 flag=${4---apply} result=ok
  rm -f migrated repeated stopped
  chmod 600 docker/storage-gateway/internal.Caddyfile
  : >events
  script -qefc "bash scripts/deploy-production.sh $flag" /dev/null </dev/null >log || result=error
  if [[ $flag != *--apply* ]]; then
    [[ $(stat -c %a docker/storage-gateway/internal.Caddyfile) == 600 ]]
  fi
  if [[ $expect != "$result" || $(paste -sd' ' events) != "$events" ]]; then
    cat log events >&2
    echo "Échec du scénario $CASE" >&2
    exit 1
  fi
  echo "OK $CASE"
}
scenario readonly ok 'check schema' --check-only
scenario default ok 'check schema' ''
# Refuser toute redirection vers une clé même si le déploiement tourne sous sudo.
touch private.key
chmod 600 private.key
mv docker/storage-gateway/common.caddy common.saved
ln -s ../../private.key docker/storage-gateway/common.caddy
scenario linked_config error 'check schema'
[[ $(stat -c %a private.key) == 600 ]]
mv -f common.saved docker/storage-gateway/common.caddy
scenario unknown error check
scenario old error 'check schema'
for failure in bad1 sql_failure missing duplicate; do scenario "$failure" error check; done
scenario invalid_caddy error 'check schema validate'
before='check schema validate build dump rehearsal'
pause="$before stop histae-maintenance.timer"
resume='start histae-maintenance.timer'
scenario rehearsal_failure error "$before"
scenario busy error "$pause $resume"
scenario failed_backup error "$pause stop dump resume_old $resume"
scenario bad2 error "$pause stop dump check resume_old $resume"
first="$pause stop dump check migrate"
scenario migration_failure error "$first"
scenario missing_trigger error "$first schema"
scenario bad3 error "$first schema check"
second="$first schema check migrate"
scenario changed error "$second"
deploy="$second preserve preserve tag recreate-both"
scenario recreate_failure error "$deploy"
scenario storage_failure error "$deploy deploy storage"
scenario grafana_failure error "$deploy deploy storage grafana"
scenario http_failure error "$deploy deploy storage grafana health"
scenario worker_failure error "$deploy deploy storage grafana health services"
scenario upgrade ok "${deploy/check schema/check} deploy storage grafana health services $resume"
scenario success ok "$deploy deploy storage grafana health services $resume"
scenario no_timer ok "$before stop dump check migrate schema check migrate preserve preserve tag recreate-storage deploy storage health services" '--apply --without-observability'

# The restart command also works with no running API or worker.
source scripts/production-services.sh
prod=(docker --host unix:///var/run/docker.sock compose -p histae-api-production --env-file .env)
export CASE=cold HISTAE_BACKUP_DIR="$work/legacy"
: >events
histae_prepare_legacy_upgrade "$PWD" "${prod[@]}"
[[ $(paste -sd' ' events) == 'postgres check dump' ]]
[[ $(stat -c %a "$work"/legacy/upgrade-*/before-deploy.dump) == 600 ]]
export CASE=backup_error
if histae_prepare_legacy_upgrade "$PWD" "${prod[@]}"; then exit 1; fi
[[ $(find "$work/legacy" -name '*.dump' | wc -l) == 1 ]]
echo 'OK cold backup_error'
