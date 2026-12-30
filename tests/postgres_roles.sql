-- Only executed inside verify-postgres-roles.sh's new isolated database.
BEGIN;
DO $$
DECLARE relation record;
BEGIN
  IF current_user <> 'histae_app' OR current_database() <> 'histae-roles-test' THEN
    RAISE EXCEPTION 'incorrect verification target';
  END IF;
  IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname IN ('histae_app', 'histae_migrate')
    AND (rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)) THEN
    RAISE EXCEPTION 'unexpected privileged role';
  END IF;
  IF EXISTS (
    SELECT required.name
    FROM unnest(ARRAY['role_permission_probe', 'user_report', 'data_subject_request',
                      'data_request_message', 'assisted_data_export', 'erasure_receipt', 'support_case']) required(name)
    WHERE NOT EXISTS (SELECT 1 FROM pg_tables WHERE schemaname = 'public'
                      AND tablename = required.name AND tableowner = 'histae_migrate')
  ) THEN
    RAISE EXCEPTION 'application schema or future table missing';
  END IF;
  IF pg_has_role(current_user, 'histae_migrate', 'MEMBER')
    OR pg_has_role(current_user, 'histae_admin', 'MEMBER')
    OR has_schema_privilege(current_user, 'public', 'CREATE')
    OR has_database_privilege(current_user, current_database(), 'CREATE')
    OR has_database_privilege(current_user, current_database(), 'TEMPORARY')
    OR has_database_privilege(current_user, 'postgres', 'CONNECT')
    OR has_database_privilege(current_user, 'template1', 'CONNECT') THEN
    RAISE EXCEPTION 'unexpected runtime ownership or creation permission';
  END IF;
  FOR relation IN
    SELECT c.oid, c.relowner, c.relname FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p')
      AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass
        AND d.objid = c.oid AND d.deptype = 'e')
  LOOP
    IF relation.relname IN ('histae_migration','legal_publication','legal_publication_history','legal_review_reference_history','legal_mode_history','legal_translation','legal_document','legal_edition','legal_draft','realtime_loss') THEN
      IF relation.relowner <> 'histae_migrate'::regrole
        OR has_table_privilege(current_user,relation.oid,'INSERT,UPDATE,DELETE,TRUNCATE,TRIGGER,REFERENCES')
        OR has_table_privilege(current_user,relation.oid,'SELECT') <> (relation.relname NOT IN ('histae_migration','legal_publication_history','legal_review_reference_history','legal_mode_history','legal_draft')) THEN
        RAISE EXCEPTION 'unexpected control table privileges on %', relation.relname;
      END IF;
      CONTINUE;
    END IF;
    IF relation.relowner <> 'histae_migrate'::regrole
      OR NOT has_table_privilege(current_user, relation.oid, 'SELECT')
      OR NOT has_table_privilege(current_user, relation.oid, 'INSERT')
      OR NOT has_table_privilege(current_user, relation.oid, 'UPDATE')
      OR NOT has_table_privilege(current_user, relation.oid, 'DELETE')
      OR has_table_privilege(current_user, relation.oid, 'TRUNCATE')
      OR has_table_privilege(current_user, relation.oid, 'TRIGGER')
      OR has_table_privilege(current_user, relation.oid, 'REFERENCES') THEN
      RAISE EXCEPTION 'unexpected application table privileges on %', relation.relname;
    END IF;
  END LOOP;
  FOR relation IN SELECT c.oid, c.relowner FROM pg_class c
    JOIN pg_namespace n ON n.oid = c.relnamespace
    WHERE n.nspname = 'public' AND c.relkind = 'S'
      AND NOT EXISTS (SELECT 1 FROM pg_depend d WHERE d.classid = 'pg_class'::regclass
        AND d.objid = c.oid AND d.deptype = 'e')
  LOOP
    IF relation.relowner <> 'histae_migrate'::regrole
      OR NOT has_sequence_privilege(current_user, relation.oid, 'USAGE')
      OR NOT has_sequence_privilege(current_user, relation.oid, 'SELECT')
      OR has_sequence_privilege(current_user, relation.oid, 'UPDATE') THEN
      RAISE EXCEPTION 'unexpected application sequence privileges';
    END IF;
  END LOOP;
  IF has_table_privilege(current_user, 'public.spatial_ref_sys', 'UPDATE') THEN
    RAISE EXCEPTION 'extension data must not be writable';
  END IF;
  IF EXISTS (SELECT 1 FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
    WHERE n.nspname = 'public' AND p.proname LIKE 'fct_%'
    AND (p.proowner <> 'histae_migrate'::regrole
      OR (p.prosecdef AND NOT COALESCE(
        p.proconfig @> ARRAY['search_path=pg_catalog, public, pg_temp'], false))
      OR has_function_privilege(current_user, p.oid, 'EXECUTE')
         <> (p.oid NOT IN (
           'public.fct_schedule_store_reconciliation(boolean,boolean)'::regprocedure,
           'public.fct_invalidate_conversations()'::regprocedure,
           'public.fct_mark_realtime_loss()'::regprocedure,
           'public.fct_invalidate_subscription()'::regprocedure)))) THEN
    RAISE EXCEPTION 'unexpected application function privileges';
  END IF;
END;
$$;

INSERT INTO public.role_permission_probe VALUES (1, 'created');
UPDATE public.role_permission_probe SET value = 'updated' WHERE id = 1;
SELECT value, public.role_function_probe(), nextval('public.role_sequence_probe')
FROM public.role_permission_probe;
DELETE FROM public.role_permission_probe;

DO $$
DECLARE command text;
BEGIN
  FOREACH command IN ARRAY ARRAY[
    'CREATE TABLE public.forbidden_table (id integer)',
    'CREATE TEMPORARY TABLE forbidden_temp (id integer)',
    'ALTER TABLE public.role_permission_probe ADD COLUMN forbidden integer',
    'DROP TABLE public.role_permission_probe',
    'TRUNCATE public.role_permission_probe',
    'SET ROLE histae_migrate',
    'SET ROLE histae_admin',
    'SET ROLE histae_outbox',
    'SET ROLE histae_maintenance',
    'CREATE ROLE forbidden_role',
    'COPY (SELECT 1) TO ''/tmp/forbidden-role-write'''
  ] LOOP
    BEGIN
      EXECUTE command;
      RAISE EXCEPTION 'a forbidden operation succeeded';
    EXCEPTION WHEN insufficient_privilege THEN
      NULL;
    END;
  END LOOP;
END;
$$;

-- Real application constraints, trigger functions and PostGIS calls.
INSERT INTO user_account (user_id, phone_number_hash, phone_number_encrypted) VALUES
  ('87000000-0000-4000-8000-000000000001', 'role-test-one', ''::bytea),
  ('87000000-0000-4000-8000-000000000002', 'role-test-two', ''::bytea);
INSERT INTO user_profile (user_id, firstname, birthdate, sex) VALUES
  ('87000000-0000-4000-8000-000000000001', 'Role One', DATE '1990-01-01', 'male'),
  ('87000000-0000-4000-8000-000000000002', 'Role Two', DATE '1990-01-01', 'female');
INSERT INTO user_consent (user_id, consent_type, granted, document_version) VALUES
  ('87000000-0000-4000-8000-000000000001', 'sensitive_data_consent', true, 'role-test-v1'),
  ('87000000-0000-4000-8000-000000000001', 'location_consent', true, 'role-test-v1');
INSERT INTO user_presence (user_id, latitude, longitude, is_location_fresh) VALUES
  ('87000000-0000-4000-8000-000000000001', 48.85, 2.35, true),
  ('87000000-0000-4000-8000-000000000002', 48.851, 2.351, true);
SELECT public.st_dwithin(
  public.st_setsrid(public.st_makepoint(2.35, 48.85), 4326)::public.geography,
  public.st_setsrid(public.st_makepoint(2.351, 48.851), 4326)::public.geography,
  1000, false);
INSERT INTO swipe_decision (actor_id, target_id, decision, swiped_at, expires_at)
VALUES ('87000000-0000-4000-8000-000000000001',
  '87000000-0000-4000-8000-000000000002', 'like', now(), now() + INTERVAL '30 days');
INSERT INTO match_init (id, user1_id, user2_id) VALUES
  ('87000000-0000-4000-8000-000000000003',
   '87000000-0000-4000-8000-000000000001', '87000000-0000-4000-8000-000000000002');
INSERT INTO chat_message (match_id, sender_id, content) VALUES
  ('87000000-0000-4000-8000-000000000003', '87000000-0000-4000-8000-000000000001',
   'A message from the limited application role');
SELECT fct_anonymize_user('87000000-0000-4000-8000-000000000001');
DO $$
BEGIN
  IF EXISTS (SELECT 1 FROM user_presence
    WHERE user_id = '87000000-0000-4000-8000-000000000001')
    OR NOT EXISTS (SELECT 1 FROM user_account
      WHERE user_id = '87000000-0000-4000-8000-000000000001'
        AND anonymized_at IS NOT NULL AND phone_number_encrypted = ''::bytea) THEN
    RAISE EXCEPTION 'account erasure did not complete';
  END IF;
  IF NOT EXISTS (SELECT 1 FROM chat_message
    WHERE sender_id = '87000000-0000-4000-8000-000000000001'
      AND content = '[Message supprimé]') THEN
    RAISE EXCEPTION 'message erasure did not complete';
  END IF;
END;
$$;
-- Exercise the application grant, optimistic check and old-version barrier.
DO $$
DECLARE
  actor uuid;
  credential uuid;
  sid uuid;
  kind text := 'location_consent';
  archived_version text;

BEGIN
  SELECT min(document_version) INTO archived_version FROM legal_translation WHERE consent_type=kind;
  IF archived_version IS NULL THEN RAISE EXCEPTION 'missing legal archive'; END IF;
  BEGIN
    UPDATE legal_translation SET document_sha256=repeat('a',64);
    RAISE EXCEPTION 'application changed archive';
  EXCEPTION WHEN insufficient_privilege THEN NULL;
  END;
  INSERT INTO user_account(role, phone_number_hash, phone_number_encrypted)
    VALUES ('admin', 'publication-test', ''::bytea) RETURNING user_id INTO actor;
  INSERT INTO admin_webauthn_credential(user_id,credential_id,public_key,device_type,backed_up,name)
    VALUES (actor,'test-publication','x'::bytea,'singleDevice',false,'Fixture') RETURNING id INTO credential;
  INSERT INTO admin_session(user_id,credential_id,token_hash,idle_expires_at,absolute_expires_at)
    VALUES (actor,credential,decode(repeat('ab',32),'hex'),now()+interval '1 hour',now()+interval '2 hours')
    RETURNING id INTO sid;
  IF fct_publish_legal_document(actor,sid,credential,600000,kind,NULL,archived_version,NULL,'DPO-1') <> 'forbidden' THEN
    RAISE EXCEPTION 'ordinary admin published a version';
  END IF;
  IF fct_change_legal_mode(actor,sid,credential,600000,kind,archived_version,true,false,'Compatibility',true) <> 'forbidden' THEN
    RAISE EXCEPTION 'ordinary admin changed consent mode';
  END IF;
  BEGIN
    PERFORM FROM fct_legal_history(actor,sid,credential,false,NULL,20);
    RAISE EXCEPTION 'ordinary admin accessed history';
  EXCEPTION WHEN insufficient_privilege THEN NULL;
  END;
  BEGIN
    PERFORM FROM fct_legal_overview(actor,sid,credential);
    RAISE EXCEPTION 'ordinary admin accessed draft metadata';
  EXCEPTION WHEN insufficient_privilege THEN NULL;
  END;
  BEGIN
    PERFORM FROM fct_legal_document_history(actor,sid,credential,'location-consent','modes',NULL,20);
    RAISE EXCEPTION 'ordinary admin accessed mode history';
  EXCEPTION WHEN insufficient_privilege THEN NULL;
  END;
  UPDATE user_account SET role='superadmin' WHERE user_id=actor;
  -- A withdrawn proof from before the takeover must still reserve its identifier.
  IF fct_publish_legal_document(actor,sid,credential,600000,kind,NULL,'role-test-v1',NULL,'DPO-1') <> 'reused' THEN
    RAISE EXCEPTION 'a withdrawn legacy edition was reused';
  END IF;
  IF fct_publish_legal_document(actor,sid,credential,600000,kind,NULL,'unknown-edition',NULL,'DPO-1') <> 'unknown_edition' THEN
    RAISE EXCEPTION 'unknown edition accepted';
  END IF;
  IF fct_legal_version(kind) IS NOT NULL
     OR fct_publish_legal_document(actor,sid,credential,600000,kind,NULL,archived_version,DATE '2026-12-17','DPO-1') <> 'published' THEN
    RAISE EXCEPTION 'failed first publication';
  END IF;
  IF fct_confirm_publication(kind,archived_version,false) THEN RAISE EXCEPTION 'first publication not strict'; END IF;
  IF fct_legal_version(kind) <> archived_version OR fct_confirm_publication(kind,'v1',true)
     OR NOT fct_confirm_publication(kind,archived_version,true)
     OR NOT EXISTS (SELECT FROM legal_publication WHERE consent_type=kind AND document_date=DATE '2026-12-17')
     OR fct_publish_legal_document(actor,sid,credential,600000,kind,NULL,'v3',NULL,'DPO-1') <> 'conflict'
     OR fct_publish_legal_document(actor,sid,credential,600000,kind,archived_version,'role-test-v1',NULL,'DPO-1') <> 'reused' THEN
    RAISE EXCEPTION 'publication did not guard the version';
  END IF;
  DELETE FROM user_consent WHERE user_id='87000000-0000-4000-8000-000000000001'
    AND consent_type=kind AND document_version='role-test-v1';
  IF NOT FOUND OR fct_publish_legal_document(actor,sid,credential,600000,kind,archived_version,'role-test-v1',NULL,'DPO-1') <> 'reused' THEN
    RAISE EXCEPTION 'a legacy edition was not reserved after fixture cleanup';
  END IF;
  IF fct_admin_guard(actor,sid,credential,'superadmin',600000) <> 'ok'
     OR fct_admin_guard(actor,uuidv7(),credential,'superadmin',600000) <> 'session_invalid'
     OR fct_admin_guard(actor,sid,uuidv7(),'superadmin',600000) <> 'session_invalid'
     OR NOT EXISTS (SELECT FROM fct_legal_history(actor,sid,credential,false,NULL,20)
                    WHERE entry->>'consent_type'=kind AND entry->>'document_version'=archived_version) THEN
    RAISE EXCEPTION 'incorrect session binding or history access';
  END IF;
  IF fct_change_legal_mode(actor,sid,credential,600000,kind,archived_version,true,false,'Compatibility',false) <> 'invalid'
     OR fct_change_legal_mode(actor,sid,credential,600000,kind,archived_version,true,false,'Compatibility',true) <> 'updated' THEN
    RAISE EXCEPTION 'mode downgrade confirmation failed';
  END IF;
  IF NOT EXISTS (SELECT FROM fct_legal_document_history(actor,sid,credential,'location-consent','modes',NULL,20)
       WHERE entry->>'reason'='Compatibility' AND entry->>'consent_type'=kind
         AND entry->>'previous_mode'='true' AND entry->>'require_explicit'='false')
     OR NOT EXISTS (SELECT FROM fct_legal_overview(actor,sid,credential) o
       WHERE o.item->>'slug'='location-consent' AND o.item->>'verified'='true'
         AND NOT ((o.item->'publishable_versions') ? archived_version)) THEN
    RAISE EXCEPTION 'incorrect mode audit or eligibility';
  END IF;
  IF NOT fct_confirm_publication(kind,archived_version,false) THEN RAISE EXCEPTION 'compatible mode ignored'; END IF;
  UPDATE admin_session SET revoked_at=now() WHERE id=sid;
  IF fct_change_legal_mode(actor,sid,credential,600000,kind,archived_version,false,true,'Restore strict mode',false) <> 'session_invalid' THEN
    RAISE EXCEPTION 'revoked session changed consent mode';
  END IF;
  IF fct_publish_legal_document(actor,sid,credential,600000,kind,archived_version,'v3',NULL,'DPO-1') <> 'session_invalid' THEN
    RAISE EXCEPTION 'revoked session published a version';
  END IF;
END;
$$;
ROLLBACK;
