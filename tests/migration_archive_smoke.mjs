// Optional SQL smoke using a disposable PGlite engine. Production integration
// tests still require the real PostgreSQL/PostGIS fixture.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

assert(process.argv[2], 'Pass the absolute path to the PGlite dist/index.js module.');
const { PGlite } = await import(pathToFileURL(resolve(process.argv[2])).href);
const database = new PGlite();
const exec = sql => database.exec(sql);
const one = async (sql, params = []) => (await database.query(sql, params)).rows[0];
const migrations = name => readFileSync(new URL('../db/' + name, import.meta.url), 'utf8');

try {
  await exec(`
    CREATE ROLE histae_app;
    CREATE ROLE histae_outbox;
    CREATE ROLE histae_maintenance;
    CREATE ROLE histae_phone_sync;
    CREATE TABLE user_profile (user_id integer PRIMARY KEY, firstname text, birthdate date, sex text, bio text);
    INSERT INTO user_profile VALUES
      (1,'Fixture A','1995-01-01',NULL,'bio'),(2,'Fixture B','1994-01-01','male','bio');
    CREATE TABLE legal_publication_history (
      consent_type text, document_version text, previous_version text, document_date date,
      published_by uuid, published_at timestamptz, review_reference text,
      PRIMARY KEY(consent_type,document_version)
    );
    CREATE TABLE legal_publication (
      consent_type text PRIMARY KEY, document_version text, document_date date,
      review_reference text, require_explicit boolean NOT NULL DEFAULT true
    );
    INSERT INTO legal_publication VALUES('terms_of_service_acceptance','legacy',NULL,'existing',false);
    CREATE TABLE user_consent(consent_type text,document_version text);
    CREATE TABLE user_account(user_id uuid PRIMARY KEY, role text,is_banned boolean,deleted_at timestamptz);
    CREATE TABLE admin_webauthn_credential(id uuid PRIMARY KEY,user_id uuid,revoked_at timestamptz);
    CREATE TABLE admin_session (
      id uuid PRIMARY KEY, user_id uuid, credential_id uuid, revoked_at timestamptz,
      idle_expires_at timestamptz, absolute_expires_at timestamptz, authenticated_at timestamptz
    );
  `);

  await exec(migrations('010_profile_lock.sql'));
  assert.equal((await one('SELECT bool_and(sex_locked) AS ok FROM user_profile')).ok, true);
  await exec("INSERT INTO user_profile(user_id,firstname,birthdate,bio) VALUES (3,'Fixture C','1995-01-01','x')");
  const revision = () => one('SELECT sex_locked,identity_revision FROM user_profile WHERE user_id=3');
  const original = await revision();
  assert.equal(original.sex_locked, false);
  await exec("UPDATE user_profile SET bio='changed' WHERE user_id=3");
  assert.equal((await revision()).identity_revision, original.identity_revision);
  await exec("UPDATE user_profile SET sex='female' WHERE user_id=3 AND NOT sex_locked");
  const filled = await revision();
  assert.equal(filled.sex_locked, true);
  assert.notEqual(filled.identity_revision, original.identity_revision);
  await exec('UPDATE user_profile SET sex=NULL,sex_locked=false WHERE user_id=3');
  assert.equal((await revision()).sex_locked, true);
  assert.equal((await database.query("UPDATE user_profile SET sex='male' WHERE user_id=3 AND NOT sex_locked")).affectedRows, 0);
  console.log('010: legacy locked, new first entry, durable lock, revision and bio separation verified');

  await exec(migrations('011_legal_archive.sql'));
  assert.equal((await one('SELECT count(*)::int AS c FROM legal_translation')).c, 16);
  const strict = () => one("SELECT require_explicit FROM legal_publication WHERE consent_type='terms_of_service_acceptance'");
  assert.equal((await strict()).require_explicit, false);
  await assert.rejects(exec("UPDATE legal_translation SET document_sha256=repeat('a',64)"));
  await exec('SET ROLE histae_app');
  await assert.rejects(exec("DELETE FROM legal_translation"));
  assert.equal((await one('SELECT count(*)::int AS c FROM legal_translation')).c, 16);
  await exec('RESET ROLE');
  const actor = '00000000-0000-4000-8000-000000000001';
  const credential = '00000000-0000-4000-8000-000000000002';
  const session = '00000000-0000-4000-8000-000000000003';
  await database.query("INSERT INTO user_account VALUES($1,'superadmin',false,NULL)", [actor]);
  await database.query("INSERT INTO admin_webauthn_credential VALUES($1,$2,NULL)", [credential,actor]);
  await database.query("INSERT INTO admin_session VALUES($1,$2,$3,NULL,now()+interval '20min',now()+interval '30min',now())", [session,actor,credential]);
  const publish = async (expected, version) =>
    (await one("SELECT fct_publish_legal_document($1,$2,$3,600000,'terms_of_service_acceptance',$4,$5,NULL,'Fixture') AS result", [actor,session,credential,expected,version])).result;
  const valid = (await one("SELECT document_version FROM legal_translation WHERE consent_type='terms_of_service_acceptance' LIMIT 1")).document_version;
  assert.equal(await publish('legacy','unknown'), 'unknown_edition');
  assert.equal(await publish('legacy',valid), 'published');
  assert.equal(await publish('legacy',valid), 'conflict');
  assert.equal((await strict()).require_explicit, false);
  console.log('011: archive insert/read-only/immutability, unknown edition, publication conflict and explicit mode verified');
} finally {
  await database.close();
}
