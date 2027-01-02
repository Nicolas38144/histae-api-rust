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

histae_production_sql() {
  "$@" exec -T postgres sh -ec \
    'exec psql -X -qAt -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB"'
}

# Share the exact list of recognized histories with db-migrate. The migrator
# repeats this check under an exclusive lock before changing the schema.
histae_postgres_history() {
  local root=$1 version query
  shift
  query=$(cat "$root/src/infra/migrations/history.sql") || return 1
  version=$(histae_production_sql "$@" <<SQL
BEGIN READ ONLY;
SELECT to_regclass('public.histae_migration') IS NOT NULL AS registry \gset
\if :registry
$query
\else
\echo none
\endif
COMMIT;
SQL
  ) || return 1
  case $version in
    none|16|17) printf '%s\n' "$version" ;;
    *) echo 'Historique PostgreSQL non reconnu. Registre à conserver pour diagnostic.' >&2; return 1 ;;
  esac
}

# Une sortie vide, tronquée, répétée ou non numérique doit également bloquer.
histae_check_integrity() {
  local root=$1 results expected
  shift
  results=$(histae_production_sql "$@" < "$root/scripts/check-postgres-integrity.sql") || return 1
  printf '%s\n' "$results"
  expected=$(printf '%s|0\n' billing_store_subscription chat_message content_moderation_case \
    continuation_reservation match_init match_state photo_upload_request user_presence)
  if [[ $(LC_ALL=C sort <<<"$results") != "$expected" ]]; then
    echo 'Intégrité en échec. Huit tables avec zéro anomalie sont attendues.' >&2
    return 1
  fi
}

histae_postgres_backup() {
  local archive=$1
  shift
  "$@" exec -T postgres sh -ec \
    'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' > "$archive.partial" || return 1
  "$@" exec -T postgres pg_restore --file=/dev/null < "$archive.partial" || return 1
  mv "$archive.partial" "$archive" || return 1
  sha256sum "$archive" > "$archive.sha256" || return 1
  sha256sum -c "$archive.sha256"
}

# For Compose restarts, including recovery when api and outbox-worker are down.
histae_prepare_legacy_upgrade() (
  local root=$1 running version base safe
  shift
  umask 077
  running=$("$@" ps --status running -q postgres) || return 1
  if [[ -z $running ]]; then
    # A stopped or removed container can still have a populated volume.
    "$@" up -d --no-deps --no-build --no-recreate --wait --wait-timeout 180 postgres || return 1
  fi
  version=$(histae_postgres_history "$root" "$@") || return 1
  [[ $version != none ]] || return 0
  echo "Registre PostgreSQL 0$version reconnu. Vérification avant reprise."
  histae_check_integrity "$root" "$@" || return 1
  base=$(realpath -m "${HISTAE_BACKUP_DIR:-$HOME/histae-backups}") || return 1
  root=$(realpath "$root") || return 1
  if [[ $base == "$root" || $base == "$root/"* ]]; then
    echo 'Stocker les sauvegardes hors du dépôt API.' >&2
    return 1
  fi
  mkdir -p "$base" || return 1
  safe=$(mktemp -d "$base/upgrade-XXXXXXXX") || return 1
  echo "Dossier privé à conserver — $safe"
  histae_postgres_backup "$safe/before-deploy.dump" "$@"
)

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
