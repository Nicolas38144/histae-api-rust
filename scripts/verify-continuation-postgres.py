#!/usr/bin/env python3
"""Run continuation and related PostgreSQL suites against a disposable local instance."""
import argparse
import os
from pathlib import Path
import re
import secrets
import statistics
import subprocess
import sys
import tempfile
import time
import uuid

ROOT = Path(__file__).resolve().parents[1]
TESTS = (
    "mobile_identity", "phone_blocklist_postgres",
    "complimentary_premium_postgres", "web_privacy_postgres",
    "play_review_postgres", "matches_postgres", "matches_inactivity_postgres", "moderation_postgres", "privacy_rights_postgres", "account_erasure_postgres",
    "administration_reports_postgres", "admin_metrics_postgres", "query_performance_postgres",
    "maintenance_outbox_postgres", "notifications_postgres", "postgres_locks",
    "discovery_postgres", "profiles_postgres", "catalog_postgres", "otp_delivery", "localization_postgres", "store_billing_postgres",
)
# These fixtures create their own disposable databases or schemas; application-role suites
# must continue to run separately with histae_app.
ADMIN_TESTS = ("sms_safety_postgres", "outbox_postgres", "postgres_compatibility")
# This target also contains a separate S3 integration test.
POSTGRES_FILTERS = {"media_integration": "postgres_protocol_preserves_replay_replacement_and_consumption"}

LIB_TESTS = {
    "assembled_routes": "app::api::contract::assembled_routes",
    "postgres_budget": "app::api::contract::budget::three_api_instances",
}
ALL_TESTS = tuple(LIB_TESTS) + TESTS + ADMIN_TESTS + tuple(POSTGRES_FILTERS)


class VerificationError(RuntimeError):
    """A verification failure whose message contains no credentials or SQL."""


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--api-image", default="histae-api-rust:local",
                        help="Locally built API image containing the current migrator")
    parser.add_argument("--postgres-image", default="histae-postgres:18.7-postgis3.7.0")
    parser.add_argument("--test", action="append", choices=ALL_TESTS)
    parser.add_argument("--native-migrator", type=Path, help="Use a freshly built local db-migrate binary over the published loopback port")
    parser.add_argument("--native-maintenance", type=Path, help="Smoke the maintenance binary with its restricted PostgreSQL login")
    parser.add_argument("--native-phone-sync", type=Path, help="Optional live public-feed smoke after isolated tests; never sends SMS")
    parser.add_argument("--verify-discovery-location-upgrade", action="store_true",
                        help="Verify the additive location upgrade and its spatial index on the disposable database")
    parser.add_argument("--sudo-docker", action="store_true", help="Use sudo for Docker only, keep Cargo unprivileged")
    args = parser.parse_args()
    docker_command = ["sudo", "docker"] if args.sudo_docker else ["docker"]
    name = f"histae-continuation-postgres-test-{os.getpid()}"
    created = False
    os.umask(0o077)

    def docker(*arguments, input_text=None, failure_message=None):
        result = subprocess.run([*docker_command, *arguments], input=input_text,
                                text=True, capture_output=True, cwd=ROOT)
        if result.returncode:
            # Never print bootstrap credentials, SQL or container environment.
            codes = sorted(set(re.findall(r"\berror_code=([a-z][a-z0-9_]{0,63})\b",
                                          result.stdout + result.stderr)))
            details = f"exit {result.returncode}"
            if codes:
                details += f"; error_code={','.join(codes)}"
            message = failure_message or f"Docker verification step failed: {arguments[0]}"
            raise VerificationError(f"{message} ({details})")
        return result.stdout.strip()

    # Fail before creating a database or attempting an implicit registry pull.
    docker("info", "--format", "{{.ServerVersion}}",
           failure_message="Docker is not accessible; check the daemon and permissions, or use --sudo-docker")
    docker("image", "inspect", args.postgres_image, "--format", "{{.Id}}",
           failure_message=f"Required local PostgreSQL image is unavailable: {args.postgres_image}")
    if args.native_migrator:
        if not args.native_migrator.is_file() or not os.access(args.native_migrator, os.X_OK):
            raise VerificationError("Native migrator is missing or not executable; run cargo build --locked --bin db-migrate")
    else:
        docker("image", "inspect", args.api_image, "--format", "{{.Id}}",
               failure_message=f"Required local API image is unavailable: {args.api_image}. "
                               "Build the current API image and select it with --api-image, or run "
                               "cargo build --locked --bin db-migrate and use --native-migrator target/debug/db-migrate")

    if args.native_phone_sync and (not args.native_phone_sync.is_file() or not os.access(args.native_phone_sync, os.X_OK)):
        raise VerificationError("Native phone synchronizer is missing or not executable; build phone-blocklist-sync first")

    with tempfile.TemporaryDirectory(prefix="histae-continuation-") as temporary:
        directory = Path(temporary)
        admin_password, migrate_password, app_password, sync_password, outbox_password, maintenance_password = [
            secrets.token_hex(32) for _ in range(6)
        ]
        postgres = dict(POSTGRES_DB="histae-dev", POSTGRES_USER="histae_admin",
                        POSTGRES_PASSWORD=admin_password,
                        POSTGRES_INITDB_ARGS="--auth-host=scram-sha-256",
                        HISTAE_BOOTSTRAP_MIGRATE_PASSWORD=migrate_password,
                        HISTAE_BOOTSTRAP_APP_PASSWORD=app_password,
                        HISTAE_BOOTSTRAP_PHONE_SYNC_PASSWORD=sync_password,
                        HISTAE_BOOTSTRAP_OUTBOX_PASSWORD=outbox_password,
                        HISTAE_BOOTSTRAP_MAINTENANCE_PASSWORD=maintenance_password)
        runtime = dict(GOOGLE_PLAY_REVIEW_ENABLED="false", ENV="development", POSTGRES_HOST="127.0.0.1", POSTGRES_PORT="5432",
                       POSTGRES_DB="histae-dev", POSTGRES_USER="histae_migrate",
                       POSTGRES_PASSWORD=migrate_password, POSTGRES_SSLMODE="disable",
                       POSTGRES_POOL_MAX="4", JWT_SECRET=secrets.token_hex(32),
                       PHONE_ENCRYPTION_KEY=secrets.token_hex(32), PHONE_HASH_KEY=secrets.token_hex(32),
                       RATE_LIMIT_STORE="memory", SMS_PROVIDER="disabled",
                       APP_STORE_ENABLED="false", GOOGLE_PLAY_ENABLED="false",
                       PUSH_PROVIDER="disabled",
                       ADVERTISING_PROVIDER="disabled", METRICS_ENABLED="false",

                       ADMIN_WEBAUTHN_ORIGIN="http://localhost:5173", ADMIN_WEBAUTHN_RP_ID="localhost")
        for file, values in [("postgres.env", postgres), ("migrate.env", runtime)]:
            path = directory / file
            path.write_text("".join(f"{key}={value}\n" for key, value in values.items()))
            path.chmod(0o600)
        try:
            print("Starting isolated PostgreSQL for continuation tests…", flush=True)
            docker("run", "--pull", "never", "-d", "--name", name, "--network", "bridge",
                   "--publish", "127.0.0.1::5432", "--memory", "1g", "--cpus", "2",
                   "--env-file", str(directory / "postgres.env"),
                   "--tmpfs", "/var/lib/postgresql:rw,size=512m",
                   "--mount", f"type=bind,src={ROOT / 'db'},dst=/etc/histae/db,readonly",
                   "--mount", f"type=bind,src={ROOT / 'docker/postgres/init-roles.sh'},dst=/docker-entrypoint-initdb.d/001_roles.sh,readonly",
                   args.postgres_image, "postgres", "-c", "shared_preload_libraries=pg_stat_statements")
            created = True
            for _ in range(90):
                ready = subprocess.run([*docker_command, "exec", name, "pg_isready", "-h", "127.0.0.1",
                                        "-U", "histae_admin", "-d", "histae-dev"], capture_output=True)
                if ready.returncode == 0:
                    break
                time.sleep(1)
            else:
                raise RuntimeError("Isolated PostgreSQL readiness timed out")
            port = docker("port", name, "5432/tcp").split(":")[-1]
            def migrate():
                if args.native_migrator:
                    environment = {
                        key: value for key, value in runtime.items() if key.startswith("POSTGRES_")
                    }
                    environment.update(ENV="test", PHONE_HASH_KEY=runtime["PHONE_HASH_KEY"], POSTGRES_PORT=port)
                    result = subprocess.run([str(args.native_migrator.resolve())], cwd=directory, env=environment)
                    if result.returncode:
                        raise VerificationError("Native migration verification failed")
                else:
                    docker("run", "--pull", "never", "--rm", "--network", f"container:{name}",
                           "--env-file", str(directory / "migrate.env"), "--user", "1000:1000",
                           "--read-only", "--cap-drop", "ALL", "--security-opt", "no-new-privileges:true",
                           "--entrypoint", "/app/bin/db-migrate", args.api_image,
                           failure_message=f"Migration with local API image {args.api_image} failed")
            def owner_sql(statement):
                return docker(
                    "exec", "-i", name, "sh", "-ec",
                    'export PGPASSWORD="$HISTAE_BOOTSTRAP_MIGRATE_PASSWORD"; '
                    'exec psql -X -qAt -v ON_ERROR_STOP=1 -h 127.0.0.1 -U histae_migrate -d histae-dev',
                    input_text=statement,
                    failure_message="Isolated migration owner SQL failed",
                )

            if not args.verify_discovery_location_upgrade:
                migrate()
            else:
                # Install the historical schema before introducing the ledger.
                owner_sql("BEGIN; SET LOCAL histae.seed_fake_users='off';\n"
                             + (ROOT / "db/001_schema_postgres.sql").read_text()
                             + (ROOT / "db/002_insert_postgres.sql").read_text() + "\nCOMMIT;")
                user = uuid.uuid4()
                owner_sql(f"""
                    INSERT INTO user_account(user_id,phone_number_hash,phone_number_encrypted)
                        VALUES('{user}','location-fixture-{user}',''::bytea);
                    INSERT INTO user_presence(user_id,latitude,longitude,is_location_fresh,updated_at,location_changed_at)
                        VALUES('{user}',25.025,2.4,false,clock_timestamp()-interval '2 hours',
                                                       clock_timestamp()-interval '4 hours');
                    DROP INDEX idx_user_presence_discovery_geography;
                    DROP FUNCTION fct_run_privacy_retention(timestamptz,bigint,integer,integer);
                """)
                snapshot = ("SELECT row_to_json(p) FROM user_presence p "
                            f"WHERE user_id='{user}'")
                before = owner_sql(snapshot)
                migrate()
                migrate()
                if not before or before != owner_sql(snapshot):
                    raise VerificationError("Location upgrade rewrote the original zone or timestamps")
                owner_sql("""
                    INSERT INTO user_account(user_id,phone_number_hash,phone_number_encrypted)
                        SELECT uuidv7(),'location-plan-' || n,''::bytea FROM generate_series(1, 5000) n;
                    INSERT INTO user_presence(user_id,latitude,longitude,is_location_fresh,updated_at)
                    SELECT account.user_id, -80 + n % 161, -170 + n * 37 % 340, n % 2 = 0,
                        clock_timestamp() - CASE WHEN n % 2 = 0 THEN interval '30 minutes'
                                                 ELSE interval '4 hours' END
                    FROM generate_series(1, 5000) n
                    JOIN user_account account ON account.phone_number_hash='location-plan-' || n;
                    UPDATE user_presence SET latitude=25.025,longitude=2.41
                      WHERE user_id=(SELECT user_id FROM user_account WHERE phone_number_hash='location-plan-2');
                    ANALYZE user_presence;
                """)
                def spatial_plan(age, extra=""):
                    return f"""
                    EXPLAIN (ANALYZE, BUFFERS) SELECT user_id FROM user_presence
                      WHERE {extra} latitude BETWEEN -90 AND 90 AND longitude BETWEEN -180 AND 180
                        AND updated_at > statement_timestamp() - interval '{age}'
                        AND public.st_dwithin(
                          public.st_setsrid(public.st_makepoint(longitude::double precision,latitude::double precision),4326)::public.geography,
                          'SRID=4326;POINT(2.4 25.025)'::public.geography, 10000, false);
                    """
                old = spatial_plan("1 hour", "is_location_fresh AND")
                new = spatial_plan("24 hours")
                # Alternate treatments on one connection and omit the first pair from the median.
                plans = owner_sql((old + new) * 6)
                plan_checks = [
                    ("1-hour policy", "idx_user_presence_geography"),
                    ("24-hour policy", "idx_user_presence_discovery_geography"),
                ]
                executions = re.findall(r"Execution Time: ([0-9.]+) ms", plans)
                if len(executions) != 12:
                    raise VerificationError("Incomplete discovery plan measurements")
                for offset, (label, index) in enumerate(plan_checks):
                    if index not in plans:
                        raise VerificationError(f"Spatial prefilter did not use the expected GiST index for the {label}")
                    median = statistics.median(map(float, executions[offset + 2::2]))
                    print(f"{label} on 5,001 synthetic zones: {index}, warm median {median:.3f} ms.", flush=True)
                owner_sql("DELETE FROM user_account WHERE phone_number_hash LIKE 'location-plan-%'")
                if owner_sql("SELECT (fct_run_privacy_retention(clock_timestamp(), 1, 60, 3600))[2]") != "1":
                    raise VerificationError("Configured zone retention did not remove the two-hour-old fixture")
                if owner_sql(snapshot):
                    raise VerificationError("Expired zone was not removed")
                owner_sql(f"DELETE FROM user_account WHERE user_id='{user}'")
                print("Discovery upgrade retained the original row and timestamps.", flush=True)

            for job in ("outbox", "maintenance"):
                docker(
                    "exec", "-i", name, "sh", "-ec",
                    'case "$1" in outbox) PGPASSWORD="$HISTAE_BOOTSTRAP_OUTBOX_PASSWORD";; '
                    'maintenance) PGPASSWORD="$HISTAE_BOOTSTRAP_MAINTENANCE_PASSWORD";; *) exit 2;; esac; '
                    'export PGPASSWORD; exec psql -X -qAt -v ON_ERROR_STOP=1 -h 127.0.0.1 -U "histae_$1" -d histae-dev',
                    "sh", job, input_text=(ROOT / "tests/postgres_job_roles.sql").read_text(),
                    failure_message=f"PostgreSQL {job} privilege verification failed",
                )
            print("PostgreSQL job roles refused cross-role operations.", flush=True)

            if args.native_maintenance:
                maintenance = {
                    key: value for key, value in runtime.items() if key.startswith("POSTGRES_")
                }
                maintenance.update(
                    ENV="test", POSTGRES_PORT=port, POSTGRES_USER="histae_maintenance",
                    POSTGRES_PASSWORD=maintenance_password, MAINTENANCE_MODE="worker",
                    APP_STORE_ENABLED="true",
                )
                command = [str(args.native_maintenance.resolve())]
                # A scheduling failure must be reported without blocking
                # matches, retention or photos. This database is disposable.
                function = "public.fct_schedule_store_reconciliation(boolean, boolean)"
                owner_sql(f"REVOKE EXECUTE ON FUNCTION {function} FROM histae_maintenance")
                try:
                    failed = subprocess.run(command, cwd=directory, env=maintenance,
                                            capture_output=True, text=True)
                    if not failed.returncode or "store_reconciliation_schedule_failed" not in failed.stdout + failed.stderr:
                        raise VerificationError("Store scheduling failure was not reported")
                    if owner_sql("""SELECT count(*) FROM maintenance_job_status
                                 WHERE job_name IN ('matches','privacy','photos')
                                   AND status='succeeded' AND last_succeeded_at IS NOT NULL""") != "3":
                        raise VerificationError("Independent jobs did not finish during a scheduling failure")
                finally:
                    owner_sql(f"GRANT EXECUTE ON FUNCTION {function} TO histae_maintenance")
                result = subprocess.run(command, cwd=directory, env=maintenance)
                if result.returncode:
                    raise VerificationError("Restricted maintenance smoke failed")
                print("Independent maintenance jobs and scheduling recovery verified.", flush=True)

            def query(statement):
                return docker("exec", "-i", name, "sh", "-ec",
                    'export PGPASSWORD="$HISTAE_BOOTSTRAP_APP_PASSWORD"; exec psql -X -qAt -v ON_ERROR_STOP=1 -h 127.0.0.1 -U histae_app -d histae-dev',
                    input_text=statement)

            runtime.update(POSTGRES_PORT=port, POSTGRES_USER="histae_app", POSTGRES_PASSWORD=app_password)
            environment = os.environ.copy()
            environment.update(runtime)
            environment.update(
                HISTAE_TEST_ROUTES_ISOLATED="true", HISTAE_PHONE_BLOCKLIST_TEST_ISOLATED="true", PHONE_SYNC_TEST_PASSWORD=sync_password,
                HISTAE_TEST_OUTBOX_PASSWORD=outbox_password,
                HISTAE_TEST_MAINTENANCE_PASSWORD=maintenance_password,
            )
            environment.setdefault("CARGO_BUILD_JOBS", "2")
            selected = args.test or ALL_TESTS
            # Exercise compatibility with pre-009 clients in the shared fixture.
            # Strict-by-default is tested in the separate publication database.
            owner_sql("""INSERT INTO legal_publication(consent_type,document_version,require_explicit) VALUES
                ('terms_of_service_acceptance','terms-v1',false), ('privacy_notice_acknowledgement','privacy-v1',false),
                ('sensitive_data_consent','sensitive-v1',false), ('location_consent','location-v1',false)""")
            for suite, test_name in LIB_TESTS.items():
                if suite not in selected:
                    continue
                test_environment = environment.copy()
                if suite == "postgres_budget":
                    test_environment["HISTAE_TEST_MIGRATE_PASSWORD"] = migrate_password
                result = subprocess.run(
                    ["cargo", "test", "--locked", "--features", "postgres-integration",
                     "--lib", test_name, "--", "--exact"],
                    cwd=ROOT, env=test_environment,
                    text=True, stdout=subprocess.PIPE,
                )
                print(result.stdout, end="", flush=True)
                # A renamed or filtered-out Rust test also exits with success.
                if result.returncode or "test result: ok. 1 passed;" not in result.stdout:
                    raise VerificationError(f"PostgreSQL library test failed: {suite}")
            for administrator_fixture in (False, True):
                group = ADMIN_TESTS if administrator_fixture else TESTS
                targets = [target for target in selected if target in group]
                if not targets:
                    continue
                command = ["cargo", "test", "--locked", "--features", "postgres-integration"]
                for target in targets:
                    command.extend(["--test", target])
                command.extend(["--", "--test-threads=1"])
                test_environment = environment.copy()
                if administrator_fixture:
                    print("Running disposable database and schema fixtures with the temporary test administrator.", flush=True)
                    test_environment.update(POSTGRES_USER="histae_admin", POSTGRES_PASSWORD=admin_password)
                result = subprocess.run(command, cwd=ROOT, env=test_environment)
                if result.returncode:
                    raise VerificationError("PostgreSQL continuation regression failed")
            for target, test_filter in POSTGRES_FILTERS.items():
                if target not in selected:
                    continue
                result = subprocess.run(
                    ["cargo", "test", "--locked", "--features", "postgres-integration",
                     "--test", target, test_filter, "--", "--test-threads=1"],
                    cwd=ROOT, env=environment)
                if result.returncode:
                    raise VerificationError("PostgreSQL media regression failed")
            if args.native_phone_sync:
                sync_environment = environment.copy()
                sync_environment.update(POSTGRES_USER="histae_phone_sync", POSTGRES_PASSWORD=sync_password)
                completed = subprocess.run([str(args.native_phone_sync.resolve())], cwd=ROOT, env=sync_environment)
                if completed.returncode:
                    raise VerificationError("Live phone feed smoke failed; no SMS provider was contacted")
                assert query("SELECT count(*)=2 AND bool_and(last_error IS NULL AND last_success_at IS NOT NULL) FROM phone_blocklist_source;") == "t"
                print("Live imports: " + query("SELECT string_agg(source||':'||imported_count, ', ' ORDER BY source) FROM phone_blocklist_source;"), flush=True)
                print("Both live public phone feeds imported with restricted credentials; no SMS sent.", flush=True)
            print("Isolated continuation PostgreSQL verification passed.", flush=True)
        finally:
            if created:
                docker("rm", "-f", name)
            print("Temporary PostgreSQL, fixtures and credentials removed.", flush=True)


if __name__ == "__main__":
    try:
        main()
    except VerificationError as error:
        print(f"Error: {error}", file=sys.stderr)
        sys.exit(1)
