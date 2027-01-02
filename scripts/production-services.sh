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

histae_verify_schema() {
  local result
  result=$(histae_production_sql "$@" <<'SQL'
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
  ) || return 1
  if [[ $result != $'13\n4' ]]; then
    echo 'Contraintes ou déclencheurs absents ou désactivés' >&2
    return 1
  fi
  echo '13 contraintes validées et 4 déclencheurs actifs.'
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
histae_check_existing_database() {
  local root=$1 running populated
  shift
  running=$("$@" ps --status running -q postgres) || return 1
  if [[ -z $running ]]; then
    # A stopped or removed container can still have a populated volume.
    "$@" up -d --no-deps --no-build --no-recreate --wait --wait-timeout 180 postgres || return 1
  fi
  # A fresh volume contains extensions but no application relations.
  populated=$(histae_production_sql "$@" <<'SQL'
SELECT EXISTS (
  SELECT FROM pg_class c
  WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r','p','v','m','S','f')
    AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.classid='pg_class'::regclass
                    AND d.objid=c.oid AND d.deptype='e')
);
SQL
  ) || return 1
  case $populated in
    f) return 0 ;;
    t) histae_check_integrity "$root" "$@" && histae_verify_schema "$@" ;;
    *) echo 'État du schéma PostgreSQL indéterminé.' >&2; return 1 ;;
  esac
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
