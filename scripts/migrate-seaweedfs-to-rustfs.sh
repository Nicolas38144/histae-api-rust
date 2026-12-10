#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 || $1 != --production ]]; then
  printf 'Usage: %s --production\n' "$0" >&2
  exit 2
fi

cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."
env_file=${HISTAE_ENV_FILE:-.env}
compose=(docker compose --env-file "$env_file" -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml)
migration=("${compose[@]}" -f compose.rustfs-migration.yaml --profile storage-migration)

fail() { printf '%s\n' "$1" >&2; exit 1; }
lock=.maintenance-production.lock
[[ ! -L $lock ]] || fail 'The maintenance lock must not be a symbolic link.'
umask 077
exec 9>>"$lock"
flock --exclusive --timeout 300 9 || fail 'The maintenance or deployment lock is busy.'

project=$("${compose[@]}" config --format json | python3 -c 'import json,sys; print(json.load(sys.stdin)["name"])')
legacy=$(docker ps -q --filter "label=com.docker.compose.project=$project" --filter label=com.docker.compose.service=object-storage)
[[ $legacy =~ ^[0-9a-f]{12,64}$ ]] || fail 'Expected one running SeaweedFS source in this Compose project.'
legacy_image=$(docker inspect --format '{{.Config.Image}}' "$legacy")
[[ $legacy_image == chrislusf/seaweedfs:* || $legacy_image == chrislusf/seaweedfs@* ]] || fail 'The source image is not SeaweedFS.'
[[ $(docker inspect --format '{{.HostConfig.NetworkMode}}' "$legacy") == none ]] || fail 'The SeaweedFS source must use the isolated production network namespace.'
legacy_socket=$(docker inspect --format '{{range .Mounts}}{{if eq .Destination "/run/seaweedfs"}}{{.Name}}{{end}}{{end}}' "$legacy")
[[ $legacy_socket =~ ^[[:alnum:]][[:alnum:]_.-]+$ ]] || fail 'The legacy S3 socket volume was not found.'

for gateway in storage-internal storage-gateway; do
  current=$("${compose[@]}" ps -aq "$gateway")
  if [[ -n $current ]]; then
    socket=$(docker inspect --format '{{range .Mounts}}{{if eq .Destination "/run/seaweedfs"}}{{.Name}}{{end}}{{end}}' "$current")
    [[ $socket == "$legacy_socket" ]] || fail 'A gateway has already switched away from the legacy socket. Check the current deployment before copying.'
  fi
done

api_ids=$("${compose[@]}" ps --status running -q api outbox-worker)
internal_id=$("${compose[@]}" ps --status running -q storage-internal)
frozen=false
switching=false
reader_started=false
reader_dir=
cleanup() {
  local result=$?
  if [[ $reader_started == true ]]; then
    "${migration[@]}" rm --stop --force legacy-s3 legacy-s3-reader >/dev/null 2>&1 || true
    docker volume rm "$HISTAE_LEGACY_READER_SOCKET_VOLUME" >/dev/null 2>&1 || true
  fi
  if [[ -n $reader_dir ]]; then
    rm -f -- "$reader_dir/identity.json" || true
    rmdir -- "$reader_dir" || true
  fi
  if (( result != 0 )); then
    if [[ $frozen == true && $switching == false ]]; then
      printf 'Restarting the original writer gateway, API and worker on SeaweedFS.\n' >&2
      xargs -r docker start <<<"$internal_id" >/dev/null || true
      xargs -r docker start <<<"$api_ids" >/dev/null || true
    elif [[ $switching == true ]]; then
      printf 'Cutover incomplete. The legacy container and both data volumes are retained. See the rollback guide.\n' >&2
    fi
  fi
  return "$result"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

python3 scripts/prepare-rustfs-secrets.py .secrets
export HISTAE_LEGACY_STORAGE_CONTAINER=$legacy HISTAE_LEGACY_STORAGE_IMAGE=$legacy_image
export HISTAE_LEGACY_READER_ACCESS_KEY HISTAE_LEGACY_READER_SECRET_KEY
HISTAE_LEGACY_READER_ACCESS_KEY=$(openssl rand -hex 16)
HISTAE_LEGACY_READER_SECRET_KEY=$(openssl rand -hex 32)
export HISTAE_LEGACY_READER_SOCKET_VOLUME="$project-rustfs-reader-$HISTAE_LEGACY_READER_ACCESS_KEY"
reader_dir=$(mktemp -d "$PWD/.secrets/rustfs-migration.XXXXXXXX")
export HISTAE_LEGACY_READER_IDENTITY="$reader_dir/identity.json"
"${compose[@]}" config --format json | python3 -c '
import json
import os
import sys
from pathlib import Path

bucket = json.load(sys.stdin)["services"]["rustfs-init"]["environment"]["OBJECT_STORAGE_BUCKET"]
path = Path(os.environ["HISTAE_LEGACY_READER_IDENTITY"])
path.write_text(json.dumps({"identities": [{
    "name": "histae-rustfs-migration",
    "credentials": [{
        "accessKey": os.environ["HISTAE_LEGACY_READER_ACCESS_KEY"],
        "secretKey": os.environ["HISTAE_LEGACY_READER_SECRET_KEY"],
    }],
    "actions": [f"Read:{bucket}", f"List:{bucket}"],
}]}), encoding="utf-8")
path.chmod(0o444)
'
"${migration[@]}" config --quiet
"${migration[@]}" pull rustfs rustfs-init legacy-s3 rustfs-copy storage-gateway
"${compose[@]}" up -d --no-deps --wait --wait-timeout 120 rustfs
"${compose[@]}" run --rm --no-deps -T rustfs-init
reader_started=true
"${migration[@]}" up -d --no-deps --wait --wait-timeout 60 legacy-s3-reader legacy-s3
"${migration[@]}" run --rm --no-deps -T rustfs-copy check-source

printf 'Pausing API and worker for the verified copy.\n'
frozen=true
"${compose[@]}" stop api outbox-worker
"${compose[@]}" stop storage-internal
"${migration[@]}" run --rm --no-deps -T rustfs-copy

switching=true
"${compose[@]}" up -d --no-deps --wait --wait-timeout 120 storage-gateway storage-internal
"${compose[@]}" run --rm --no-deps -T storage-init
"${compose[@]}" up -d --no-deps --no-build --wait --wait-timeout 120 api outbox-worker
"${compose[@]}" exec -T api node -e '
  fetch("http://127.0.0.1:8080/health/ready", { signal: AbortSignal.timeout(10000) })
    .then(async response => {
      console.log(await response.text());
      if (!response.ok) process.exitCode = 1;
    }).catch(() => { process.exitCode = 1; });'
"${migration[@]}" rm --stop --force legacy-s3 legacy-s3-reader >/dev/null
docker volume rm "$HISTAE_LEGACY_READER_SOCKET_VOLUME" >/dev/null
reader_started=false
docker stop "$legacy" >/dev/null
printf 'RustFS ready. The original SeaweedFS container and volume were retained.\n'
