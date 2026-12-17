#!/usr/bin/env bash
# One-off production recovery for this 006 installation, when the old API is gone.
set -euo pipefail
umask 077
die() { echo "Arrêt — $*" >&2; exit 1; }
[[ $EUID -eq 0 && -f db/007_legal_catalog.sql && -f .env ]] || die 'Lancer avec sudo depuis histae-api-rust'
[[ ! -L .maintenance-production.lock ]] || die 'Verrou invalide'
exec 9>>.maintenance-production.lock
flock -w 120 9 || die 'Maintenance en cours'
prod() { docker compose --env-file .env -f compose.yaml -f compose.production.yaml -f compose.production-observability.yaml "$@"; }
sql() {
  prod exec -T postgres sh -ec 'exec psql -X -qAt -v ON_ERROR_STOP=1 -U histae_migrate -d "$POSTGRES_DB" -c "$1"' sh "$1" </dev/null
}
proofs() {
  sql 'COPY (SELECT to_jsonb(c)::text FROM public.user_consent c ORDER BY event_sequence) TO STDOUT' | sha256sum
}
prod config --quiet
running=$(prod ps --status running -q api outbox-worker)
[[ -z $running ]] || die 'API ou worker déjà en marche'
[[ $(sql 'SELECT max(version) FROM public.histae_migration') == 6 ]] || die 'Base différente de 006'
[[ $(sql "SELECT count(*) FROM public.legal_publication WHERE NOT managed AND require_explicit AND document_version='v1'") == 4 ]] || die 'Catalogue différent'
[[ $(sql 'SELECT count(*) FROM public.user_consent') == 16 ]] || die 'Nombre de preuves différent'
safe=$(mktemp -d /root/histae-007.XXXXXXXX)
echo "Dossier de reprise $safe"
install -m 600 .env "$safe/old.env"
dump="$safe/before-007.dump"
python3 - "$safe/old.env" > "$dump.legal.json" <<'PY'
import json, re, sys
from pathlib import Path
lines = Path(sys.argv[1]).read_text().splitlines()
def get(key):
    values = [line.partition('=')[2].strip() for line in lines if re.match(r'^\s*(?:export\s+)?'+key+r'\s*=', line)]
    if len(values) != 1 or not re.fullmatch(r'[A-Za-z0-9._/-]{1,128}', values[0]):
        sys.exit('Valeur manquante, dupliquée ou complexe — '+key)
    return values[0]
docs = []
for prefix, kind in [('TERMS_OF_SERVICE','terms_of_service_acceptance'),
                     ('PRIVACY_POLICY','privacy_notice_acknowledgement'),
                     ('SENSITIVE_DATA_CONSENT','sensitive_data_consent'),
                     ('LOCATION_CONSENT','location_consent')]:
    version, date = get(prefix+'_VERSION'), get(prefix+'_DOCUMENT_DATE')
    if version != 'v1' or date != '2026-10-26':
        sys.exit('Édition ou date différente du catalogue attendu — '+prefix)
    docs.append(dict(consent_type=kind, required_document_version=version, document_date=date))
print(json.dumps(dict(documents=docs, review_reference=get('LEGAL_REVIEW_REFERENCE'))))
PY
proofs > "$safe/before.sha256"
prod exec -T postgres sh -ec 'exec pg_dump -Fc -U "$POSTGRES_USER" -d "$POSTGRES_DB"' </dev/null > "$dump"
prod exec -T postgres pg_restore --list < "$dump" > "$safe/contents"
grep -q 'TABLE DATA public user_consent ' "$safe/contents" || die 'Table des preuves absente de la sauvegarde'
sha256sum "$dump" "$dump.legal.json" > "$safe/files.sha256"
sha256sum --check "$safe/files.sha256"
proofs > "$safe/at-import.sha256"
cmp "$safe/before.sha256" "$safe/at-import.sha256"
echo 'Import du catalogue validé pour 006…'
prod run --rm --no-deps -T migrate --legal-import < "$dump.legal.json"
[[ $(sql 'SELECT EXISTS(SELECT FROM public.histae_migration WHERE version=7)') == t ]] || die 'Migration 007 absente'
proofs > "$safe/after.sha256"
cmp "$safe/before.sha256" "$safe/after.sha256" || die 'Preuves modifiées'
[[ $(sql "SELECT count(*) FROM public.legal_publication WHERE document_version='v1' AND document_date=DATE '2026-10-26' AND require_explicit AND review_reference IS NOT NULL") == 4 ]] || die 'Contrôle des publications en échec'
echo '007 validée, 16 preuves identiques, quatre éditions v1 en mode strict.'
prod up -d --no-build --wait --wait-timeout 300 </dev/null
prod exec -T api node -e '
(async () => {
  const local="http://127.0.0.1:8080";
  const ready=await fetch(local+"/health/ready");
  if (!ready.ok || (await ready.json()).status!=="ready") throw Error("API indisponible");
  const old=JSON.parse(require("node:fs").readFileSync(0,"utf8")).documents;
  const r=await fetch(local+"/api/legal/documents");
  if (!r.ok) throw Error("Catalogue HTTP "+r.status);
  const {documents}=await r.json();
  if (documents.length!==4 || old.some(d=>!documents.some(n=>n.consent_type===d.consent_type && n.required_document_version===d.required_document_version && n.document_date===d.document_date && !("review_reference" in n)))) throw Error("Catalogue public différent");
  console.log("API ready — catalogue public vérifié");
})().catch(err=>{console.error(err.message); process.exitCode=1})' < "$dump.legal.json"
prod ps api outbox-worker
echo "Reprise terminée. Sauvegardes privées dans $safe"
