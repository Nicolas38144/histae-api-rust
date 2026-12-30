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
cleanup() {
  if [[ -n "$valkey" ]]; then docker stop "$valkey" >/dev/null || true; fi
  if [[ -n "$storage" ]]; then docker stop "$storage" >/dev/null || true; fi
  rm -f "$work/compose.env" "$work/metrics" "$work/webhook"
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
for mode in dev production; do
  files=(-f compose.yaml -f "compose.$mode.yaml")
  if [[ $mode == production ]]; then files+=(-f compose.production-observability.yaml); fi
  docker compose --env-file "$HISTAE_ENV_FILE" "${files[@]}" --profile jobs config --format json |
    jq -e '.services | [.api, ."outbox-worker", .maintenance] |
      all(. != null and (.environment.POSTGRES_POOL_MAX // "12") == "12")' >/dev/null
  docker compose --env-file "$HISTAE_ENV_FILE" "${files[@]}" -f compose.alert-webhook.yaml config --quiet
done
printf 'test-only' > "$work/metrics"
docker run --rm -v "$work/metrics:/run/secrets/histae_metrics_token:ro" \
  -v "$PWD/observability/prometheus:/etc/prometheus:ro" \
  --entrypoint promtool "$prometheus_image" check config \
  /etc/prometheus/prometheus.yml /etc/prometheus/prometheus.container.yml \
  /etc/prometheus/prometheus.dev.yml /etc/prometheus/prometheus.production.yml
docker run --rm -v "$PWD/observability/prometheus:/rules:ro" -w /rules \
  --entrypoint promtool "$prometheus_image" test rules alerts.test.yml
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
