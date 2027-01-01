INSERT INTO sms_send_control(singleton) VALUES (true) ON CONFLICT DO NOTHING;

INSERT INTO phone_blocklist_source(source) VALUES ('castle'),('ip1') ON CONFLICT DO NOTHING;

-- =========================================
-- INITIAL SUBSCRIPTION PLAN CATALOG
-- Run after schema, functions and triggers.
-- =========================================
INSERT INTO subscription_plan (
  code, display_name, monthly_price_cents, annual_price_cents, currency, weekly_continuation_limit
) VALUES ('free', 'Free', 0, 0, 'EUR', 2)
ON CONFLICT (code) DO NOTHING;

INSERT INTO subscription_plan (
  code, display_name, monthly_price_cents, annual_price_cents, currency, weekly_continuation_limit
) VALUES ('premium', 'Premium', 500, 4800, 'EUR', NULL)
ON CONFLICT (code) DO NOTHING;

-- BEGIN subscription plan features
INSERT INTO subscription_plan_feature (
  plan_code, feature_code, display_name, description, feature_value, sort_order
) VALUES
  ('free', 'messages', 'Messaging', 'Send messages during the initial window and after mutual continuation.', '{"included":true}'::jsonb, 0),
  ('free', 'photo_reveal', 'Mutual photo reveal', 'Reveal profile photos after both participants agree.', '{"included":true}'::jsonb, 1),
  ('free', 'continuations', '2 free credits each week', 'Each Free participant reserves their own credit. Both are charged after mutual agreement; at most five confirmed continuations per week.', '{"weekly_credits":2,"limit":5}'::jsonb, 2),
  ('free', 'advertising_credits', 'Optional rewarded videos', 'One verified video earns one credit. Up to three advertising credits can be held; unused credits expire every Monday at 00:00 UTC.', '{"reward_credits":1,"stock_limit":3,"carry_over":false,"reset_day":"monday"}'::jsonb, 3),
  ('premium', 'messages', 'Messaging', 'Send messages during the initial window and after mutual continuation.', '{"included":true}'::jsonb, 0),
  ('premium', 'photo_reveal', 'Mutual photo reveal', 'Reveal profile photos after both participants agree.', '{"included":true}'::jsonb, 1),
  ('premium', 'continuations', 'Unlimited continuations', 'No weekly limit or credit charge. Both participants must still agree.', '{"limit":"unlimited"}'::jsonb, 2),
  ('premium', 'no_ads', 'No advertising', 'Premium does not request rewarded videos.', '{"included":true}'::jsonb, 3)
ON CONFLICT (plan_code, feature_code) DO UPDATE SET
  display_name = EXCLUDED.display_name, description = EXCLUDED.description,
  feature_value = EXCLUDED.feature_value, sort_order = EXCLUDED.sort_order;
-- END subscription plan features

-- =========================================
-- INITIAL PERSONALITY TRAIT CATALOG
-- =========================================
INSERT INTO trait (name) VALUES
  ('Curieux'),
  ('Bienveillant'),
  ('Créatif'),
  ('Aventurier'),
  ('À l''écoute'),
  ('Ambitieux'),
  ('Drôle'),
  ('Calme'),
  ('Sociable'),
  ('Empathique'),
  ('Optimiste'),
  ('Passionné'),
  ('Authentique'),
  ('Sportif'),
  ('Gourmand')
ON CONFLICT (name) DO NOTHING;

-- Initial catalogue moved from the former migration 005.
INSERT INTO profile_question(id, code, prompt, category, display_order) VALUES
  ('51000000-0000-4000-8000-000000000001', 'ideal_sunday', 'À quoi ressemble ton dimanche idéal ?', 'daily_life', 10),
  ('51000000-0000-4000-8000-000000000002', 'talk_for_hours', 'De quoi pourrais-tu parler pendant des heures ?', 'conversation', 20),
  ('51000000-0000-4000-8000-000000000003', 'small_joy', 'Quel petit plaisir améliore toujours ta journée ?', 'daily_life', 30),
  ('51000000-0000-4000-8000-000000000004', 'make_me_laugh', 'Qu’est-ce qui te fait rire à tous les coups ?', 'personality', 40),
  ('51000000-0000-4000-8000-000000000005', 'ideal_date', 'Quel serait ton rendez-vous idéal ?', 'relationships', 50),
  ('51000000-0000-4000-8000-000000000006', 'want_to_learn', 'Qu’aimerais-tu apprendre prochainement ?', 'interests', 60),
  ('51000000-0000-4000-8000-000000000007', 'valued_quality', 'Quelle qualité apprécies-tu le plus chez les autres ?', 'relationships', 70),
  ('51000000-0000-4000-8000-000000000008', 'useless_talent', 'Quel est ton talent le plus inutile ?', 'personality', 80),
  ('51000000-0000-4000-8000-000000000009', 'recent_surprise', 'Quelle est la dernière chose qui t’a agréablement surpris·e ?', 'conversation', 90),
  ('51000000-0000-4000-8000-000000000010', 'well_get_along_if', 'On s’entendra bien si…', 'relationships', 100),
  ('51000000-0000-4000-8000-000000000011', 'perfect_evening', 'Pour toi, une soirée réussie, c’est quoi ?', 'daily_life', 110),
  ('51000000-0000-4000-8000-000000000012', 'spontaneous_adventure', 'Quelle aventure spontanée serais-tu prêt·e à tenter ?', 'interests', 120),
  ('51000000-0000-4000-8000-000000000013', 'favorite_tradition', 'Quelle tradition aimerais-tu toujours conserver ?', 'daily_life', 130),
  ('51000000-0000-4000-8000-000000000014', 'current_curiosity', 'Qu’est-ce qui éveille ta curiosité en ce moment ?', 'interests', 140),
  ('51000000-0000-4000-8000-000000000015', 'comfort_food', 'Quel plat te réconforte instantanément ?', 'daily_life', 150) ON CONFLICT DO NOTHING;


-- =========================================
-- 400 COMPLETE FAKE USERS (DEVELOPMENT ONLY)
-- =========================================
-- The rows below are inserted only when the current PostgreSQL transaction
-- defines `histae.seed_fake_users = on`. `pnpm run db:reset` enables this
-- setting exclusively for the local `histae-dev` database, never for production.
--
-- The UUIDs are deterministic, so rerunning the seed updates the same fake
-- users instead of creating duplicates. Phone values are non-reversible seed
-- placeholders and intentionally cannot be used to authenticate through the
-- mobile OTP flow. Fake profiles intentionally have no stored photo.
--
-- All four current legal choices are recorded. There is deliberately no
-- advertising consent: fixture profiles do not request or view advertisements.

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id,
    '+33990' || lpad(seed_number::text, 6, '0') AS fake_phone
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
)
INSERT INTO user_account (
  user_id,
  role,
  phone_number_hash,
  phone_number_encrypted,
  is_banned,
  banned_at,
  banned_reason,
  banned_by,
  deleted_at,
  anonymized_at,
  created_at
)
SELECT
  user_id,
  'user',
  encode(digest(fake_phone || ':histae-seed-only', 'sha256'), 'hex'),
  digest(fake_phone || ':non-reversible-encrypted-placeholder', 'sha256'),
  false,
  NULL,
  NULL,
  NULL,
  NULL,
  NULL,
  clock_timestamp() - make_interval(days => (400 - seed_number) % 120)
FROM fake_users
ON CONFLICT (user_id) DO UPDATE SET
  role = EXCLUDED.role,
  phone_number_hash = EXCLUDED.phone_number_hash,
  phone_number_encrypted = EXCLUDED.phone_number_encrypted,
  is_banned = false,
  banned_at = NULL,
  banned_reason = NULL,
  banned_by = NULL,
  deleted_at = NULL,
  anonymized_at = NULL;

WITH seed_values AS (
  SELECT
    ARRAY[
      'Alexandre', 'Antoine', 'Arthur', 'Baptiste', 'Clément', 'Enzo', 'Gabriel', 'Hugo', 'Jules', 'Léo',
      'Louis', 'Lucas', 'Mathis', 'Nathan', 'Nicolas', 'Noah', 'Paul', 'Raphaël', 'Thomas', 'Victor'
    ]::text[] AS male_names,
    ARRAY[
      'Alice', 'Ambre', 'Camille', 'Chloé', 'Clara', 'Emma', 'Inès', 'Jade', 'Jeanne', 'Juliette',
      'Léa', 'Lina', 'Louise', 'Manon', 'Nina', 'Rose', 'Sarah', 'Sofia', 'Zoé', 'Élise'
    ]::text[] AS female_names,
    ARRAY['Alix', 'Charlie', 'Claude', 'Dominique', 'Lou', 'Morgan', 'Sacha', 'Sam', 'Yaël', 'Éden']::text[] AS neutral_names,
    ARRAY[
      'Curieux de nature et toujours partant pour découvrir quelque chose de nouveau.',
      'Plutôt calme au quotidien, mais jamais contre une aventure improvisée.',
      'Attaché aux conversations sincères, à l''humour et aux petits plaisirs simples.',
      'Optimiste, sociable et heureux de partager de nouvelles expériences.',
      'Créatif dans l''âme, j''apprécie autant les sorties que les soirées tranquilles.',
      'Passionné par ce que j''entreprends et toujours à l''écoute des autres.',
      'À la recherche d''une belle complicité construite sans se presser.',
      'Un mélange de spontanéité, de bienveillance et de curiosité.',
      'J''aime rire, apprendre et profiter des bons moments à deux.',
      'Authentique et attentionné, je préfère les échanges qui ont du sens.'
    ]::text[] AS bios,
    ARRAY[
      'la randonnée', 'la cuisine', 'les voyages', 'le cinéma', 'la photographie',
      'les concerts', 'la lecture', 'le sport', 'les musées', 'les balades en ville'
    ]::text[] AS interests
), fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
)
INSERT INTO user_profile (user_id, firstname, birthdate, sex, bio)
SELECT
  fake_users.user_id,
  CASE
    WHEN seed_number <= 24 THEN
      seed_values.neutral_names[1 + ((seed_number - 1) % array_length(seed_values.neutral_names, 1))]
    WHEN seed_number % 2 = 0 THEN
      seed_values.female_names[1 + ((seed_number - 1) % array_length(seed_values.female_names, 1))]
    ELSE
      seed_values.male_names[1 + ((seed_number - 1) % array_length(seed_values.male_names, 1))]
  END || ' ' || lpad(seed_number::text, 3, '0'),
  current_date - make_interval(
    years => 18 + (seed_number % 43),
    days => (seed_number * 17) % 365
  ),
  CASE
    WHEN seed_number <= 24 THEN 'other'
    WHEN seed_number % 2 = 0 THEN 'female'
    ELSE 'male'
  END,
  seed_values.bios[1 + ((seed_number - 1) % array_length(seed_values.bios, 1))]
    || ' J''aime ' || seed_values.interests[1 + ((seed_number * 3 - 1) % array_length(seed_values.interests, 1))] || '.'
FROM fake_users
CROSS JOIN seed_values
ON CONFLICT (user_id) DO UPDATE SET
  firstname = EXCLUDED.firstname,
  birthdate = EXCLUDED.birthdate,
  sex = EXCLUDED.sex,
  bio = EXCLUDED.bio;

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
)
INSERT INTO user_preferences (user_id, min_age, max_age, max_distance_km, looking_for)
SELECT
  user_id,
  18,
  70,
  120,
  CASE WHEN seed_number <= 24 THEN 'other' ELSE 'both' END
FROM fake_users
ON CONFLICT (user_id) DO UPDATE SET
  min_age = EXCLUDED.min_age,
  max_age = EXCLUDED.max_age,
  max_distance_km = EXCLUDED.max_distance_km,
  looking_for = EXCLUDED.looking_for;

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
), positioned_users AS (
  SELECT
    user_id,
    seed_number,
    CASE (seed_number - 1) / 50
      WHEN 0 THEN 48.856600
      WHEN 1 THEN 45.764000
      WHEN 2 THEN 43.296500
      WHEN 3 THEN 50.629200
      WHEN 4 THEN 43.604700
      WHEN 5 THEN 44.837800
      WHEN 6 THEN 47.218400
      ELSE 48.573400
    END AS base_latitude,
    CASE (seed_number - 1) / 50
      WHEN 0 THEN 2.352200
      WHEN 1 THEN 4.835700
      WHEN 2 THEN 5.369800
      WHEN 3 THEN 3.057300
      WHEN 4 THEN 1.444200
      WHEN 5 THEN -0.579200
      WHEN 6 THEN -1.553600
      ELSE 7.752100
    END AS base_longitude
  FROM fake_users
)
INSERT INTO user_presence (user_id, latitude, longitude, is_location_fresh, updated_at)
SELECT
  user_id,
  base_latitude + ((((seed_number - 1) % 10) - 4.5) * 0.002),
  base_longitude + (((((seed_number - 1) / 10) % 5) - 2) * 0.002),
  true,
  clock_timestamp()
FROM positioned_users
ON CONFLICT (user_id) DO UPDATE SET
  latitude = EXCLUDED.latitude,
  longitude = EXCLUDED.longitude,
  is_location_fresh = true,
  updated_at = EXCLUDED.updated_at;

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
)
INSERT INTO user_subscription (user_id, plan, current_period_ends_at, updated_at)
SELECT
  user_id,
  CASE WHEN seed_number % 5 = 0 THEN 'premium' ELSE 'free' END,
  CASE WHEN seed_number % 5 = 0 THEN clock_timestamp() + INTERVAL '30 days' ELSE NULL END,
  clock_timestamp()
FROM fake_users
ON CONFLICT (user_id) DO UPDATE SET
  plan = EXCLUDED.plan,
  current_period_ends_at = EXCLUDED.current_period_ends_at,
  updated_at = EXCLUDED.updated_at;

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
), legal_choices(consent_type) AS (
  VALUES
    ('terms_of_service_acceptance'),
    ('privacy_notice_acknowledgement'),
    ('sensitive_data_consent'),
    ('location_consent')
)
INSERT INTO user_consent (
  user_id,
  consent_type,
  granted,
  document_version,
  ip_address,
  user_agent,
  granted_at,
  withdrawn_at
)
SELECT
  fake_users.user_id,
  legal_choices.consent_type,
  true,
  'development-unversioned',
  '192.0.2.' || (1 + ((seed_number - 1) % 250)),
  'histae-postgres-development-seed/1.0',
  clock_timestamp() - make_interval(days => (400 - seed_number) % 120),
  NULL
FROM fake_users
CROSS JOIN legal_choices
ON CONFLICT (user_id, consent_type)
  WHERE withdrawn_at IS NULL AND granted = true
DO UPDATE SET
  document_version = EXCLUDED.document_version,
  ip_address = EXCLUDED.ip_address,
  user_agent = EXCLUDED.user_agent,
  granted_at = EXCLUDED.granted_at,
  withdrawn_at = NULL;

WITH fake_users AS (
  SELECT
    seed_number,
    uuid_generate_v5(
      '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
      'histae-development-fake-user-' || seed_number
    ) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
), ranked_traits AS (
  SELECT
    id,
    row_number() OVER (ORDER BY name)::integer AS position,
    count(*) OVER ()::integer AS trait_count
  FROM trait
)
INSERT INTO user_trait (user_id, trait_id)
SELECT fake_users.user_id, ranked_traits.id
FROM fake_users
JOIN ranked_traits ON ranked_traits.position IN (
  1 + mod(fake_users.seed_number - 1, ranked_traits.trait_count),
  1 + mod(fake_users.seed_number + 4, ranked_traits.trait_count),
  1 + mod(fake_users.seed_number + 9, ranked_traits.trait_count)
)
ON CONFLICT (user_id, trait_id) DO NOTHING;

-- Keep sample bios private until reviewed.
WITH fake_users AS (
  SELECT uuid_generate_v5('47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
    'histae-development-fake-user-' || seed_number) AS user_id
  FROM generate_series(1, 400) AS generated(seed_number)
  WHERE current_setting('histae.seed_fake_users', true) = 'on'
)
INSERT INTO content_moderation_case (user_id, content_type, bio_user_id, status, reason_codes, policy_version)
SELECT user_id, 'bio', user_id, 'pending', ARRAY[]::text[], 'development_seed_v1'
FROM user_profile JOIN fake_users USING (user_id)
WHERE bio IS NOT NULL AND btrim(bio) <> ''
ON CONFLICT DO NOTHING;

DO $$
DECLARE
  complete_user_count integer;
BEGIN
  IF current_setting('histae.seed_fake_users', true) = 'on' THEN
    WITH fake_users AS (
      SELECT uuid_generate_v5(
        '47b99d44-aed4-4b6f-9a2f-66f8655170e1'::uuid,
        'histae-development-fake-user-' || seed_number
      ) AS user_id
      FROM generate_series(1, 400) AS generated(seed_number)
    ), consent_counts AS (
      SELECT user_id, count(*) AS consent_count
      FROM user_consent
      WHERE granted = true AND withdrawn_at IS NULL
      GROUP BY user_id
    ), trait_counts AS (
      SELECT user_id, count(*) AS trait_count
      FROM user_trait
      GROUP BY user_id
    )
    SELECT count(*) INTO complete_user_count
    FROM fake_users
    JOIN user_account USING (user_id)
    JOIN user_profile USING (user_id)
    JOIN user_preferences USING (user_id)
    JOIN user_presence USING (user_id)
    JOIN user_subscription USING (user_id)
    JOIN consent_counts USING (user_id)
    JOIN trait_counts USING (user_id)
    WHERE user_account.deleted_at IS NULL
      AND user_account.is_banned = false
      AND user_profile.sex IS NOT NULL
      AND user_profile.bio IS NOT NULL
      AND user_presence.is_location_fresh = true
      AND consent_counts.consent_count = 4
      AND trait_counts.trait_count >= 3;

    IF complete_user_count <> 400 THEN
      RAISE EXCEPTION 'Expected 400 complete fake users, found %', complete_user_count;
    END IF;
  END IF;
END;
$$;

-- BEGIN catalog translations
-- Initialize known canonical labels only; never attach stock translations to a customized question.
-- Subsequent migrations skip this section to preserve edits and deliberate removals.
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Curious' FROM trait WHERE name='Curieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Curioso' FROM trait WHERE name='Curieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Curioso' FROM trait WHERE name='Curieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Kind' FROM trait WHERE name='Bienveillant' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Amable' FROM trait WHERE name='Bienveillant' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Gentile' FROM trait WHERE name='Bienveillant' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Creative' FROM trait WHERE name='Créatif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Creativo' FROM trait WHERE name='Créatif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Creativo' FROM trait WHERE name='Créatif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Adventurous' FROM trait WHERE name='Aventurier' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Aventurero' FROM trait WHERE name='Aventurier' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Avventuroso' FROM trait WHERE name='Aventurier' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','A good listener' FROM trait WHERE name='À l''écoute' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Buen oyente' FROM trait WHERE name='À l''écoute' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Attento agli altri' FROM trait WHERE name='À l''écoute' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Ambitious' FROM trait WHERE name='Ambitieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Ambicioso' FROM trait WHERE name='Ambitieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Ambizioso' FROM trait WHERE name='Ambitieux' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Funny' FROM trait WHERE name='Drôle' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Divertido' FROM trait WHERE name='Drôle' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Divertente' FROM trait WHERE name='Drôle' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Calm' FROM trait WHERE name='Calme' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Tranquilo' FROM trait WHERE name='Calme' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Tranquillo' FROM trait WHERE name='Calme' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Sociable' FROM trait WHERE name='Sociable' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Sociable' FROM trait WHERE name='Sociable' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Socievole' FROM trait WHERE name='Sociable' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Empathetic' FROM trait WHERE name='Empathique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Empático' FROM trait WHERE name='Empathique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Empatico' FROM trait WHERE name='Empathique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Optimistic' FROM trait WHERE name='Optimiste' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Optimista' FROM trait WHERE name='Optimiste' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Ottimista' FROM trait WHERE name='Optimiste' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Passionate' FROM trait WHERE name='Passionné' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Apasionado' FROM trait WHERE name='Passionné' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Appassionato' FROM trait WHERE name='Passionné' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Authentic' FROM trait WHERE name='Authentique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Auténtico' FROM trait WHERE name='Authentique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Autentico' FROM trait WHERE name='Authentique' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Sporty' FROM trait WHERE name='Sportif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Deportista' FROM trait WHERE name='Sportif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Sportivo' FROM trait WHERE name='Sportif' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'en','Food lover' FROM trait WHERE name='Gourmand' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'es','Amante de la buena comida' FROM trait WHERE name='Gourmand' ON CONFLICT DO NOTHING;
INSERT INTO trait_translation(trait_id,language,name) SELECT id,'it','Amante della buona cucina' FROM trait WHERE name='Gourmand' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What does your ideal Sunday look like?' FROM profile_question WHERE code='ideal_sunday' AND id='51000000-0000-4000-8000-000000000001' AND prompt='À quoi ressemble ton dimanche idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Cómo es tu domingo ideal?' FROM profile_question WHERE code='ideal_sunday' AND id='51000000-0000-4000-8000-000000000001' AND prompt='À quoi ressemble ton dimanche idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Com’è la tua domenica ideale?' FROM profile_question WHERE code='ideal_sunday' AND id='51000000-0000-4000-8000-000000000001' AND prompt='À quoi ressemble ton dimanche idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What could you talk about for hours?' FROM profile_question WHERE code='talk_for_hours' AND id='51000000-0000-4000-8000-000000000002' AND prompt='De quoi pourrais-tu parler pendant des heures ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿De qué podrías hablar durante horas?' FROM profile_question WHERE code='talk_for_hours' AND id='51000000-0000-4000-8000-000000000002' AND prompt='De quoi pourrais-tu parler pendant des heures ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Di cosa potresti parlare per ore?' FROM profile_question WHERE code='talk_for_hours' AND id='51000000-0000-4000-8000-000000000002' AND prompt='De quoi pourrais-tu parler pendant des heures ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What little pleasure always brightens your day?' FROM profile_question WHERE code='small_joy' AND id='51000000-0000-4000-8000-000000000003' AND prompt='Quel petit plaisir améliore toujours ta journée ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué pequeño placer siempre te alegra el día?' FROM profile_question WHERE code='small_joy' AND id='51000000-0000-4000-8000-000000000003' AND prompt='Quel petit plaisir améliore toujours ta journée ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Quale piccolo piacere ti migliora sempre la giornata?' FROM profile_question WHERE code='small_joy' AND id='51000000-0000-4000-8000-000000000003' AND prompt='Quel petit plaisir améliore toujours ta journée ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What always makes you laugh?' FROM profile_question WHERE code='make_me_laugh' AND id='51000000-0000-4000-8000-000000000004' AND prompt='Qu’est-ce qui te fait rire à tous les coups ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué te hace reír siempre?' FROM profile_question WHERE code='make_me_laugh' AND id='51000000-0000-4000-8000-000000000004' AND prompt='Qu’est-ce qui te fait rire à tous les coups ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Cosa ti fa ridere ogni volta?' FROM profile_question WHERE code='make_me_laugh' AND id='51000000-0000-4000-8000-000000000004' AND prompt='Qu’est-ce qui te fait rire à tous les coups ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What would your ideal date be?' FROM profile_question WHERE code='ideal_date' AND id='51000000-0000-4000-8000-000000000005' AND prompt='Quel serait ton rendez-vous idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Cómo sería tu cita ideal?' FROM profile_question WHERE code='ideal_date' AND id='51000000-0000-4000-8000-000000000005' AND prompt='Quel serait ton rendez-vous idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Come sarebbe il tuo appuntamento ideale?' FROM profile_question WHERE code='ideal_date' AND id='51000000-0000-4000-8000-000000000005' AND prompt='Quel serait ton rendez-vous idéal ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What would you like to learn next?' FROM profile_question WHERE code='want_to_learn' AND id='51000000-0000-4000-8000-000000000006' AND prompt='Qu’aimerais-tu apprendre prochainement ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué te gustaría aprender próximamente?' FROM profile_question WHERE code='want_to_learn' AND id='51000000-0000-4000-8000-000000000006' AND prompt='Qu’aimerais-tu apprendre prochainement ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Cosa ti piacerebbe imparare prossimamente?' FROM profile_question WHERE code='want_to_learn' AND id='51000000-0000-4000-8000-000000000006' AND prompt='Qu’aimerais-tu apprendre prochainement ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What quality do you value most in others?' FROM profile_question WHERE code='valued_quality' AND id='51000000-0000-4000-8000-000000000007' AND prompt='Quelle qualité apprécies-tu le plus chez les autres ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué cualidad valoras más en los demás?' FROM profile_question WHERE code='valued_quality' AND id='51000000-0000-4000-8000-000000000007' AND prompt='Quelle qualité apprécies-tu le plus chez les autres ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Quale qualità apprezzi di più negli altri?' FROM profile_question WHERE code='valued_quality' AND id='51000000-0000-4000-8000-000000000007' AND prompt='Quelle qualité apprécies-tu le plus chez les autres ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What is your most useless talent?' FROM profile_question WHERE code='useless_talent' AND id='51000000-0000-4000-8000-000000000008' AND prompt='Quel est ton talent le plus inutile ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Cuál es tu talento más inútil?' FROM profile_question WHERE code='useless_talent' AND id='51000000-0000-4000-8000-000000000008' AND prompt='Quel est ton talent le plus inutile ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Qual è il tuo talento più inutile?' FROM profile_question WHERE code='useless_talent' AND id='51000000-0000-4000-8000-000000000008' AND prompt='Quel est ton talent le plus inutile ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What was the last thing that pleasantly surprised you?' FROM profile_question WHERE code='recent_surprise' AND id='51000000-0000-4000-8000-000000000009' AND prompt='Quelle est la dernière chose qui t’a agréablement surpris·e ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué fue lo último que te sorprendió gratamente?' FROM profile_question WHERE code='recent_surprise' AND id='51000000-0000-4000-8000-000000000009' AND prompt='Quelle est la dernière chose qui t’a agréablement surpris·e ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Qual è l’ultima cosa che ti ha sorpreso piacevolmente?' FROM profile_question WHERE code='recent_surprise' AND id='51000000-0000-4000-8000-000000000009' AND prompt='Quelle est la dernière chose qui t’a agréablement surpris·e ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','We will get along if…' FROM profile_question WHERE code='well_get_along_if' AND id='51000000-0000-4000-8000-000000000010' AND prompt='On s’entendra bien si…' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','Nos llevaremos bien si…' FROM profile_question WHERE code='well_get_along_if' AND id='51000000-0000-4000-8000-000000000010' AND prompt='On s’entendra bien si…' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Andremo d’accordo se…' FROM profile_question WHERE code='well_get_along_if' AND id='51000000-0000-4000-8000-000000000010' AND prompt='On s’entendra bien si…' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What makes a perfect evening for you?' FROM profile_question WHERE code='perfect_evening' AND id='51000000-0000-4000-8000-000000000011' AND prompt='Pour toi, une soirée réussie, c’est quoi ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Cómo es para ti una noche perfecta?' FROM profile_question WHERE code='perfect_evening' AND id='51000000-0000-4000-8000-000000000011' AND prompt='Pour toi, une soirée réussie, c’est quoi ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Com’è per te una serata perfetta?' FROM profile_question WHERE code='perfect_evening' AND id='51000000-0000-4000-8000-000000000011' AND prompt='Pour toi, une soirée réussie, c’est quoi ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What spontaneous adventure would you try?' FROM profile_question WHERE code='spontaneous_adventure' AND id='51000000-0000-4000-8000-000000000012' AND prompt='Quelle aventure spontanée serais-tu prêt·e à tenter ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué aventura espontánea te atreverías a probar?' FROM profile_question WHERE code='spontaneous_adventure' AND id='51000000-0000-4000-8000-000000000012' AND prompt='Quelle aventure spontanée serais-tu prêt·e à tenter ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Quale avventura spontanea vorresti provare?' FROM profile_question WHERE code='spontaneous_adventure' AND id='51000000-0000-4000-8000-000000000012' AND prompt='Quelle aventure spontanée serais-tu prêt·e à tenter ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What tradition would you always like to keep?' FROM profile_question WHERE code='favorite_tradition' AND id='51000000-0000-4000-8000-000000000013' AND prompt='Quelle tradition aimerais-tu toujours conserver ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué tradición te gustaría conservar siempre?' FROM profile_question WHERE code='favorite_tradition' AND id='51000000-0000-4000-8000-000000000013' AND prompt='Quelle tradition aimerais-tu toujours conserver ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Quale tradizione vorresti conservare per sempre?' FROM profile_question WHERE code='favorite_tradition' AND id='51000000-0000-4000-8000-000000000013' AND prompt='Quelle tradition aimerais-tu toujours conserver ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What sparks your curiosity right now?' FROM profile_question WHERE code='current_curiosity' AND id='51000000-0000-4000-8000-000000000014' AND prompt='Qu’est-ce qui éveille ta curiosité en ce moment ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué despierta tu curiosidad en este momento?' FROM profile_question WHERE code='current_curiosity' AND id='51000000-0000-4000-8000-000000000014' AND prompt='Qu’est-ce qui éveille ta curiosité en ce moment ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Cosa suscita la tua curiosità in questo momento?' FROM profile_question WHERE code='current_curiosity' AND id='51000000-0000-4000-8000-000000000014' AND prompt='Qu’est-ce qui éveille ta curiosité en ce moment ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'en','What food instantly comforts you?' FROM profile_question WHERE code='comfort_food' AND id='51000000-0000-4000-8000-000000000015' AND prompt='Quel plat te réconforte instantanément ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'es','¿Qué plato te reconforta al instante?' FROM profile_question WHERE code='comfort_food' AND id='51000000-0000-4000-8000-000000000015' AND prompt='Quel plat te réconforte instantanément ?' ON CONFLICT DO NOTHING;
INSERT INTO profile_question_translation(question_id,language,prompt) SELECT id,'it','Quale piatto ti fa sentire subito meglio?' FROM profile_question WHERE code='comfort_food' AND id='51000000-0000-4000-8000-000000000015' AND prompt='Quel plat te réconforte instantanément ?' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'fr',display_name FROM subscription_plan WHERE code='free' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'en',display_name FROM subscription_plan WHERE code='free' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'es',display_name FROM subscription_plan WHERE code='free' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'it',display_name FROM subscription_plan WHERE code='free' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Messagerie','Échangez pendant la fenêtre initiale, puis après un accord mutuel.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Messaging','Send messages during the initial window and after mutual continuation.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Mensajería','Intercambia mensajes durante el periodo inicial y después de continuar de mutuo acuerdo.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Messaggistica','Scambiate messaggi durante la finestra iniziale e dopo aver scelto entrambi di continuare.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Révélation mutuelle des photos','Les photos sont révélées uniquement après l’accord des deux personnes.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Mutual photo reveal','Reveal profile photos after both participants agree.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Fotos con acuerdo mutuo','Las fotos se muestran cuando ambas personas están de acuerdo.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Foto con consenso reciproco','Le foto vengono mostrate solo dopo il consenso di entrambe le persone.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
-- BEGIN continuation policy translations
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','2 crédits gratuits par semaine','Chaque personne Free réserve son crédit. Les deux crédits sont débités après deux accords, avec au plus cinq continuations confirmées par semaine.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='continuations' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','2 free credits each week','Each Free participant reserves their own credit. Both are charged after mutual agreement; at most five confirmed continuations per week.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='continuations' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','2 créditos gratis por semana','Cada persona Free reserva su crédito. Ambos se descuentan tras el acuerdo mutuo, con un máximo de cinco continuaciones confirmadas por semana.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='continuations' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','2 crediti gratuiti a settimana','Ogni persona Free prenota il proprio credito. Entrambi vengono addebitati dopo il consenso reciproco, per un massimo di cinque continuazioni confermate a settimana.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='continuations' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Vidéos récompensées facultatives','Une vidéo validée rapporte un crédit. Le stock est limité à trois crédits publicitaires ; les crédits inutilisés expirent chaque lundi à 00:00 UTC.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='advertising_credits' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Optional rewarded videos','One verified video earns one credit. Up to three advertising credits can be held; unused credits expire every Monday at 00:00 UTC.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='advertising_credits' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Vídeos recompensados opcionales','Un vídeo validado otorga un crédito. El saldo máximo es de tres créditos publicitarios; los créditos no utilizados caducan cada lunes a las 00:00 UTC.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='advertising_credits' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Video con ricompensa facoltativi','Un video verificato offre un credito. Il saldo massimo è di tre crediti pubblicitari; i crediti inutilizzati scadono ogni lunedì alle 00:00 UTC.' FROM subscription_plan_feature WHERE plan_code='free' AND feature_code='advertising_credits' ON CONFLICT (plan_code,feature_code,language) DO UPDATE SET display_name=EXCLUDED.display_name,description=EXCLUDED.description;
-- END continuation policy translations
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'fr',display_name FROM subscription_plan WHERE code='premium' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'en',display_name FROM subscription_plan WHERE code='premium' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'es',display_name FROM subscription_plan WHERE code='premium' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_translation(plan_code,language,display_name) SELECT code,'it',display_name FROM subscription_plan WHERE code='premium' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Messagerie','Échangez pendant la fenêtre initiale, puis après un accord mutuel.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Messaging','Send messages during the initial window and after mutual continuation.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Mensajería','Intercambia mensajes durante el periodo inicial y después de continuar de mutuo acuerdo.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Messaggistica','Scambiate messaggi durante la finestra iniziale e dopo aver scelto entrambi di continuare.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='messages' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Révélation mutuelle des photos','Les photos sont révélées uniquement après l’accord des deux personnes.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Mutual photo reveal','Reveal profile photos after both participants agree.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Fotos con acuerdo mutuo','Las fotos se muestran cuando ambas personas están de acuerdo.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Foto con consenso reciproco','Le foto vengono mostrate solo dopo il consenso di entrambe le persone.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='photo_reveal' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Continuations illimitées','Aucun plafond hebdomadaire ni débit de crédit. Les deux personnes doivent toujours être d’accord.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='continuations' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','Unlimited continuations','No weekly limit or credit charge. Both participants must still agree.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='continuations' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Continuaciones ilimitadas','Sin límite semanal ni gasto de créditos. Ambas personas deben estar de acuerdo.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='continuations' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Continuazioni illimitate','Nessun limite settimanale né addebito di crediti. Serve sempre il consenso di entrambe le persone.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='continuations' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'fr','Sans publicité','Premium ne propose pas de vidéos récompensées.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='no_ads' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'en','No advertising','Premium does not request rewarded videos.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='no_ads' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'es','Sin publicidad','Premium no solicita vídeos recompensados.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='no_ads' ON CONFLICT DO NOTHING;
INSERT INTO subscription_plan_feature_translation(plan_code,feature_code,language,display_name,description) SELECT plan_code,feature_code,'it','Senza pubblicità','Premium non richiede video con ricompensa.' FROM subscription_plan_feature WHERE plan_code='premium' AND feature_code='no_ads' ON CONFLICT DO NOTHING;
-- END catalog translations

-- Optional import into an empty catalogue. Pre-009 snapshots used compatibility mode.
DO $$
DECLARE
  snapshot jsonb := nullif(current_setting('histae.legal_import', true), '')::jsonb;
  item record;
BEGIN
  IF snapshot IS NOT NULL THEN
    IF jsonb_typeof(snapshot->'documents') IS DISTINCT FROM 'array' OR EXISTS (
        SELECT FROM jsonb_array_elements(snapshot->'documents') d
        WHERE NOT d ? 'document_date' OR jsonb_typeof(d->'required_document_version') IS DISTINCT FROM 'string'
          OR jsonb_typeof(d->'document_date') NOT IN ('null','string')) THEN
      RAISE EXCEPTION 'Invalid legal document metadata';
    END IF;
    FOR item IN SELECT * FROM jsonb_to_recordset(snapshot->'documents')
        AS d(consent_type text,required_document_version text,document_date text)
    LOOP
      IF item.required_document_version IS NULL
         OR item.required_document_version COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
         OR (item.document_date IS NOT NULL AND (item.document_date !~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'
             OR item.document_date::date::text <> item.document_date)) THEN
        RAISE EXCEPTION 'Invalid legal snapshot';
      END IF;
      INSERT INTO public.legal_publication(consent_type,document_version,document_date,review_reference,require_explicit)
      VALUES (item.consent_type,item.required_document_version,item.document_date::date,
              nullif(btrim(snapshot->>'review_reference'),''),false);
    END LOOP;
    IF (SELECT count(*) FROM public.legal_publication) <> 4 THEN
      RAISE EXCEPTION 'Incomplete legal snapshot';
    END IF;
  END IF;
END
$$;

INSERT INTO public.legal_publication_history(consent_type,document_version)
SELECT consent_type,document_version FROM public.user_consent
UNION SELECT consent_type,document_version FROM public.legal_publication
ON CONFLICT DO NOTHING;

INSERT INTO public.legal_translation VALUES
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'fr', 'https://www.histae.com/fr/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', 'a61a9bfff4bada763f74799c12624c15d21e241343d91e70bf722fda6651bb1a'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'en', 'https://www.histae.com/en/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', '88b54cc982e6118c63987eb64dd75b8097f21acbb83e1251a82704346d428379'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'es', 'https://www.histae.com/es/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', 'f0c1be2a17faffc68f36a786bda33f22d61ed6bf06f254b676a0579cb670c4a8'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'it', 'https://www.histae.com/it/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', '92adb5d810cefe4e0ed71a0eedf13c263976ceb9c249f195ff4362c4a1724117'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'fr', 'https://www.histae.com/fr/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '833dde3aadb4e79ed99aadbc01c2bfd619cbfb39bdf39fd2f18ad957a0136121'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'en', 'https://www.histae.com/en/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '0370279ff8f6048130a122ff01113a026f42430fcf75e41d549fbbc41002408d'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'es', 'https://www.histae.com/es/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '77a5a2b9fa1b421d01cbe901ff220a921033a8d18b13d373f5bb2383541c27aa'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'it', 'https://www.histae.com/it/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '608866a1e22a3ef2023aac4e259a33465bb027269a63495e04e7b854649e0d4e'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'fr', 'https://www.histae.com/fr/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', '34aee4f88a103eb6424921b8421c9aa446c121244e220bc9ace7115e0fd9b087'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'en', 'https://www.histae.com/en/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', '8399d79ef5beca1e4ffdc53949c02a31138c020f6ca099526ca555264d1dd867'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'es', 'https://www.histae.com/es/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', 'a272b1942224d1955a3cf9d321e8daf1b42f0cd973e9ac14c56c76ef3f15c028'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'it', 'https://www.histae.com/it/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', 'c774bf1c2c7916d3f298745afdb2f9f7f2ab5a2b0c3d35f3adb407d70dac6526'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'fr', 'https://www.histae.com/fr/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', '8b3ff67183c033f848cc94667f836edcaa42644960f29417af0fefaf46d50307'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'en', 'https://www.histae.com/en/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', 'fa780c2d1384937939bb530152613104164842d5f056e80844c26e79f64866b6'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'es', 'https://www.histae.com/es/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', 'f4552af5cdff5c9d65c120d2750e1fef3a303d2edec458f6fbb8aa6af57253d0'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'it', 'https://www.histae.com/it/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', '554f3c5a3d255778a93d1957c821ef1f1ff700640c346cdd0448e1fe47e771e9');

-- Reject a collision rather than attaching a new digest to a historical edition.
DO $$
BEGIN
    IF EXISTS (SELECT FROM public.legal_translation t
        JOIN public.legal_publication_history h USING(consent_type,document_version)) THEN
        RAISE EXCEPTION 'archive version already in use';
    END IF;
END;
$$;

DO $import$
DECLARE item jsonb;
BEGIN
  FOR item IN SELECT * FROM jsonb_array_elements($seed$__LEGAL_SEED__$seed$::jsonb) LOOP
    -- Les deux clés étrangères sont vérifiées à la fin de la même instruction.
    WITH document AS (
      INSERT INTO public.legal_document(slug,consent_type,initial_version,policy_version)
      VALUES (item->>'slug',item->>'consent_type',item->>'version',
              CASE WHEN item->>'consent_type' IS NULL THEN item->>'version' END)
      RETURNING slug,initial_version
    )
    INSERT INTO public.legal_edition(slug,version,translations)
      SELECT slug,initial_version,item->'translations' FROM document;
  END LOOP;
  IF (SELECT count(*) FROM public.legal_edition)<>6 OR EXISTS (
    SELECT FROM public.legal_translation t
    LEFT JOIN public.legal_document d USING(consent_type)
    LEFT JOIN public.legal_edition e ON e.slug=d.slug AND e.version=t.document_version
    WHERE e.slug IS NULL OR t.document_sha256 IS DISTINCT FROM
      encode(sha256(convert_to(e.translations->>t.document_language,'UTF8')),'hex')
  ) OR (SELECT count(*) FROM public.legal_translation)<>16 OR EXISTS (
    SELECT FROM public.legal_publication p JOIN public.legal_document d USING(consent_type)
    WHERE left(p.document_version,3)='ed-' AND p.document_version<>d.initial_version
  ) THEN RAISE EXCEPTION 'Missing or mismatched historical legal content'; END IF;
END
$import$;
