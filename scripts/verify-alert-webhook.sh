#!/usr/bin/env bash
# A synthetic alert and its receiver share a loopback-only network namespace.
set -euo pipefail
cd "$(dirname "$0")/.."
image=$(awk '/image: prom\/alertmanager:/ {print $2; exit}' docker-compose.observability.yml)
node_image=$(awk '$1 == "FROM" && $2 ~ /^node:/ {print $2; exit}' Dockerfile)
work=$(mktemp -d)
manager=
cleanup() {
  if [[ -n "$manager" ]]; then docker stop "$manager" >/dev/null || true; fi
  rm -f "$work/webhook" "$work/config.yml"
  rmdir "$work"
}
trap cleanup EXIT
printf 'http://127.0.0.1:8080/alerts\n' > "$work/webhook"
# Keep the real routing, inhibition and notification settings. Shorten timers only.
sed -e 's/group_wait: 15s/group_wait: 1s/' -e 's/group_interval: 5m/group_interval: 2s/' \
  observability/alertmanager/webhook.yml > "$work/config.yml"
chmod 644 "$work/webhook" "$work/config.yml"
manager=$(docker run --rm -d --network none --cap-drop ALL \
  -v "$work/webhook:/run/secrets/histae_alert_webhook:ro" \
  -v "$work/config.yml:/etc/alertmanager/alertmanager.yml:ro" \
  "$image" --config.file=/etc/alertmanager/alertmanager.yml \
  --web.listen-address=127.0.0.1:9093 --cluster.listen-address=)
docker run --rm -i --network "container:$manager" --user node --cap-drop ALL \
  --read-only -e HISTAE_TEST_ALERT_ISOLATED=true "$node_image" node --input-type=module < scripts/verify-alert-webhook.mjs
