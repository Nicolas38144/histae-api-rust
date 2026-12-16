#!/usr/bin/env bash
# À lancer depuis histae-api-rust sur la machine de test.
set +x
set -euo pipefail
umask 077
die() { printf 'Arrêt — %s\n' "$*" >&2; exit 1; }
[[ $# == 3 ]] || die 'Arguments attendus : archive.dump ou --fixture, puis ID_IMAGE_POSTGRES et ID_IMAGE_API'
archive=$1
pg=$2
api=$3
if [[ $archive != --fixture ]]; then
  [[ -f $archive && -r $archive ]] || die 'Fichier de sauvegarde absent ou illisible'
  [[ $(head -c 5 -- "$archive") == PGDMP ]] || die 'Archive pg_dump -Fc requise'
fi
[[ -f db/000_bootstrap_postgres.sql && -f docker/postgres/init-roles.sh ]] || die 'Se placer dans histae-api-rust'
for image in "$pg" "$api"; do
  [[ $image =~ ^sha256:[a-f0-9]{64}$ ]] || die 'Utiliser les identifiants complets des images locales'
done
# Aucun contexte Docker distant, aucun accès Compose ou fichier .env.
local_docker() { docker --host unix:///var/run/docker.sock "$@"; }
local_docker image inspect "$pg" "$api" >/dev/null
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
unset rehearsal_key
# Test de non-régression. Toute la fixture reste sur ce serveur jetable.
if [[ $archive == --fixture ]]; then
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
COMMIT;
SQL
  # Même liaison que dans une archive déjà initialisée, avec une clé fictive.
  local_docker exec -i "$cid" psql -X -q -v ON_ERROR_STOP=1 -U histae_migrate -d histae_fixture <<SQL
INSERT INTO phone_blocklist_control(singleton, key_fingerprint)
VALUES (true, encode(hmac('histae:phone-blocklist:key-check:v1'::bytea,
                         decode('$rehearsal_key', 'hex'), 'sha256'), 'hex'));
SQL
  local_docker exec "$cid" pg_dump -U histae_admin -d histae_fixture -Fc > "$archive"
fi

echo '[2/5] Restauration transactionnelle avec propriétaires et droits'
if ! local_docker exec -i "$cid" pg_restore --exit-on-error --single-transaction \
    -U histae_admin -d histae_copy <"$archive" 2>/dev/null; then
  die 'Échec de restauration. Vérifier archive, espace, versions, propriétaires et rôles. Détails SQL masqués.'
fi
[[ $(sql -c "SELECT to_regclass('public.user_account') IS NOT NULL AND to_regclass('public.user_consent') IS NOT NULL") == t ]] || die 'Schéma Histae incomplet'
[[ $(sql -c "SELECT to_regclass('public.histae_migration') IS NULL") == t ]] || die 'Cette archive contient déjà le registre. Choisir une sauvegarde antérieure à la migration.'
[[ $(sql -c "SELECT pg_get_userbyid(relowner) FROM pg_class WHERE oid='public.user_account'::regclass") == histae_migrate ]] || die 'Propriétaire de user_account inattendu'
snapshot() {
  sql <<'SQL'
SELECT format('SELECT %L, count(*) FROM %I.%I;', tablename, schemaname, tablename)
FROM pg_tables WHERE schemaname='public' AND tablename NOT IN ('histae_migration','legal_publication')
ORDER BY tablename
\gexec
SQL
}
snapshot >"$work/avant"
echo "Nombre de tables contrôlées $(wc -l <"$work/avant")"
if [[ $1 == --fixture ]]; then
  grep -Fxq 'user_consent|1' "$work/avant" || die 'Accord témoin absent'
fi
if grep -Fxq 'phone_blocklist_control|0' "$work/avant"; then
  # db-migrate initialise cette ligne si elle était absente.
  echo 'Aucune empreinte existante. Initialisation attendue sur la copie avec une clé fictive.'
  rehearsal_key=$(openssl rand -hex 32)
  sed -i 's/^phone_blocklist_control|0$/phone_blocklist_control|1/' "$work/avant"
elif [[ $1 != --fixture ]]; then
  [[ -t 0 ]] || die 'Utiliser un terminal interactif pour la saisie masquée de PHONE_HASH_KEY'
  IFS= read -rs -p 'PHONE_HASH_KEY associée à cette archive (saisie masquée) : ' rehearsal_key
  printf '\n'
  [[ -n $rehearsal_key ]] || die 'Clé requise pour vérifier la liaison existante'
fi
migrate() {
  # La clé passe sur stdin, sans fichier, argument ou métadonnée Docker.
  time printf '%s\n' "$rehearsal_key" | local_docker run -i --pull never --rm \
    --network "container:$cid" --env-file "$work/migrate.env" --log-driver none \
    --user 1000:1000 --read-only --cap-drop ALL --security-opt no-new-privileges:true \
    --entrypoint /bin/sh "$api" -ec '
      IFS= read -r PHONE_HASH_KEY
      export PHONE_HASH_KEY
      exec /app/bin/db-migrate
    '
}
ledger() { sql -c 'SELECT version, checksum, applied_at FROM public.histae_migration ORDER BY version'; }
verify() {
  snapshot >"$work/apres"
  cmp -s "$work/avant" "$work/apres" || die 'Le nombre de lignes ou les tables historiques ont changé'
  [[ $(sql -c "SELECT array_agg(version ORDER BY version)=ARRAY[1,3,4] AND bool_and(length(checksum)=64) FROM public.histae_migration") == t ]] || die 'Registre incorrect'
  [[ $(sql -c "SELECT count(*) FROM pg_trigger WHERE tgfoid='public.fct_invalidate_conversations()'::regprocedure AND tgenabled='O'") == 5 ]] || die 'Triggers absents ou désactivés'
  [[ $(sql -c 'SELECT count(*) FROM public.user_consent WHERE document_confirmed IS DISTINCT FROM false') == 0 ]] || die 'Preuves historiques inattendues'
  [[ $(sql -c 'SELECT count(*) FROM public.legal_publication') == 0 ]] || die 'Publications inattendues'
}
echo '[3/5] Adoption de la copie par histae_migrate'
migrate
verify
ledger >"$work/registre1"
echo '[4/5] Deuxième passage et contrôle de stabilité'
migrate
unset rehearsal_key
verify
ledger >"$work/registre2"
cmp -s "$work/registre1" "$work/registre2" || die 'Historique modifié au deuxième passage'
sql -c 'SELECT version, length(checksum), applied_at FROM public.histae_migration ORDER BY version'
echo '[5/5] SUCCÈS — versions 1, 3 et 4, cinq triggers, comptages et registre stables. Nettoyage de la copie.'
