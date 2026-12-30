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
alertmanager_image=$(awk '/image: prom\/alertmanager:/ {print $2; exit}' docker-compose.observability.yml)
work=$(mktemp -d)
valkey=
storage=
network=
replicas=()
cleanup() {
  if (( ${#replicas[@]} )); then docker stop -t 1 "${replicas[@]}" >/dev/null || true; fi
  if [[ -n "$network" ]]; then docker network rm "$network" >/dev/null || true; fi
  if [[ -n "$valkey" ]]; then docker stop "$valkey" >/dev/null || true; fi
  if [[ -n "$storage" ]]; then docker stop "$storage" >/dev/null || true; fi
  rm -f "$work/dashboard.yml" "$work/compose.env" "$work/metrics" "$work/webhook"
  rmdir "$work"
}
trap cleanup EXIT
export HISTAE_ENV_FILE="$work/compose.env"
for key in $(grep -hoE '\$\{[A-Z_0-9]+:\?' compose*.yaml | cut -d'{' -f2 | cut -d: -f1 | sort -u); do
  printf '%s=%s\n' "$key" "$(openssl rand -hex 32)"
done > "$HISTAE_ENV_FILE"
export HISTAE_ALERT_WEBHOOK_FILE="$work/webhook"
printf 'http://127.0.0.1:8080/alerts\n' > "$HISTAE_ALERT_WEBHOOK_FILE"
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
    .prometheus == null and .alertmanager == null and .grafana == null' >/dev/null
for mode in dev production; do
  files=(-f compose.yaml -f "compose.$mode.yaml")
  if [[ $mode == production ]]; then files+=(-f compose.production-observability.yaml); fi
  docker compose --env-file "$HISTAE_ENV_FILE" "${files[@]}" --profile jobs config --format json |
    jq -e '.services |
      select(.maintenance.environment.POSTGRES_USER == "histae_maintenance" and
             (.maintenance.environment.POSTGRES_PASSWORD | length) > 0 and
             .maintenance.environment.POSTGRES_PASSWORD == .postgres.environment.HISTAE_BOOTSTRAP_MAINTENANCE_PASSWORD and
             .maintenance.environment.POSTGRES_PASSWORD != .api.environment.POSTGRES_PASSWORD) |
      [.api, ."outbox-worker", .maintenance] |
      all(. != null and (.stop_grace_period == "1m0s" or .stop_grace_period == "60s") and (.environment.POSTGRES_POOL_MAX // "12") == "12")' >/dev/null
  docker compose --env-file "$HISTAE_ENV_FILE" "${files[@]}" -f compose.alert-webhook.yaml config --quiet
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
docker run --rm -v "$PWD/observability/alertmanager:/etc/alertmanager:ro" \
  --entrypoint amtool "$alertmanager_image" check-config /etc/alertmanager/alertmanager.yml
bash scripts/verify-alert-webhook.sh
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
