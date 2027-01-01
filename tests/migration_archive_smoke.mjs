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
    CREATE TABLE user_profile (
      user_id integer PRIMARY KEY, firstname text, birthdate date, sex text, bio text,
      sex_locked boolean NOT NULL DEFAULT false, identity_revision uuid NOT NULL DEFAULT gen_random_uuid()
    );
    CREATE TABLE user_consent(user_id uuid,consent_type text,document_version text,granted boolean,withdrawn_at timestamptz);
    CREATE TABLE user_account(user_id uuid PRIMARY KEY, role text,is_banned boolean,deleted_at timestamptz);
    CREATE TABLE admin_webauthn_credential(id uuid PRIMARY KEY,user_id uuid,revoked_at timestamptz);
    CREATE TABLE admin_session (
      id uuid PRIMARY KEY, user_id uuid, credential_id uuid, revoked_at timestamptz,
      idle_expires_at timestamptz, absolute_expires_at timestamptz, authenticated_at timestamptz
    );
  `);

  // Load the profile and legal objects without the unrelated PostGIS schema.
  const schema = migrations('001_schema_postgres.sql');
  const triggers = migrations('002_trigger_postgres.sql');
  const functions = migrations('003_function_postgres.sql');
  const seedSql = migrations('004_insert_postgres.sql');
  await exec(functions.split('-- @application')[0]);
  await exec(schema.slice(schema.indexOf('CREATE TABLE public.legal_publication ('),
    schema.indexOf('CREATE TABLE public.histae_migration (')).replaceAll('DEFAULT uuidv7()', 'DEFAULT gen_random_uuid()'));
  await exec(functions.slice(functions.indexOf('CREATE FUNCTION public.fct_keep_sex_lock')));
  await exec(triggers.slice(triggers.indexOf('CREATE TRIGGER trg_keep_sex_lock')));
  await exec(seedSql.slice(seedSql.indexOf('INSERT INTO public.legal_translation VALUES'))
    .replace('__LEGAL_SEED__', () => migrations('005_legal_seed.json')));
  await exec(`
    INSERT INTO user_profile(user_id,firstname,birthdate,sex,bio,sex_locked) VALUES
      (1,'Fixture A','1995-01-01',NULL,'bio',true),(2,'Fixture B','1994-01-01','male','bio',false);
    INSERT INTO legal_publication(consent_type,document_version,review_reference,require_explicit)
      VALUES('terms_of_service_acceptance','legacy','existing',false);
  `);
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

  const identity = [actor, session, credential];
  const cards = async () => (await database.query('SELECT item FROM fct_legal_overview($1,$2,$3)', identity)).rows.map(r => r.item);
  const history = async (slug, section, cursor = null) =>
    (await database.query('SELECT * FROM fct_legal_document_history($1,$2,$3,$4,$5,$6,1)', [...identity, slug, section, cursor])).rows;
  await exec("INSERT INTO legal_draft(slug, base_version, translations, in_review, edited_by) SELECT slug,'legacy',translations,true,gen_random_uuid() FROM legal_edition WHERE slug='terms-of-use'");
  await exec('SET ROLE histae_app');
  const overview = await cards();
  assert.equal(overview.length, 6);
  assert.equal(overview.filter(card => card.verified).length, 3);
  assert.equal(overview.filter(card => card.publishable_versions.length === 1).length, 3);
  const terms = overview.find(card => card.slug === 'terms-of-use');
  assert.equal(terms.draft_status, 'stale');
  assert.deepEqual(terms.publishable_versions, []);
  assert(!('translations' in terms));
  assert.equal((await history('terms-of-use', 'publications'))[0].entry.document_version, valid);
  assert.deepEqual(await history('privacy-policy', 'publications'), []);
  assert.deepEqual(await history('terms-of-use', 'references'), []);
  assert.deepEqual(await history('terms-of-use', 'modes'), []);
  const [policy] = await history('acceptable-use-policy', 'editions');
  assert.equal(policy.entry.published_at, null);
  assert.deepEqual(await history('acceptable-use-policy', 'editions', policy.sort_key), []);
  const current = async () => (await cards()).find(card => card.slug === 'privacy-policy');
  const translations = { fr: '# Texte', en: '# Text', es: '# Texto', it: '# Testo' };
  const edit = async (revision, action, body) => (await one(
    "SELECT fct_edit_legal_content($1,$2,$3,600000,'privacy-policy',NULL,$4,$5,$6,'Review',NULL) AS result",
    [...identity, revision, action, body])).result;
  const draft = async () => (await one(
    "SELECT fct_read_legal_editor($1,$2,$3,'privacy-policy')->'draft' AS draft", identity)).draft;
  assert.equal(await edit(null, 'save', translations), 'updated');
  assert.equal((await current()).draft_status, 'saved');
  const initial = (await draft()).revision;
  assert.equal(await edit(initial, 'review', translations), 'updated');
  assert.equal((await current()).draft_status, 'review');
  assert.equal(await edit(initial, 'publish', null), 'conflict');
  assert.equal(await edit((await draft()).revision, 'publish', null), 'published');
  assert.equal((await current()).draft_status, 'none');
  assert.equal((await current()).verified, true);
  const [published] = await history('privacy-policy', 'editions');
  const [seed] = await history('privacy-policy', 'editions', published.sort_key);
  assert.equal(published.entry.published_by, actor);
  assert.equal(seed.entry.published_at, null);
  assert.equal((await one("SELECT fct_change_legal_mode($1,$2,$3,600000,'terms_of_service_acceptance',$4,false,true,'Review',false) AS result", [...identity, valid])).result, 'updated');
  const [mode] = await history('terms-of-use', 'modes');
  assert.equal(mode.entry.previous_mode, false);
  assert.equal(mode.entry.require_explicit, true);
  assert.equal(mode.entry.reason, 'Review');
  assert.deepEqual(await history('privacy-policy', 'modes'), []);
  await exec('RESET ROLE');
  await exec("UPDATE user_account SET role='admin'");
  await assert.rejects(cards(), { code: '42501' });
  await assert.rejects(history('terms-of-use', 'modes'), { code: '42501' });
  console.log('012–013: six cards, draft isolation, archive eligibility, scoped history and access controls verified');
} finally {
  await database.close();
}
