#!/usr/bin/env bash
# Simulation sans moteur Docker, service systemd, secret ni accès réseau.
set -euo pipefail
root=$PWD
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
mkdir "$work/repo"
cd "$work/repo"
mkdir db scripts bin
touch .env db/017_integrity.sql
cp "$root/scripts/"{migrate-production-017.sh,check-postgres-integrity.sql} scripts/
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
  while [[ $1 == -f ]]; do shift 2; done
fi
case "$*" in
  'config --quiet') ;;
  'config --format json')
    echo '{"services":{"api":{"image":"api:test"},"outbox-worker":{"image":"api:test"},"migrate":{"image":"api:test","environment":{"POSTGRES_DB":"demo","POSTGRES_HOST":"postgres"}}}}' ;;
  'exec -T postgres printenv POSTGRES_DB') echo demo ;;
  'exec -T postgres sh -ec exec psql '*)
    sql=$(cat)
    if [[ $sql == *'FROM public.histae_migration'* ]]; then
      if [[ $CASE == old ]]; then echo '15|old|date'; exit; fi
      if [[ $CASE == legacy ]]; then
        for v in 1 {3..15}; do echo "$v|old|date"; done
      fi
      echo '16|old|date'
      if [[ -f migrated || $CASE == existing ]]; then printf '17|%064d|date\n' 17; fi
      if [[ $CASE == changed && -f repeated ]]; then echo '18|new|date'; fi
    elif [[ $sql == *'FROM pg_constraint'* ]]; then
      echo schema >>events
      if [[ $CASE == missing_trigger ]]; then printf '13\n3\n'; else printf '13\n4\n'; fi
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
  'ps --status running -q '*) echo abcdef123456 ;;
  'ps api outbox-worker') ;;
  'inspect '*|'image inspect '*) printf 'sha256:%064d\n' 17 ;;
  'build '*) echo build >>events ;;
  'exec -T postgres sh -ec exec pg_dump '*)
    echo dump >>events
    if [[ -f stopped && $CASE == failed_backup ]]; then exit 1; fi
    echo PGDMP ;;
  'exec -T postgres pg_restore --list') grep -q PGDMP ;;
  'stop api outbox-worker') echo stop >>events; touch stopped ;;
  'start '*) echo resume_old >>events ;;
  'run --rm --no-deps --pull never -T migrate')
    [[ $HISTAE_API_IMAGE == histae-api:integrity-017-* && -f stopped ]]
    echo migrate >>events
    [[ $CASE != migration_failure ]]
    if [[ -f migrated ]]; then touch repeated; fi
    touch migrated ;;
  'image tag '*-previous-*) echo preserve >>events ;;
  'image tag '*api:test) echo tag >>events ;;
  'up -d '*) echo deploy >>events ;;
  'exec -T api node '*)
    [[ $* == *'/health/ready'* && $* == *'/api/legal/documents'* ]]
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
  : >events
  script -qefc "bash scripts/migrate-production-017.sh $flag" /dev/null </dev/null >log || result=error
  if [[ $expect != "$result" || $(paste -sd' ' events) != "$events" ]]; then
    cat log events >&2
    echo "Échec du scénario $CASE" >&2
    exit 1
  fi
  echo "OK $CASE"
}
scenario readonly ok check --check-only
scenario default ok check ''
scenario old error ''
scenario existing ok 'check schema'
for failure in bad1 sql_failure missing duplicate; do scenario "$failure" error check; done
before='check build dump rehearsal'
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
deploy="preserve preserve tag deploy health"
scenario http_failure error "$second $deploy"
scenario success ok "$second $deploy $resume"
scenario legacy ok "$second $deploy $resume"
scenario no_timer ok "$before stop dump check migrate schema check migrate $deploy" '--apply --without-observability'
