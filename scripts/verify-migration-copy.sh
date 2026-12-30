#!/usr/bin/env bash
# À lancer depuis histae-api-rust sur la machine de test.
set +x
set -euo pipefail
umask 077
readonly latest_version=15
die() { printf 'Arrêt — %s\n' "$*" >&2; exit 1; }
[[ $# == 3 && $1 != --fixture-v@(11|[45689]) || $# == 4 && $1 == --fixture-v@(11|[45689]) ]] || die 'Arguments attendus : archive.dump ou --fixture, puis ID_IMAGE_POSTGRES et ID_IMAGE_API. Pour --fixture-v4, --fixture-v5, --fixture-v6, --fixture-v8, --fixture-v9 ou --fixture-v11 ajouter ID_IMAGE_API_SOURCE'
archive=$1
pg=$2
api=$3
fixture=false
if [[ $archive == --fixture || $archive == --fixture-v@(11|[45689]) ]]; then
  fixture=true
else
  [[ -f $archive && -r $archive ]] || die 'Fichier de sauvegarde absent ou illisible'
  [[ $(head -c 5 -- "$archive") == PGDMP ]] || die 'Archive pg_dump -Fc requise'
fi
[[ -f db/000_bootstrap_postgres.sql && -f docker/postgres/init-roles.sh ]] || die 'Se placer dans histae-api-rust'
for image in "${@:2}"; do
  [[ $image =~ ^sha256:[a-f0-9]{64}$ ]] || die 'Utiliser les identifiants complets des images locales'
done
# Aucun contexte Docker distant, aucun accès Compose ou fichier .env.
local_docker() { docker --host unix:///var/run/docker.sock "$@"; }
local_docker image inspect "${@:2}" >/dev/null
work=$(mktemp -d)
cid=
cleanup() {
  if [[ -n $cid ]] && ! local_docker rm -fv "$cid" >/dev/null; then
    echo "Vérifier le nettoyage du conteneur de test $cid" >&2
  fi
  rm -f -- "$work"/{pg.env,migrate.env,avant,apres,registre1,registre2,fixture.dump}
  rmdir -- "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM
pass=$(openssl rand -hex 32)
{
  echo POSTGRES_USER=histae_admin
  echo POSTGRES_DB=histae_copy
  echo POSTGRES_INITDB_ARGS=--auth-host=scram-sha-256
  echo "POSTGRES_PASSWORD=$(openssl rand -hex 32)"
  echo "HISTAE_BOOTSTRAP_MIGRATE_PASSWORD=$pass"
  for role in APP PHONE_SYNC OUTBOX MAINTENANCE; do
    echo "HISTAE_BOOTSTRAP_${role}_PASSWORD=$(openssl rand -hex 32)"
  done
} >"$work/pg.env"
{
  printf '%s\n' ENV=test POSTGRES_HOST=127.0.0.1 POSTGRES_PORT=5432 POSTGRES_DB=histae_copy \
    POSTGRES_USER=histae_migrate POSTGRES_SSLMODE=disable POSTGRES_POOL_MAX=1
  echo "POSTGRES_PASSWORD=$pass"
} >"$work/migrate.env"
unset pass
echo '[1/5] Création du PostgreSQL temporaire sans réseau'
cid=$(local_docker run -d --rm --pull never --network none --log-driver none \
  --name "histae-copy-$(openssl rand -hex 8)" --env-file "$work/pg.env" \
  --mount type=volume,dst=/var/lib/postgresql \
  --mount "type=bind,src=$PWD/db,dst=/etc/histae/db,readonly" \
  --mount "type=bind,src=$PWD/docker/postgres/init-roles.sh,dst=/docker-entrypoint-initdb.d/001_roles.sh,readonly" \
  "$pg" postgres -c shared_preload_libraries=pg_stat_statements)
echo "Conteneur temporaire $cid"
[[ $(local_docker inspect -f '{{.HostConfig.NetworkMode}}' "$cid") == none ]] || die 'Isolation réseau absente'
for ((i=0;i<120;i++)); do
  if local_docker exec "$cid" pg_isready -h 127.0.0.1 -U histae_admin -d histae_copy >/dev/null 2>&1; then break; fi
  sleep 1
done
((i<120)) || die 'PostgreSQL indisponible'
sql() { local_docker exec -i "$cid" psql -X -qAt -v ON_ERROR_STOP=1 -U histae_admin -d histae_copy "$@"; }
migrate() {
  local image=${1:-$api} database=${2:-histae_copy}
  # La clé passe sur stdin, sans fichier, argument ou métadonnée Docker.
  { printf '%s\n' "$rehearsal_key"; printf '%s' "${catalog:-}"; } | local_docker run -i --pull never --rm \
    --network "container:$cid" --env-file "$work/migrate.env" --log-driver none \
    --user 1000:1000 --read-only --cap-drop ALL --security-opt no-new-privileges:true \
    -e "POSTGRES_DB=$database" --entrypoint /bin/sh "$image" -ec '
      IFS= read -r PHONE_HASH_KEY
      export PHONE_HASH_KEY
      exec /app/bin/db-migrate "$@"
    ' -- ${catalog:+--legal-import}
}
unset rehearsal_key catalog
# Test de non-régression. Toute la fixture reste sur ce serveur jetable.
if $fixture; then
  archive=$work/fixture.dump
  rehearsal_key=$(openssl rand -hex 32)
  local_docker exec "$cid" createdb -U histae_admin -T histae_copy histae_fixture
  local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<'SQL'
BEGIN;
SET LOCAL histae.seed_fake_users='off';
\i /etc/histae/db/001_schema_postgres.sql
\i /etc/histae/db/002_insert_postgres.sql
WITH fixture AS (
  INSERT INTO user_account(phone_number_hash, phone_number_encrypted)
  VALUES ('histae-restore-fixture',''::bytea) RETURNING user_id
)
INSERT INTO user_consent(user_id,consent_type,granted,document_version)
SELECT user_id,'location_consent',true,'fixture-v1' FROM fixture;
-- A historical NULL must not become eligible for first entry after 010.
INSERT INTO user_profile(user_id, firstname, birthdate, sex, bio)
SELECT user_id, 'Fixture', DATE '1990-01-01', NULL, 'Existing biography'
FROM user_account WHERE phone_number_hash='histae-restore-fixture';
COMMIT;
SQL
  # Même liaison que dans une archive déjà initialisée, avec une clé fictive.
  local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<SQL
INSERT INTO phone_blocklist_control(singleton, key_fingerprint)
VALUES (true, encode(hmac('histae:phone-blocklist:key-check:v1'::bytea,
                         decode('$rehearsal_key', 'hex'), 'sha256'), 'hex'));
SQL
  if [[ $1 == --fixture-v@(11|[89]) ]]; then
    catalog='{"review_reference":"review-test","documents":[
      {"consent_type":"terms_of_service_acceptance","required_document_version":"fixture-v1","document_date":null},
      {"consent_type":"privacy_notice_acknowledgement","required_document_version":"fixture-v1","document_date":null},
      {"consent_type":"sensitive_data_consent","required_document_version":"fixture-v1","document_date":null},
      {"consent_type":"location_consent","required_document_version":"fixture-v1","document_date":"2026-10-26"}]}'
    migrate "$4" histae_fixture
    unset catalog
    local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<'SQL'
UPDATE legal_publication SET require_explicit=consent_type IN ('location_consent','terms_of_service_acceptance');
INSERT INTO user_consent(user_id,consent_type,granted,document_version,document_language,document_confirmed)
  SELECT user_id,'sensitive_data_consent',true,'fixture-v1','it',true FROM user_account;
SQL
  elif [[ $1 == --fixture-v[456] ]]; then
    migrate "$4" histae_fixture
    local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<'SQL'
INSERT INTO legal_publication VALUES ('location_consent','fixture-v1');
INSERT INTO user_consent(user_id,consent_type,granted,document_version,document_language,document_confirmed)
  SELECT user_id,'sensitive_data_consent',true,'fixture-v1','it',true FROM user_account;
SQL
    if [[ $1 == --fixture-v[56] ]]; then
      local_docker exec "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture \
        -c "UPDATE legal_publication SET require_explicit=true WHERE consent_type='location_consent'"
    fi
  fi
  if [[ $1 == --fixture-v6 ]]; then
    local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<'SQL'
INSERT INTO legal_publication(consent_type,document_version,managed)
  VALUES ('privacy_notice_acknowledgement','fixture-v2',true);
INSERT INTO legal_publication_history(consent_type,document_version,previous_version,published_at)
  VALUES ('privacy_notice_acknowledgement','fixture-v2','fixture-v1',now());
SQL
  fi
  local_docker exec "$cid" pg_dump -U histae_admin -d histae_fixture -Fc > "$archive"
fi

echo '[2/5] Restauration transactionnelle avec propriétaires et droits'
if ! local_docker exec -i "$cid" pg_restore --exit-on-error --single-transaction \
    -U histae_admin -d histae_copy <"$archive" 2>/dev/null; then
  die 'Échec de restauration. Vérifier archive, espace, versions, propriétaires et rôles. Détails SQL masqués.'
fi
[[ $(sql -c "SELECT to_regclass('public.user_account') IS NOT NULL AND to_regclass('public.user_consent') IS NOT NULL") == t ]] || die 'Schéma Histae incomplet'
# A current backup already contains a ledger and possibly explicit proofs.
previous=0
if [[ $(sql -c "SELECT to_regclass('public.histae_migration') IS NOT NULL") == t ]]; then
  previous=$(sql -c 'SELECT max(version) FROM public.histae_migration')
  if [[ $1 == --fixture-v@(11|[45689]) ]]; then
    [[ $previous == "${1##*v}" ]] || die 'Version de la fixture source incorrecte'
  fi
  if [[ ! $previous =~ ^[1-9][0-9]{0,9}$ ]] || ((previous < 4 || previous > latest_version)); then
    die 'Version de départ non couverte par cette répétition'
  fi
fi
[[ $(sql -c "SELECT pg_get_userbyid(relowner) FROM pg_class WHERE oid='public.user_account'::regclass") == histae_migrate ]] || die 'Propriétaire de user_account inattendu'
snapshot() {
  sql <<'SQL'
SELECT format('SELECT %L, count(*) FROM %I.%I;', tablename, schemaname, tablename)
FROM pg_tables WHERE schemaname='public' AND tablename NOT IN ('histae_migration','legal_publication','legal_publication_history','legal_review_reference_history','legal_mode_history','realtime_loss','legal_translation','legal_document','legal_edition','legal_draft')
ORDER BY tablename
\gexec
SQL
}
# Hash every event, including its identity, timestamps and withdrawal. Before 003
# the only expected change is the explicit default for document_confirmed.
proofs() {
  sql -c "COPY (SELECT sha256(convert_to((jsonb_build_object('document_confirmed',false) || to_jsonb(c))::text,'UTF8'))
    FROM public.user_consent c ORDER BY event_sequence) TO STDOUT" | sha256sum
}
history() {
  sql -c "COPY (SELECT sha256(convert_to((jsonb_build_object('review_reference',null) || to_jsonb(h))::text,'UTF8'))
    FROM public.legal_publication_history h WHERE published_at IS NOT NULL ORDER BY consent_type,document_version) TO STDOUT" | sha256sum
}
corrections() {
  sql -c "COPY (SELECT sha256(convert_to(to_jsonb(h)::text,'UTF8'))
    FROM public.legal_review_reference_history h ORDER BY id) TO STDOUT" | sha256sum
}
modes() {
  sql -c "COPY (SELECT sha256(convert_to(to_jsonb(h)::text,'UTF8'))
    FROM public.legal_mode_history h ORDER BY id) TO STDOUT" | sha256sum
}
profile_values() {
  sql -c "COPY (SELECT sha256(convert_to((to_jsonb(p)-'sex_locked'-'identity_revision')::text,'UTF8'))
    FROM public.user_profile p ORDER BY user_id) TO STDOUT" | sha256sum
}
identity_locks() {
  sql -c "COPY (SELECT user_id,sex_locked,identity_revision FROM public.user_profile ORDER BY user_id) TO STDOUT" | sha256sum
}
legal_archive() {
  sql -c "COPY (SELECT sha256(convert_to(to_jsonb(t)::text,'UTF8')) FROM public.legal_translation t
    ORDER BY consent_type,document_version,document_language) TO STDOUT" | sha256sum
}
content_snapshot() {
  sql -c "COPY (SELECT sha256(convert_to(jsonb_build_array(to_jsonb(c),to_jsonb(e),to_jsonb(d))::text,'UTF8'))
    FROM public.legal_document c JOIN public.legal_edition e USING(slug)
    LEFT JOIN public.legal_draft d USING(slug) ORDER BY c.slug,e.version) TO STDOUT" | sha256sum
}
before_content=''
if ((previous >= 12)); then before_content=$(content_snapshot); fi
before_profiles=$(profile_values)
before_locks=''
before_archive=''
if ((previous >= 10)); then before_locks=$(identity_locks); fi
if ((previous >= 11)); then before_archive=$(legal_archive); fi
before_modes=$(sha256sum </dev/null)
if ((previous >= 9)); then before_modes=$(modes); fi
before_corrections=$(sha256sum </dev/null)
if ((previous >= 8)); then before_corrections=$(corrections); fi
before_proofs=$(proofs)
if ((previous >= 6)); then before_history=$(history); fi
if ((previous >= 7)); then
  before_catalog=$(sql -c 'SELECT to_jsonb(p) FROM public.legal_publication p ORDER BY consent_type')
elif $fixture; then
  catalog='{"review_reference":"review-test","documents":[
    {"consent_type":"terms_of_service_acceptance","required_document_version":"fixture-v1","document_date":"2026-10-26"},
    {"consent_type":"privacy_notice_acknowledgement","required_document_version":"fixture-v2","document_date":null},
    {"consent_type":"sensitive_data_consent","required_document_version":"fixture-v1","document_date":null},
    {"consent_type":"location_consent","required_document_version":"fixture-v1","document_date":"2026-10-26"}]}'
else
  [[ -s ${archive}.legal.json ]] || die 'Fichier compagnon .legal.json manquant'
  (( $(wc -c < "${archive}.legal.json") <= 16384 )) || die 'Fichier compagnon trop volumineux'
  catalog=$(cat -- "${archive}.legal.json")
fi
if ((previous)); then
  previous_modes=$(sql -c "SELECT consent_type,document_version,coalesce((to_jsonb(p)->>'require_explicit')::boolean,false)
    FROM public.legal_publication p ORDER BY consent_type")
  before_ledger=$(sql -c "SELECT version,checksum,applied_at FROM public.histae_migration ORDER BY version")
fi
loss_rows=0
if ((previous >= 5)); then loss_rows=$(sql -c 'SELECT count(*) FROM public.realtime_loss'); fi
snapshot >"$work/avant"
echo "Nombre de tables contrôlées $(wc -l <"$work/avant")"
if $fixture; then
  grep -Fxq 'user_profile|1' "$work/avant" || die 'Profil historique témoin absent'
fi
if [[ $1 == --fixture-v@(11|[45689]) ]]; then
  grep -Fxq 'user_consent|2' "$work/avant" || die 'Preuves témoins absentes'
elif [[ $1 == --fixture ]]; then
  grep -Fxq 'user_consent|1' "$work/avant" || die 'Accord témoin absent'
fi
if grep -Fxq 'phone_blocklist_control|0' "$work/avant"; then
  # db-migrate initialise cette ligne si elle était absente.
  echo 'Aucune empreinte existante. Initialisation attendue sur la copie avec une clé fictive.'
  rehearsal_key=$(openssl rand -hex 32)
  sed -i 's/^phone_blocklist_control|0$/phone_blocklist_control|1/' "$work/avant"
elif ! $fixture; then
  [[ -t 0 ]] || die 'Utiliser un terminal interactif pour la saisie masquée de PHONE_HASH_KEY'
  IFS= read -rs -p 'PHONE_HASH_KEY associée à cette archive (saisie masquée) : ' rehearsal_key
  printf '\n'
  [[ -n $rehearsal_key ]] || die 'Clé requise pour vérifier la liaison existante'
fi
ledger() { sql -c 'SELECT version, checksum, applied_at FROM public.histae_migration ORDER BY version'; }
verify() {
  [[ $(sql -c "SELECT count(*)=6 FROM public.legal_current c JOIN public.legal_edition e
    ON e.slug=c.slug AND e.version=c.content_version WHERE e.version=legal_content_version(e.slug,e.translations)") == t ]] || die 'Contenus juridiques incomplets'
  if [[ -z $before_content ]]; then before_content=$(content_snapshot); fi
  [[ $(content_snapshot) == "$before_content" ]] || die 'Textes ou brouillons modifiés'
  [[ $(proofs) == "$before_proofs" ]] || die 'Preuves de consentement modifiées'
  [[ $(profile_values) == "$before_profiles" ]] || die 'Valeurs du profil modifiées'
  if ((previous < 10)); then
    [[ $(sql -c 'SELECT NOT EXISTS(SELECT FROM public.user_profile WHERE NOT sex_locked)') == t ]] || die 'Profil historique déverrouillé'
  fi
  if [[ -z $before_locks ]]; then before_locks=$(identity_locks); fi
  [[ $(identity_locks) == "$before_locks" ]] || die 'Verrous ou révisions modifiés'
  [[ $(sql -c "SELECT count(DISTINCT consent_type)=4 AND count(*)>=16 FROM public.legal_translation") == t ]] || die 'Archive incomplète'
  if [[ -z $before_archive ]]; then before_archive=$(legal_archive); fi
  [[ $(legal_archive) == "$before_archive" ]] || die 'Archive légale modifiée'
  [[ $(modes) == "$before_modes" ]] || die 'Historique des changements de mode modifié'
  [[ $(corrections) == "$before_corrections" ]] || die 'Historique des corrections juridiques modifié'
  snapshot >"$work/apres"
  cmp -s "$work/avant" "$work/apres" || die 'Le nombre de lignes ou les tables historiques ont changé'
  # Migration 002 is part of the baseline recorded as version 1.
  [[ $(sql -c "SELECT array_agg(version ORDER BY version) =
                 ARRAY(SELECT v FROM generate_series(1, $latest_version) AS v WHERE v <> 2 ORDER BY v)
                 AND bool_and(length(checksum)=64) FROM public.histae_migration") == t ]] || die 'Registre incorrect'
  [[ $(sql -c "SELECT count(*) FROM pg_trigger WHERE tgfoid='public.fct_invalidate_conversations()'::regprocedure AND tgenabled='O'") == 5 ]] || die 'Triggers absents ou désactivés'
  [[ $(sql -c "SELECT count(*) FILTER (WHERE tgfoid='public.fct_invalidate_subscription()'::regprocedure)=3
          AND count(*) FILTER (WHERE tgfoid='public.fct_mark_realtime_loss()'::regprocedure)=1
          FROM pg_trigger WHERE tgenabled='O'") == t ]] || die 'Triggers de cohérence absents ou désactivés'
  [[ $(sql -c "SELECT has_table_privilege('histae_app','public.realtime_loss','SELECT')
          AND NOT has_table_privilege('histae_app','public.realtime_loss','INSERT,UPDATE,DELETE,TRUNCATE')
          AND NOT has_table_privilege('histae_app','public.legal_publication','INSERT,UPDATE,DELETE,TRUNCATE')") == t ]] || die 'Privilèges de publication ou de reprise inattendus'
  [[ $(sql -c 'SELECT count(*) FROM public.realtime_loss') == "$loss_rows" ]] || die 'Révisions modifiées'
  if ((previous >= 7)); then
    [[ $(sql -c 'SELECT to_jsonb(p) FROM public.legal_publication p ORDER BY consent_type') == "$before_catalog" ]] || die 'Catalogue modifié'
  else
    [[ $(sql -c "SELECT count(*) FROM public.legal_publication") == 4 ]] || die 'Catalogue incomplet'
  fi
  if $fixture; then
    [[ $(sql -c "SELECT count(*)=1 FROM legal_publication WHERE consent_type='location_consent'
       AND document_version='fixture-v1' AND document_date=DATE '2026-10-26' AND review_reference='review-test'") == t ]] || die 'Import de la date ou référence incorrect'
    if ((previous == 6)); then
      [[ $(sql -c "SELECT count(*)=1 FROM legal_publication WHERE consent_type='privacy_notice_acknowledgement'
        AND document_version='fixture-v2' AND document_date IS NULL AND review_reference IS NULL") == t ]] || die 'Édition gérée modifiée'
    fi
  fi
  if ((previous >= 6)); then
    [[ $(history) == "$before_history" ]] || die 'Historique légal modifié'
  else
    [[ $(sql -c 'SELECT NOT EXISTS(SELECT FROM legal_publication_history WHERE published_at IS NOT NULL)
       AND NOT EXISTS((SELECT consent_type,document_version FROM user_consent UNION SELECT consent_type,document_version FROM legal_publication)
       EXCEPT SELECT consent_type,document_version FROM legal_publication_history)') == t ]] || die 'Reprise des éditions incorrecte'
  fi
  if ((previous)); then
    modes=$(sql -c 'SELECT consent_type,document_version,require_explicit FROM public.legal_publication ORDER BY consent_type')
    while IFS= read -r line; do
      [[ -z $line ]] || grep -Fxq -- "$line" <<<"$modes" || die 'Version ou mode strict modifié'
    done <<<"$previous_modes"
    [[ $(sql -c "SELECT version,checksum,applied_at FROM public.histae_migration WHERE version<=$previous ORDER BY version") == "$before_ledger" ]] || die 'Ancien registre modifié'
  else
    [[ $(sql -c 'SELECT count(*) FROM public.user_consent WHERE document_confirmed IS DISTINCT FROM false') == 0 ]] || die 'Preuves historiques inattendues'
  fi
}
echo '[3/5] Adoption de la copie par histae_migrate'
if [[ $1 == --fixture-v6 ]]; then
  if (unset catalog; migrate) >/dev/null 2>&1; then die 'Import absent accepté'; fi
  if (catalog=${catalog//fixture-v1/obsolete}; migrate) >/dev/null 2>&1; then die 'Conflit de version accepté'; fi
  [[ $(sql -c 'SELECT max(version) FROM public.histae_migration') == 6 && $(proofs) == "$before_proofs" ]] || die 'Rollback incomplet'
fi
migrate
unset catalog
verify
ledger >"$work/registre1"
echo '[4/5] Deuxième passage et contrôle de stabilité'
migrate
unset rehearsal_key catalog
verify
ledger >"$work/registre2"
cmp -s "$work/registre1" "$work/registre2" || die 'Historique modifié au deuxième passage'
sql -c 'SELECT version, length(checksum), applied_at FROM public.histae_migration ORDER BY version'
echo "[5/5] SUCCÈS — versions 1 et 3 à $latest_version, triggers, comptages et registre stables. Nettoyage de la copie."
