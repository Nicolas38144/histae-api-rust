#!/usr/bin/env bash
# Disposable, loopback-only dependencies. Never load a developer's Compose .env.
set -euo pipefail
cd "$(dirname "$0")/.."
valkey_image=$(awk '/image: valkey\// {print $2; exit}' compose.dev.yaml)
storage_image=$(awk '$1 == "image:" && $2 ~ /^rustfs\/rustfs:/ {print $2}' docker-compose.rustfs.yml)
if [[ ! $storage_image =~ ^rustfs/rustfs:[^[:space:]]+@sha256:[0-9a-f]{64}$ ]]; then
  echo 'Expected one literal, digest-pinned RustFS image for Dependabot.' >&2
  exit 1
fi
for service in rustfs rustfs-init; do
  resolved=$(docker compose --env-file /dev/null -f docker-compose.rustfs.yml config --images "$service")
  if [[ $resolved != "$storage_image" ]]; then
    echo "$service must use the shared RustFS image." >&2
    exit 1
  fi
done
prometheus_image=$(awk '/image: prom\/prometheus:/ {print $2; exit}' docker-compose.observability.yml)
work=$(mktemp -d)
valkey=
storage=
gateway=
network=
replicas=()
cleanup() {
  if (( ${#replicas[@]} )); then docker stop -t 1 "${replicas[@]}" >/dev/null || true; fi
  if [[ -n "$gateway" ]]; then docker stop -t 1 "$gateway" >/dev/null || true; fi
  if [[ -n "$valkey" ]]; then docker stop "$valkey" >/dev/null || true; fi
  if [[ -n "$storage" ]]; then docker stop "$storage" >/dev/null || true; fi
  if [[ -n "$network" ]]; then docker network rm "$network" >/dev/null || true; fi
  rm -f "$work/dashboard.yml" "$work/compose.env" "$work/metrics" "$work/server.crt" "$work/server.key"
  rmdir "$work"
}
trap cleanup EXIT
export HISTAE_ENV_FILE="$work/compose.env"
for key in $(grep -hoE '\$\{[A-Z_0-9]+:\?' compose*.yaml | cut -d'{' -f2 | cut -d: -f1 | sort -u); do
  printf '%s=%s\n' "$key" "$(openssl rand -hex 32)"
done > "$HISTAE_ENV_FILE"
# Check defaults independently of overrides in the caller's shell.
unset POSTGRES_POOL_MAX HISTAE_API_POSTGRES_POOL_MAX
python3 scripts/check-postgres-budget.py
if python3 scripts/check-postgres-budget.py --api 4 >/dev/null; then
  echo 'Expected the four-API rollout to exceed the PostgreSQL budget.' >&2
  exit 1
fi
# The production configuration must also resolve without the optional monitoring stack.
METRICS_ENABLED=false docker compose --env-file "$HISTAE_ENV_FILE" -f compose.yaml -f compose.production.yaml config --format json |
  jq -e '.services | .api.environment.METRICS_ENABLED == "false" and
    .prometheus == null and .grafana == null' >/dev/null
for mode in dev production; do
  files=(-f compose.yaml -f "compose.$mode.yaml")
  if [[ $mode == production ]]; then files+=(-f compose.production-observability.yaml); fi
  docker compose --env-file "$HISTAE_ENV_FILE" "${files[@]}" --profile jobs config --format json |
    jq -e '.services |
      select(.grafana.environment.GF_PLUGINS_PREINSTALL_DISABLED == "true") |
      select([.grafana.volumes[].target | select(startswith("/etc/grafana/provisioning"))] | sort ==
             ["/etc/grafana/provisioning/dashboards", "/etc/grafana/provisioning/datasources"]) |
      select(.maintenance.environment.POSTGRES_USER == "histae_maintenance" and
             (.maintenance.environment.POSTGRES_PASSWORD | length) > 0 and
             .maintenance.environment.POSTGRES_PASSWORD == .postgres.environment.HISTAE_BOOTSTRAP_MAINTENANCE_PASSWORD and
             .maintenance.environment.POSTGRES_PASSWORD != .api.environment.POSTGRES_PASSWORD) |
      [.api, ."outbox-worker", .maintenance] |
      all(. != null and (.stop_grace_period == "1m0s" or .stop_grace_period == "60s") and (.environment.POSTGRES_POOL_MAX // "12") == "12")' >/dev/null
done
printf 'test-only' > "$work/metrics"
docker run --rm -v "$work/metrics:/run/secrets/histae_metrics_token:ro" \
  -v "$PWD/observability/prometheus:/etc/prometheus:ro" \
  --entrypoint promtool "$prometheus_image" check config \
  /etc/prometheus/prometheus.yml /etc/prometheus/prometheus.container.yml \
  /etc/prometheus/prometheus.dev.yml /etc/prometheus/prometheus.production.yml
# Three private DNS records, no published ports or real API credentials.
network=$(docker network create --internal "histae-dns-$(openssl rand -hex 8)")
for _ in 1 2 3; do
  replica=$(docker run --rm -d --network "$network" --network-alias api --entrypoint sleep "$valkey_image" 90)
  replicas+=("$replica")
done
docker run --rm --network "$network" -v "$work/metrics:/run/secrets/histae_metrics_token:ro" \
  -v "$PWD/observability/prometheus:/etc/prometheus:ro" \
  --entrypoint promtool "$prometheus_image" check service-discovery --timeout=5s \
  /etc/prometheus/prometheus.production.yml histae-api |
  jq -e '[.[].labels.__address__ | select(endswith(":9091"))] | unique | length == 3' >/dev/null
docker stop -t 1 "${replicas[@]}" >/dev/null
replicas=()
echo 'Three independent API metrics targets discovered.'
docker run --rm -v "$PWD/observability/prometheus:/rules:ro" -w /rules \
  --entrypoint promtool "$prometheus_image" test rules alerts.test.yml
# Parse the actual dashboard expressions as temporary recording rules.
jq -e '{groups: [{name: "dashboard", rules: [
  .panels[] as $panel | $panel.targets[] |
  {record: "panel_\($panel.id)_\(.refId)", expr: .expr}
]}]} | select(.groups[0].rules | length > 0)' \
  observability/grafana/dashboards/histae-operations.json > "$work/dashboard.yml"
docker run --rm -v "$work/dashboard.yml:/dashboard.yml:ro" \
  --entrypoint promtool "$prometheus_image" check rules /dashboard.yml
valkey=$(docker run --rm -d -p 127.0.0.1::6379 "$valkey_image")
HISTAE_TEST_VALKEY_ADDR=$(docker port "$valkey" 6379/tcp)
export HISTAE_TEST_VALKEY_ADDR HISTAE_TEST_VALKEY_PASSWORD='' HISTAE_TEST_VALKEY_ISOLATED=true
RUSTFS_ACCESS_KEY=$(openssl rand -hex 10)
RUSTFS_SECRET_KEY=$(openssl rand -hex 24)
export RUSTFS_ACCESS_KEY RUSTFS_SECRET_KEY
storage=$(docker run --rm -d -p 127.0.0.1::9000 --user 10001:10001 --cap-drop ALL \
  --security-opt no-new-privileges:true --tmpfs /data:rw,uid=10001,gid=10001,size=256m \
  -e RUSTFS_ACCESS_KEY -e RUSTFS_SECRET_KEY -e RUSTFS_OBS_LOG_DIRECTORY=/tmp \
  -e RUSTFS_ADDRESS=:9000 -e RUSTFS_CONSOLE_ENABLE=false "$storage_image" /data)
OBJECT_STORAGE_ENDPOINT="http://$(docker port "$storage" 9000/tcp)"
export OBJECT_STORAGE_ENDPOINT OBJECT_STORAGE_BUCKET=histae-ci OBJECT_STORAGE_REGION=us-east-1
export OBJECT_STORAGE_ACCESS_KEY="$RUSTFS_ACCESS_KEY" OBJECT_STORAGE_SECRET_KEY="$RUSTFS_SECRET_KEY"
unset RUSTFS_ACCESS_KEY RUSTFS_SECRET_KEY
curl -fsS --retry 30 --retry-all-errors --retry-delay 1 --max-time 3 --output /dev/null "$OBJECT_STORAGE_ENDPOINT/health/ready"
printf 'user = "%s:%s"\n' "$OBJECT_STORAGE_ACCESS_KEY" "$OBJECT_STORAGE_SECRET_KEY" |
  curl -K - --aws-sigv4 aws:amz:us-east-1:s3 -fsS -X PUT --output /dev/null "$OBJECT_STORAGE_ENDPOINT/$OBJECT_STORAGE_BUCKET"
cargo test --locked --features redis-integration --test redis_integration -- --test-threads=1 --nocapture
cargo test --locked --features postgres-integration --test media_integration s3_put_presign_and_idempotent_delete_work_against_local_storage

# Exercise the same internal TLS gateway used by photo exports.
gateway_image=$(awk '$1 == "image:" && $2 ~ /^caddy:/ {print $2; exit}' compose.production.yaml)
docker network connect --alias rustfs "$network" "$storage"
openssl req -x509 -newkey rsa:2048 -nodes -days 1 -subj /CN=storage.test \
  -addext subjectAltName=DNS:storage.test -keyout "$work/server.key" -out "$work/server.crt" 2>/dev/null
gateway=$(docker run --rm -d --network "$network" --network-alias storage.test \
  --user "$(id -u):$(id -g)" -e OBJECT_STORAGE_BUCKET -e XDG_CONFIG_HOME=/tmp -e XDG_DATA_HOME=/tmp \
  -v "$PWD/docker/storage-gateway/common.caddy:/etc/caddy/common.caddy:ro" \
  -v "$PWD/docker/storage-gateway/internal.Caddyfile:/etc/caddy/Caddyfile:ro" \
  -v "$work/server.key:/etc/caddy/tls/server.key:ro" -v "$work/server.crt:/etc/caddy/tls/server.crt:ro" \
  --entrypoint caddy "$gateway_image" run --config /etc/caddy/Caddyfile --adapter caddyfile)
docker run --rm -i --network "$network" -e OBJECT_STORAGE_BUCKET -e OBJECT_STORAGE_ACCESS_KEY \
  -e OBJECT_STORAGE_SECRET_KEY -v "$work/server.crt:/tmp/ca.crt:ro" --entrypoint sh "$storage_image" -eu <<'SH'
signed() {
  printf 'user = "%s:%s"\n' "$OBJECT_STORAGE_ACCESS_KEY" "$OBJECT_STORAGE_SECRET_KEY" |
    curl -K - --aws-sigv4 aws:amz:us-east-1:s3 -fsS --cacert /tmp/ca.crt --max-time 10 "$@"
}
bucket="https://storage.test/$OBJECT_STORAGE_BUCKET"
photo="$bucket/profile-photos/test/photo.webp"
signed --retry 5 --retry-connrefused -X PUT --data-binary 'test-photo' "$photo"
test "$(signed "$photo")" = test-photo
test "$(curl -sS --cacert /tmp/ca.crt -o /dev/null -w '%{http_code}' "$photo")" = 403
test "$(curl -sS --cacert /tmp/ca.crt -o /dev/null -w '%{http_code}' "$bucket/")" = 405
signed -X DELETE "$photo"
SH
echo 'Internal gateway accepted the signed photo read and rejected anonymous reads and bucket listing.'
