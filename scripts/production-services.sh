#!/usr/bin/env bash
# Fonctions communes aux déploiements de la pile. L'appelant fournit sa commande Compose.

histae_gateway_permissions() {
  local root=$1 check_only=$2 file mode
  for file in "$root"/docker/storage-gateway/{Caddyfile,internal.Caddyfile,common.caddy}; do
    if [[ ! -f $file || -L $file || $(stat -c %h -- "$file") != 1 ]]; then
      echo "Fichier Caddy absent ou lié à un autre fichier — $file" >&2
      return 1
    fi
    mode=$(stat -c %a -- "$file")
    if (( (8#$mode & 0444) != 0444 )); then
      if "$check_only"; then
        echo "Vérifier la lecture de $file par Caddy (101:101). Aucune permission modifiée." >&2
      else
        # Fichiers de configuration publics uniquement. Ne jamais modifier les clés TLS.
        chmod a+r -- "$file" || return 1
        echo "Lecture de la configuration rétablie pour Caddy — $file"
      fi
    fi
  done
}

histae_recreate_services() {
  local observe=$1
  shift
  local services=(storage-internal)
  if "$observe"; then services+=(grafana); fi
  echo "Recréation ciblée de ${services[*]}"
  "$@" up -d --no-build --no-deps --force-recreate --wait --wait-timeout 180 "${services[@]}"
}

histae_verify_production() {
  local observe=$1 service state statuses
  shift
  local required=(postgres valkey rustfs storage-gateway storage-internal photo-codec store-verifier api outbox-worker)
  if "$observe"; then required+=(prometheus grafana); fi

  echo 'Contrôle du bucket avec les droits de l’API'
  "$@" exec -T api /app/bin/storage-init || return 1
  if "$observe"; then
    echo 'Contrôle de la base Grafana'
    "$@" exec -T grafana wget -T 10 -qO- http://127.0.0.1:3000/monitoring/grafana/api/health |
      grep -Eq '"database"[[:space:]]*:[[:space:]]*"ok"' || return 1
  fi
  # Une ancienne passerelle renvoie 405 et un bucket exposé peut renvoyer 200.
  # Ne demander aucun objet réel et ne jamais suivre une redirection.
  "$@" exec -T api node - "$observe" <<'JS' || return 1
const observe = process.argv[2] === "true";
const start = Date.now();
const request = url => fetch(url, {signal: AbortSignal.timeout(6000), redirect: "error"});
async function read(url) {
  const response = await request(url);
  if (!response.ok) throw new Error();
  return response.json();
}
async function check() {
  let stage;
  for (let attempt = 0; attempt < 16; ++attempt) {
    try {
      const base = "http://127.0.0.1:8080";
      stage = "/health/live";
      if ((await read(base + stage)).status !== "ok") throw new Error();
      stage = "/health/ready";
      if ((await read(base + stage)).status !== "ready") throw new Error();
      stage = "/api/legal/documents (quatre publications requises)";
      const {documents} = await read(base + "/api/legal/documents");
      if (!Array.isArray(documents) || documents.length !== 4 ||
          documents.some(d => !d.consent_type || !d.required_document_version) ||
          new Set(documents.map(d => d.consent_type)).size !== 4) throw new Error();
      stage = "refus des lectures anonymes par storage-internal";
      const bucket = process.env.OBJECT_STORAGE_BUCKET || "histae-photos";
      const probe = new URL("/" + bucket + "/profile-photos/deployment-check", process.env.OBJECT_STORAGE_ENDPOINT);
      const denied = await request(probe);
      await denied.body?.cancel();
      if (denied.status !== 403) throw new Error();
      if (observe) {
        stage = "collecte Prometheus de l’API";
        const targets = await read("http://prometheus:9090/monitoring/prometheus/api/v1/targets?state=active");
        const api = targets.data.activeTargets.filter(t => t.labels.job === "histae-api");
        if (!api.length || !api.every(t => t.health === "up" && Date.parse(t.lastScrape) >= start)) throw new Error();
      }
      console.log("Contrôles HTTP réussis");
      return;
    } catch {
      if (Date.now() - start > 60000 || attempt === 15) break;
      await new Promise(resolve => setTimeout(resolve, 3000));
    }
  }
  console.error("Échec du contrôle de production — " + stage);
  process.exitCode = 1;
}
check();
JS
  statuses=$("$@" ps --status running --format '{{.Service}} {{.Health}}') || return 1
  for service in "${required[@]}"; do
    state=$(awk -v service="$service" '$1 == service {print ($2 == "" ? "running" : $2)}' <<<"$statuses")
    # Le worker n'expose pas de healthcheck HTTP.
    if [[ $state != healthy && ! ( $service == outbox-worker && $state == running ) ]]; then
      echo "Service absent, dupliqué ou indisponible — $service" >&2
      return 1
    fi
  done
  echo "Services vérifiés — ${required[*]}"
}
