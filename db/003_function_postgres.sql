-- Fonctions immuables utilisées dans les contraintes CHECK de 001.

CREATE FUNCTION public.legal_content_version(slug text, body jsonb)
RETURNS text LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog AS $$
  SELECT 'ed-' || left(encode(sha256(convert_to(
    '[' || to_json(slug)::text || ',["fr","en","es","it"],[' ||
    string_agg('"' || encode(sha256(convert_to(body->>lang,'UTF8')), 'hex') || '"', ',' ORDER BY n)
    || ']]', 'UTF8')), 'hex'),40)
  FROM unnest(ARRAY['fr','en','es','it']) WITH ORDINALITY AS l(lang,n)
$$;
CREATE FUNCTION public.legal_content_valid(body jsonb, complete boolean)
RETURNS boolean LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog AS $$
 SELECT jsonb_typeof(body)='object' AND body ?& ARRAY['fr','en','es','it']
   AND NOT EXISTS (SELECT FROM jsonb_each(body) AS t(lang,txt)
      WHERE lang NOT IN ('fr','en','es','it') OR jsonb_typeof(txt)<>'string'
        OR octet_length(body->>lang)>65536 OR strpos(body->>lang,chr(13))>0
        OR (complete AND (body->>lang) !~ '^# [^[:space:]]'))
$$;

-- @application

-- A match keeps its original pair even after erasure removes a match_state.
CREATE FUNCTION fct_keep_match_pair() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'match_pair_immutable';
END;
$$;

CREATE OR REPLACE FUNCTION fct_require_live_match() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
    member uuid;
    participant record;
    first_id uuid;
    second_id uuid;
BEGIN
    IF TG_TABLE_NAME = 'chat_message' THEN
        member := NEW.sender_id;
    ELSE
        member := NEW.user_id;
    END IF;

    -- Pin the match before taking the two account locks in UUID order.
    SELECT user1_id, user2_id INTO first_id, second_id
    FROM public.match_init WHERE id = NEW.match_id FOR KEY SHARE;
    IF NOT FOUND THEN
        RAISE EXCEPTION USING ERRCODE = '23503', MESSAGE = 'match_missing';
    END IF;
    IF member NOT IN (first_id, second_id) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'match_participant_required';
    END IF;
    FOR participant IN
        SELECT user_id, deleted_at FROM public.user_account
        WHERE user_id IN (first_id, second_id) ORDER BY user_id FOR SHARE
    LOOP
        IF participant.deleted_at IS NOT NULL THEN
            RAISE EXCEPTION USING ERRCODE = 'P0E01', MESSAGE = 'account_unavailable';
        END IF;
    END LOOP;
    RETURN NEW;
END;
$$;

-- @end-017

CREATE FUNCTION effective_subscription_at(p_user_id uuid, p_at timestamptz)
RETURNS TABLE (
    user_id uuid, plan text, provider text, provider_subscription_id text, provider_price_id text,
    billing_period text, status text, cancel_at_period_end boolean,
    current_period_starts_at timestamptz, current_period_ends_at timestamptz,
    canceled_at timestamptz, access_granted boolean,
    provider_event_created_at timestamptz, updated_at timestamptz
) LANGUAGE sql STABLE AS $body$
WITH complimentary_accounts AS (
    -- Review access and operator gifts never replace provider projections.
    SELECT a.user_id,
        CASE WHEN a.is_review_account THEN a.created_at ELSE gift.granted_at END AS starts_at
    FROM user_account AS a
    LEFT JOIN complimentary_premium_grant AS gift USING (user_id)
    WHERE ((a.is_review_account AND a.role = 'user') OR gift.user_id IS NOT NULL)
      AND NOT a.is_banned
      AND a.deleted_at IS NULL
      AND CASE WHEN a.is_review_account THEN a.created_at ELSE gift.granted_at END <= p_at
      AND (p_user_id IS NULL OR a.user_id = p_user_id)
), subscription_candidates (
    user_id, plan, provider, provider_subscription_id, provider_price_id,
    billing_period, status, cancel_at_period_end,
    current_period_starts_at, current_period_ends_at, canceled_at, access_granted,
    provider_event_created_at, updated_at
) AS (
    -- Internal non-commercial entitlements retain their validity.
    SELECT s.user_id,s.plan,NULL::text,NULL::text,NULL::text,NULL::text,NULL::text,false,
        s.current_period_starts_at,s.current_period_ends_at,NULL::timestamptz,
        COALESCE(s.plan='premium' AND (s.current_period_ends_at IS NULL OR s.current_period_ends_at>p_at),false),
        NULL::timestamptz,s.updated_at
    FROM user_subscription s WHERE p_user_id IS NULL OR s.user_id=p_user_id

    UNION ALL

    -- Store access comes exclusively from server-verified purchase projections.
    SELECT
        s.user_id, 'premium', s.provider, s.original_id, s.product_id,
        s.billing_period, s.status, NOT s.auto_renew,
        s.starts_at, s.expires_at,
        CASE WHEN NOT s.auto_renew THEN s.verified_at END,
        s.starts_at <= p_at AND s.expires_at > p_at
            AND (s.status IN ('active', 'grace_period')
                OR (s.provider = 'google_play' AND s.status = 'canceled')),
        s.verified_at, s.verified_at
    FROM billing_store_subscription AS s
    WHERE s.user_id IS NOT NULL
      AND NOT s.superseded
      AND (p_user_id IS NULL OR s.user_id = p_user_id)

    UNION ALL

    -- Complimentary review access is independent of provider billing history.
    SELECT
        a.user_id,
        'premium' AS plan,
        NULL::text AS provider,
        NULL::text AS provider_subscription_id,
        NULL::text AS provider_price_id,
        NULL::text AS billing_period,
        NULL::text AS status,
        false AS cancel_at_period_end,
        a.starts_at AS current_period_starts_at,
        NULL::timestamptz AS current_period_ends_at,
        NULL::timestamptz AS canceled_at,
        true AS access_granted,
        NULL::timestamptz AS provider_event_created_at,
        a.starts_at AS updated_at
    FROM complimentary_accounts AS a
)
SELECT DISTINCT ON (c.user_id) c.*
FROM subscription_candidates AS c
-- Prefer an actual eligible subscription over complimentary review access.
ORDER BY
    c.user_id,
    c.access_granted DESC,
    (c.status IN ('pending', 'active', 'grace_period',
                  'past_due', 'on_hold', 'paused')) DESC NULLS LAST,
    (c.plan = 'premium') DESC,
    c.current_period_ends_at DESC NULLS FIRST,
    c.updated_at DESC,
    c.provider NULLS FIRST;
$body$;

-- BEGIN account anonymization
CREATE FUNCTION fct_anonymize_user(p_user_id uuid) RETURNS void
    LANGUAGE plpgsql
    AS $$
BEGIN
  INSERT INTO account_tombstone (phone_number_hash, reason, expires_at)
  SELECT phone_number_hash, 'banned_account', now() + INTERVAL '3 years'
  FROM user_account
  WHERE user_id = p_user_id AND is_banned = true
  ON CONFLICT (phone_number_hash) DO UPDATE
    SET expires_at = GREATEST(account_tombstone.expires_at, EXCLUDED.expires_at);

  INSERT INTO data_access_log (accessed_user_id, accessor_role, action, reason)
  VALUES (p_user_id, 'system', 'system_anonymize', 'Account erasure');

  UPDATE match_init
  SET status = 'ended', purge_after = COALESCE(purge_after, now() + INTERVAL '30 days')
  WHERE (user1_id = p_user_id OR user2_id = p_user_id)
    AND status IN ('active', 'awaiting_continuation', 'confirmed');

  UPDATE chat_message SET content = '[Message supprimé]'
  WHERE sender_id = p_user_id;

  DELETE FROM user_profile WHERE user_id = p_user_id;
  DELETE FROM user_preferences WHERE user_id = p_user_id;
  DELETE FROM user_trait WHERE user_id = p_user_id;
  DELETE FROM user_presence WHERE user_id = p_user_id;
  DELETE FROM refresh_tokens WHERE user_id = p_user_id;
  DELETE FROM device_token WHERE user_id = p_user_id;
  DELETE FROM user_notification_preference WHERE user_id = p_user_id;
  DELETE FROM notification WHERE user_id = p_user_id;
  DELETE FROM user_block WHERE blocker_id = p_user_id OR blocked_id = p_user_id;
  DELETE FROM user_subscription WHERE user_id = p_user_id;
  DELETE FROM complimentary_premium_grant WHERE user_id = p_user_id;
  DELETE FROM web_account_session WHERE user_id = p_user_id;
  DELETE FROM web_account_challenge WHERE user_id = p_user_id OR requested_user_id = p_user_id;
  UPDATE billing_store_subscription SET user_id=NULL, reference_encrypted=''::bytea WHERE user_id=p_user_id;
  UPDATE billing_store_account SET user_id=NULL WHERE user_id=p_user_id;
  DELETE FROM continuation_reservation WHERE user_id = p_user_id
    OR match_id IN (SELECT id FROM match_init WHERE user1_id = p_user_id OR user2_id = p_user_id);
  DELETE FROM advertising_reward_intent WHERE user_id = p_user_id;
  DELETE FROM continuation_wallet WHERE user_id = p_user_id;
  DELETE FROM continuation_usage WHERE user_id = p_user_id;
  DELETE FROM match_state WHERE user_id = p_user_id;

  UPDATE user_consent SET
    withdrawn_at = COALESCE(withdrawn_at, now()),
    ip_address = NULL,
    user_agent = NULL
  WHERE user_id = p_user_id;

  UPDATE user_account SET
    phone_number_hash = 'anon_' || encode(gen_random_bytes(16), 'hex'),
    phone_number_encrypted = '',
    is_banned = false,
    discovery_paused = false,
    preferred_language = 'fr',
    banned_at = NULL,
    banned_reason = NULL,
    banned_by = NULL,
    deleted_at = COALESCE(deleted_at, now()),
    anonymized_at = now()
  WHERE user_id = p_user_id;
END;
$$;
-- END account anonymization

CREATE FUNCTION fct_check_user_age() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  IF NEW.birthdate > (CURRENT_DATE - INTERVAL '18 years')::date THEN
    RAISE EXCEPTION 'User must be at least 18 years old';
  END IF;

  RETURN NEW;
END;
$$;

CREATE FUNCTION fct_erase_mobile_sessions() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  DELETE FROM refresh_token_family WHERE user_id = NEW.user_id;
  RETURN NEW;
END;
$$;

CREATE FUNCTION fct_erase_notifications() RETURNS trigger
    LANGUAGE plpgsql
    AS $$
BEGIN
  DELETE FROM notification WHERE user_id = NEW.user_id;
  RETURN NEW;
END;
$$;

CREATE FUNCTION fct_require_live_account() RETURNS trigger
    LANGUAGE plpgsql SECURITY DEFINER
    SET search_path = pg_catalog, public, pg_temp
    AS $$
DECLARE
  account_ids UUID[] := '{}';
  column_name TEXT;
  account_row RECORD;
BEGIN
  FOREACH column_name IN ARRAY TG_ARGV LOOP
    account_ids := array_append(account_ids, (to_jsonb(NEW)->>column_name)::uuid);
  END LOOP;
  FOR account_row IN
    SELECT user_id, deleted_at FROM user_account WHERE user_id = ANY(account_ids)
    ORDER BY user_id FOR SHARE
  LOOP
    IF account_row.deleted_at IS NOT NULL THEN
      RAISE EXCEPTION USING ERRCODE = 'P0E01', MESSAGE = 'account_unavailable';
    END IF;
  END LOOP;
  RETURN NEW;
END;
$$;

CREATE FUNCTION fct_lock_continuation_subscription() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE owner_id uuid;
BEGIN
  owner_id := CASE WHEN TG_OP = 'DELETE' THEN OLD.user_id ELSE NEW.user_id END;
  IF owner_id IS NOT NULL THEN
    PERFORM pg_advisory_xact_lock(hashtextextended(owner_id::text, 86302004));
  END IF;
  IF TG_OP = 'DELETE' THEN RETURN OLD; END IF;
  RETURN NEW;
END;
$$;

-- For confirmed matches expires_at is the inactivity deadline. Only confirmation
-- and a newly stored message renew it; reads, sessions and idempotent replays do not.
CREATE FUNCTION fct_track_match_inactivity() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  IF NEW.status = 'confirmed' THEN
    IF TG_OP = 'INSERT' THEN
      NEW.expires_at := clock_timestamp() + INTERVAL '30 days';
    ELSIF OLD.status <> 'confirmed' THEN
      NEW.expires_at := clock_timestamp() + INTERVAL '30 days';
    ELSIF NEW.last_message_at IS DISTINCT FROM OLD.last_message_at
      AND NEW.last_message_at IS NOT NULL THEN
      NEW.expires_at := NEW.last_message_at + INTERVAL '30 days';
    END IF;
  END IF;
  RETURN NEW;
END;
$$;

CREATE FUNCTION fct_save_data_request_reply() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.response IS NOT NULL AND NEW.response IS DISTINCT FROM OLD.response THEN
        INSERT INTO data_request_message(request_id, author, body)
        VALUES (NEW.id, 'team', NEW.response);
    END IF;
    RETURN NEW;
END;
$$;

-- Lock renewable rows before deletion. Leave busy rows for the next retention pass.
CREATE FUNCTION fct_run_privacy_retention(
  p_now timestamptz, p_limit bigint, p_fresh_seconds integer, p_retention_seconds integer
)
RETURNS bigint[] LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
DECLARE
  cutoff timestamptz := LEAST(p_now, clock_timestamp());
  affected bigint;
  counts bigint[] := ARRAY[]::bigint[];
BEGIN
  IF p_now IS NULL OR p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 1000
    OR p_fresh_seconds IS NULL OR p_retention_seconds IS NULL
    OR p_retention_seconds NOT BETWEEN 1 AND 86400
    OR p_fresh_seconds NOT BETWEEN 1 AND p_retention_seconds THEN
    RAISE EXCEPTION USING ERRCODE = '22023', MESSAGE = 'invalid retention policy';
  END IF;
  -- Shared with the privacy maintenance leader and phone blocklist policy, respectively.
  IF NOT pg_try_advisory_xact_lock(61202608) THEN
    RETURN NULL;
  END IF;
  PERFORM pg_advisory_xact_lock_shared(86302016);

  -- Maintain the legacy freshness flag for a rollback. Discovery uses timestamps.
  WITH stale AS (
    SELECT user_id FROM user_presence
    WHERE is_location_fresh AND updated_at <= cutoff - make_interval(secs => p_fresh_seconds)
    ORDER BY updated_at,user_id LIMIT p_limit FOR UPDATE SKIP LOCKED
  ) UPDATE user_presence SET is_location_fresh = false
    WHERE user_id IN (SELECT user_id FROM stale);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired presences.
  DELETE FROM user_presence WHERE user_id IN (
    SELECT user_id FROM user_presence
    WHERE updated_at <= cutoff - make_interval(secs => p_retention_seconds)
    ORDER BY updated_at,user_id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired swipes.
  DELETE FROM swipe_decision WHERE expires_at <= cutoff AND (actor_id, target_id) IN (
    SELECT actor_id, target_id FROM swipe_decision WHERE expires_at <= cutoff
    ORDER BY expires_at, actor_id, target_id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired OTPs.
  DELETE FROM otp_verification WHERE id IN (
    SELECT id FROM otp_verification WHERE expires_at <= cutoff ORDER BY expires_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired refresh tokens.
  DELETE FROM refresh_tokens WHERE id IN (
    SELECT id FROM refresh_tokens WHERE expires_at <= cutoff
      AND NOT (rotation_result IS NOT NULL AND rotated_at > cutoff - INTERVAL '7 days')
    ORDER BY expires_at,id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired notifications.
  DELETE FROM notification WHERE id IN (
    SELECT id FROM notification WHERE expires_at <= cutoff ORDER BY expires_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired consents.
  DELETE FROM user_consent WHERE id IN (
    SELECT id FROM user_consent
    WHERE withdrawn_at IS NOT NULL AND withdrawn_at <= cutoff - INTERVAL '5 years'
    ORDER BY withdrawn_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired data subject requests.
  DELETE FROM data_subject_request WHERE id IN (
    SELECT id FROM data_subject_request
    WHERE status IN ('completed', 'rejected') AND completed_at IS NOT NULL
      AND completed_at <= cutoff - INTERVAL '5 years'
    ORDER BY completed_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired data access logs.
  DELETE FROM data_access_log WHERE id IN (
    SELECT id FROM data_access_log WHERE accessed_at <= cutoff - INTERVAL '1 year'
    ORDER BY accessed_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired reports.
  DELETE FROM user_report WHERE id IN (
    SELECT id FROM user_report
    WHERE status IN ('reviewed', 'dismissed') AND resolved_at IS NOT NULL
      AND resolved_at <= cutoff - INTERVAL '3 years'
    ORDER BY resolved_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired account tombstones.
  DELETE FROM account_tombstone WHERE expires_at <= cutoff AND phone_number_hash IN (
    SELECT phone_number_hash FROM account_tombstone WHERE expires_at <= cutoff
    ORDER BY expires_at LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired account deletion tokens.
  DELETE FROM account_deletion_token WHERE id IN (
    SELECT id FROM account_deletion_token WHERE expires_at <= cutoff
    ORDER BY expires_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired admin webauthn challenges.
  DELETE FROM admin_webauthn_challenge WHERE id IN (
    SELECT id FROM (
      (SELECT id, expires_at FROM admin_webauthn_challenge
       WHERE consumed_at IS NOT NULL ORDER BY expires_at, id LIMIT p_limit)
      UNION ALL
      (SELECT id, expires_at FROM admin_webauthn_challenge
       WHERE consumed_at IS NULL AND expires_at <= cutoff
       ORDER BY expires_at, id LIMIT p_limit)
    ) AS candidates ORDER BY expires_at, id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired admin webauthn bootstraps.
  DELETE FROM admin_webauthn_bootstrap WHERE id IN (
    SELECT id FROM (
      (SELECT id, expires_at FROM admin_webauthn_bootstrap
       WHERE consumed_at IS NOT NULL ORDER BY expires_at, id LIMIT p_limit)
      UNION ALL
      (SELECT id, expires_at FROM admin_webauthn_bootstrap
       WHERE consumed_at IS NULL AND expires_at <= cutoff
       ORDER BY expires_at, id LIMIT p_limit)
    ) AS candidates ORDER BY expires_at, id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired admin sessions.
  DELETE FROM admin_session WHERE id IN (
    SELECT id FROM (
      (SELECT id, absolute_expires_at AS cleanup_at FROM admin_session
       WHERE absolute_expires_at <= cutoff ORDER BY absolute_expires_at, id LIMIT p_limit)
      UNION ALL
      (SELECT id, revoked_at AS cleanup_at FROM admin_session
       WHERE revoked_at <= cutoff - INTERVAL '24 hours' AND absolute_expires_at > cutoff
       ORDER BY revoked_at, id LIMIT p_limit)
    ) AS candidates ORDER BY cleanup_at, id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired admin auth events.
  DELETE FROM admin_auth_event WHERE id IN (
    SELECT id FROM admin_auth_event WHERE created_at <= cutoff - INTERVAL '1 year'
    ORDER BY created_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired outbox operator actions.
  DELETE FROM outbox_operator_action WHERE id IN (
    SELECT id FROM outbox_operator_action WHERE created_at <= cutoff - INTERVAL '1 year'
    ORDER BY created_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired mobile sessions.
  DELETE FROM refresh_token_family WHERE id IN (
    SELECT family.id FROM refresh_token_family AS family
    WHERE family.expires_at <= cutoff
      AND NOT EXISTS (SELECT 1 FROM refresh_tokens WHERE family_id = family.id)
    ORDER BY family.expires_at, family.id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired reward intents.
  DELETE FROM advertising_reward_intent WHERE id IN (SELECT id FROM advertising_reward_intent WHERE created_at <= cutoff - INTERVAL '90 days' ORDER BY created_at,id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired continuation reservations.
  DELETE FROM continuation_reservation WHERE (match_id,user_id) IN (SELECT r.match_id,r.user_id FROM continuation_reservation r JOIN match_init m ON m.id=r.match_id WHERE m.status<>'awaiting_continuation' OR m.expires_at<=cutoff ORDER BY m.expires_at,r.match_id,r.user_id LIMIT p_limit FOR UPDATE OF m SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired continuation usage.
  DELETE FROM continuation_usage WHERE (user_id,week_start) IN (SELECT u.user_id,u.week_start FROM continuation_usage u WHERE u.week_start < (cutoff AT TIME ZONE 'UTC')::date - 90 AND NOT EXISTS(SELECT 1 FROM continuation_reservation r WHERE r.user_id=u.user_id AND r.week_start=u.week_start) ORDER BY u.week_start,u.user_id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired sms attempts.
  DELETE FROM sms_send_attempt WHERE delivery_id IN (
    SELECT delivery_id FROM sms_send_attempt WHERE reserved_at <= cutoff - interval '25 hours'
    ORDER BY reserved_at LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired web challenges.
  DELETE FROM web_account_challenge WHERE id IN (SELECT id FROM web_account_challenge WHERE expires_at <= cutoff ORDER BY expires_at,id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired web sessions.
  DELETE FROM web_account_session WHERE token_hash IN (SELECT token_hash FROM web_account_session WHERE expires_at <= cutoff ORDER BY expires_at,token_hash LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired store notifications.
  DELETE FROM billing_store_notification WHERE id IN (SELECT id FROM billing_store_notification WHERE processed_at <= cutoff - interval '7 days' OR received_at <= cutoff - interval '90 days' ORDER BY received_at,id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired store subscriptions.
  DELETE FROM billing_store_subscription
  WHERE expires_at <= cutoff - interval '400 days' AND next_check_at <= cutoff
    AND id IN (
      SELECT id FROM billing_store_subscription
      WHERE expires_at <= cutoff - interval '400 days' AND next_check_at <= cutoff
      ORDER BY expires_at,id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired store accounts.
  DELETE FROM billing_store_account WHERE id IN (SELECT a.id FROM billing_store_account a WHERE a.user_id IS NULL AND a.created_at <= cutoff - interval '400 days' AND NOT EXISTS(SELECT 1 FROM billing_store_subscription s WHERE s.account_id=a.id) ORDER BY a.created_at,a.id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired mobile OTP requests.
  DELETE FROM mobile_otp_request WHERE id IN (
    SELECT id FROM mobile_otp_request WHERE expires_at <= cutoff AND resend_at <= cutoff
    ORDER BY expires_at,id LIMIT p_limit);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired refresh recoveries.
  UPDATE refresh_tokens SET rotation_result=NULL WHERE id IN (
    SELECT id FROM refresh_tokens WHERE rotation_result IS NOT NULL
      AND rotated_at <= cutoff - INTERVAL '7 days'
    ORDER BY rotated_at,id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired phone observations.
  DELETE FROM phone_blocklist_observation WHERE (entry_id,source) IN (
    SELECT entry_id,source FROM phone_blocklist_observation WHERE last_seen_at<=cutoff-INTERVAL '180 days'
    ORDER BY last_seen_at,entry_id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired phone policies.
  DELETE FROM phone_blocklist_entry WHERE id IN (
    SELECT e.id FROM phone_blocklist_entry e WHERE e.updated_at<=cutoff-INTERVAL '180 days'
      AND (e.decision_until IS NULL OR e.decision_until<=cutoff)
      AND NOT EXISTS(SELECT 1 FROM phone_blocklist_observation o WHERE o.entry_id=e.id)
    ORDER BY e.created_at,e.id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired support cases.
  DELETE FROM support_case WHERE id IN (
    SELECT id FROM support_case WHERE expires_at <= cutoff ORDER BY expires_at,id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired erasure receipts.
  DELETE FROM erasure_receipt WHERE user_id IN (
    SELECT user_id FROM erasure_receipt WHERE expires_at <= cutoff ORDER BY expires_at,user_id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  -- Expired assisted exports.
  DELETE FROM assisted_data_export WHERE request_id IN (
    SELECT request_id FROM assisted_data_export WHERE expires_at <= cutoff ORDER BY expires_at,request_id LIMIT p_limit FOR UPDATE SKIP LOCKED);
  GET DIAGNOSTICS affected = ROW_COUNT;
  counts := array_append(counts, affected);

  RETURN counts;
END;
$$;
REVOKE EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint, integer, integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint, integer, integer)
  TO histae_app, histae_maintenance;

-- Retain the previous worker entry point and policy for a binary rollback.
CREATE FUNCTION fct_run_privacy_retention(p_now timestamptz, p_limit bigint)
RETURNS bigint[] LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT public.fct_run_privacy_retention(p_now, p_limit, 3600, 86400)
$$;
REVOKE EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint) TO histae_maintenance;

-- Narrow row locks preserve synchronization without granting UPDATE on accounts.
CREATE FUNCTION fct_lock_live_account(p_user_id uuid, p_allow_banned boolean)
RETURNS SETOF uuid LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT user_id FROM user_account
  WHERE user_id = p_user_id AND deleted_at IS NULL AND (p_allow_banned OR NOT is_banned)
  FOR SHARE
$$;
REVOKE EXECUTE ON FUNCTION fct_lock_live_account(uuid, boolean) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_lock_live_account(uuid, boolean) TO histae_outbox, histae_maintenance;

CREATE FUNCTION fct_lock_billing_store_account(p_user_id uuid)
RETURNS SETOF uuid LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT id FROM billing_store_account WHERE user_id = p_user_id FOR SHARE
$$;
REVOKE EXECUTE ON FUNCTION fct_lock_billing_store_account(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_lock_billing_store_account(uuid) TO histae_outbox;

CREATE FUNCTION fct_lock_sms_send_control()
RETURNS boolean LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT suspended FROM sms_send_control WHERE singleton FOR UPDATE
$$;
REVOKE EXECUTE ON FUNCTION fct_lock_sms_send_control() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_lock_sms_send_control() TO histae_outbox;

CREATE FUNCTION fct_data_request_has_reply(p_request_id uuid)
RETURNS boolean LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT EXISTS (
    SELECT 1 FROM data_subject_request WHERE id = p_request_id AND nullif(btrim(response), '') IS NOT NULL
  )
$$;
REVOKE EXECUTE ON FUNCTION fct_data_request_has_reply(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_data_request_has_reply(uuid) TO histae_outbox, histae_maintenance;

CREATE FUNCTION fct_assisted_export_is_available(p_request_id uuid, p_grant_id uuid)
RETURNS boolean LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT EXISTS (
    SELECT 1 FROM assisted_data_export AS grant_record
    JOIN data_subject_request AS request ON request.id = grant_record.request_id
    WHERE grant_record.id = p_grant_id AND request.id = p_request_id
      AND grant_record.expires_at > clock_timestamp()
      AND request.type IN ('access', 'portability')
      AND request.status IN ('in_progress', 'completed')
  )
$$;
REVOKE EXECUTE ON FUNCTION fct_assisted_export_is_available(uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_assisted_export_is_available(uuid, uuid) TO histae_outbox, histae_maintenance;

CREATE FUNCTION fct_support_case_update_is_current(p_case_id uuid, p_user_id uuid, p_updated_at timestamptz)
RETURNS boolean LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT EXISTS (
    SELECT 1 FROM support_case
    WHERE id = p_case_id AND user_id = p_user_id AND updated_at = p_updated_at
      AND expires_at > clock_timestamp() AND status IN ('in_progress', 'closed')
  )
$$;
REVOKE EXECUTE ON FUNCTION fct_support_case_update_is_current(uuid, uuid, timestamptz) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_support_case_update_is_current(uuid, uuid, timestamptz) TO histae_outbox, histae_maintenance;

CREATE FUNCTION fct_pending_web_otp(p_challenge_id uuid)
RETURNS TABLE (encrypted_phone bytea, phone_hash text, language text)
LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT a.phone_number_encrypted, c.phone_hash, c.language
  FROM web_account_challenge c
  JOIN user_account a ON a.user_id = c.user_id
  WHERE c.id = p_challenge_id AND NOT c.consumed AND c.attempts < 5 AND c.expires_at > clock_timestamp()
    AND a.phone_number_hash = c.phone_hash
    AND a.deleted_at IS NULL AND NOT a.is_banned AND NOT a.is_review_account
    AND EXISTS (
      SELECT 1 FROM outbox_event e WHERE e.event_type = 'identity.web_otp.send'
        AND e.aggregate_id = c.id AND e.status IN ('pending', 'processing')
    )
$$;
REVOKE EXECUTE ON FUNCTION fct_pending_web_otp(uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_pending_web_otp(uuid) TO histae_outbox;

CREATE FUNCTION fct_complete_claimed_erasure(p_event_id uuid, p_worker_id uuid, p_request_id uuid)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
DECLARE
  target_user_id uuid;
BEGIN
  PERFORM 1 FROM outbox_event
    WHERE id = p_event_id AND aggregate_id = p_request_id AND event_type = 'account.erase'
      AND status = 'processing' AND locked_by = p_worker_id FOR UPDATE;
  IF NOT FOUND THEN
    RETURN false;
  END IF;
  SELECT user_id INTO target_user_id FROM account_erasure
    WHERE request_id = p_request_id AND step = 'postgres' FOR UPDATE;
  IF NOT FOUND THEN
    RETURN false;
  END IF;

  PERFORM id FROM match_init WHERE user1_id = target_user_id OR user2_id = target_user_id
    ORDER BY id FOR UPDATE;
  PERFORM 1 FROM user_account WHERE user_id = target_user_id AND deleted_at IS NOT NULL FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'account erasure requires a deleted account';
  END IF;
  PERFORM 1 FROM data_subject_request
    WHERE id = p_request_id AND user_id = target_user_id AND status = 'in_progress' AND type = 'erasure'
    FOR UPDATE;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'account erasure request is unavailable';
  END IF;
  IF EXISTS (SELECT 1 FROM user_photo WHERE user_id = target_user_id)
    OR EXISTS (SELECT 1 FROM swipe_decision WHERE actor_id = target_user_id OR target_id = target_user_id) THEN
    RAISE EXCEPTION 'account erasure has pending cleanup';
  END IF;

  DELETE FROM photo_upload_request WHERE user_id = target_user_id;
  DELETE FROM admin_session WHERE user_id = target_user_id;
  DELETE FROM admin_webauthn_challenge WHERE user_id = target_user_id;
  DELETE FROM admin_webauthn_bootstrap WHERE user_id = target_user_id;
  DELETE FROM admin_webauthn_credential WHERE user_id = target_user_id;
  DELETE FROM support_case WHERE user_id = target_user_id;
  PERFORM fct_anonymize_user(target_user_id);

  UPDATE data_subject_request SET status = 'completed', completed_at = clock_timestamp()
    WHERE id = p_request_id;
  UPDATE account_erasure SET step = 'completed', updated_at = clock_timestamp(), completed_at = clock_timestamp()
    WHERE request_id = p_request_id;
  RETURN true;
END;
$$;
REVOKE EXECUTE ON FUNCTION fct_complete_claimed_erasure(uuid, uuid, uuid) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_complete_claimed_erasure(uuid, uuid, uuid) TO histae_outbox;


CREATE FUNCTION fct_purge_expired_match_messages(p_now timestamptz, p_limit bigint)
RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
DECLARE deleted bigint;
BEGIN
  IF p_now IS NULL OR p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 5000 THEN
    RAISE EXCEPTION USING ERRCODE = '22023', MESSAGE = 'invalid match cleanup batch';
  END IF;
  WITH candidates AS MATERIALIZED (
           SELECT message.id FROM match_init AS match_record
           JOIN chat_message AS message ON message.match_id = match_record.id
           WHERE match_record.status IN ('expired', 'ended')
             AND match_record.purge_after <= LEAST(p_now, statement_timestamp())
           ORDER BY match_record.purge_after, match_record.id,
                    message.created_at, message.id
           LIMIT p_limit FOR UPDATE OF message SKIP LOCKED
         )
         DELETE FROM chat_message AS message USING candidates
         WHERE message.id = candidates.id;
  GET DIAGNOSTICS deleted = ROW_COUNT;
  RETURN deleted;
END;
$$;
REVOKE EXECUTE ON FUNCTION fct_purge_expired_match_messages(timestamptz, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_purge_expired_match_messages(timestamptz, bigint) TO histae_maintenance;


CREATE FUNCTION fct_purge_expired_match_notifications(p_now timestamptz, p_limit bigint)
RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
DECLARE deleted bigint;
BEGIN
  IF p_now IS NULL OR p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 5000 THEN
    RAISE EXCEPTION USING ERRCODE = '22023', MESSAGE = 'invalid match cleanup batch';
  END IF;
  WITH candidates AS MATERIALIZED (
           SELECT notification.id FROM match_init AS match_record
           JOIN notification
             ON notification.user_id IN (match_record.user1_id, match_record.user2_id)
            AND notification.payload->>'match_id' = match_record.id::text
           WHERE match_record.status IN ('expired', 'ended')
             AND match_record.purge_after <= LEAST(p_now, statement_timestamp())
           ORDER BY match_record.purge_after, match_record.id,
                    notification.created_at, notification.id
           LIMIT p_limit FOR UPDATE OF notification SKIP LOCKED
         )
         DELETE FROM notification USING candidates
         WHERE notification.id = candidates.id;
  GET DIAGNOSTICS deleted = ROW_COUNT;
  RETURN deleted;
END;
$$;
REVOKE EXECUTE ON FUNCTION fct_purge_expired_match_notifications(timestamptz, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_purge_expired_match_notifications(timestamptz, bigint) TO histae_maintenance;

-- Never consume a scheduling slot for a disabled provider or for a job
-- awaiting processing or an operator decision. A concurrent enqueue must
-- also win over a change to next_check_at.
CREATE FUNCTION public.fct_schedule_store_reconciliation(apple_enabled boolean, google_enabled boolean)
RETURNS bigint LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  WITH due AS MATERIALIZED (
    SELECT s.id FROM billing_store_subscription s
    WHERE s.user_id IS NOT NULL AND NOT s.superseded AND s.next_check_at <= clock_timestamp()
      AND ((apple_enabled AND s.provider = 'app_store') OR (google_enabled AND s.provider = 'google_play'))
      AND (s.expires_at > clock_timestamp() - INTERVAL '60 days' OR NOT s.acknowledged)
      AND NOT EXISTS (
        SELECT FROM outbox_event e WHERE e.event_type = 'billing.store.reconcile'
          AND e.aggregate_id = s.id AND e.status <> 'completed'
      )
    ORDER BY s.next_check_at, s.id LIMIT 100 FOR UPDATE OF s SKIP LOCKED
  ), queued AS (
    INSERT INTO outbox_event (id, event_type, aggregate_id, payload)
    SELECT uuidv7(), 'billing.store.reconcile', id, '{}'::jsonb FROM due
    ON CONFLICT (event_type, aggregate_id) DO UPDATE
      SET status = 'pending', attempts = 0, available_at = clock_timestamp(),
          processed_at = NULL, last_error_code = NULL
      WHERE outbox_event.status = 'completed'
    RETURNING aggregate_id
  ), rescheduled AS (
    UPDATE billing_store_subscription s SET next_check_at = clock_timestamp() + INTERVAL '6 hours'
    FROM queued WHERE s.id = queued.aggregate_id RETURNING s.id
  )
  SELECT count(*) FROM rescheduled
$$;
REVOKE EXECUTE ON FUNCTION public.fct_schedule_store_reconciliation(boolean, boolean)
    FROM PUBLIC, histae_app, histae_outbox, histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_schedule_store_reconciliation(boolean, boolean) TO histae_maintenance;

CREATE FUNCTION fct_require_worker_outbox_event_type() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  IF (current_user = 'histae_maintenance' AND new.event_type <> 'notification.push')
    OR (current_user = 'histae_outbox' AND new.event_type NOT IN ('photo.delete', 'billing.store.acknowledge')) THEN
    RAISE insufficient_privilege USING MESSAGE = 'outbox event type is reserved for another workload';
  END IF;
  RETURN new;
END;
$$;

CREATE FUNCTION fct_require_worker_notification_type() RETURNS trigger
LANGUAGE plpgsql
AS $$
BEGIN
  IF current_user = 'histae_maintenance' AND new.type NOT IN ('match_expiring', 'first_period_ending') THEN
    RAISE insufficient_privilege USING MESSAGE = 'notification type is reserved for another workload';
  END IF;
  RETURN new;
END;
$$;

-- A recipient-only invalidation remains safe even when the worker is late.
-- The outbox id is also the stable SSE id on every retry.
CREATE FUNCTION fct_invalidate_conversations() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  recipients uuid[];
  detail jsonb := '{}'::jsonb;
  occurred_at timestamptz := clock_timestamp();
BEGIN
  IF TG_TABLE_NAME='match_init' THEN
    recipients := ARRAY[NEW.user1_id,NEW.user2_id];
    IF NEW.status='ended' AND NOT EXISTS (
      SELECT FROM public.user_block WHERE (blocker_id,blocked_id) IN
        ((NEW.user1_id,NEW.user2_id),(NEW.user2_id,NEW.user1_id))
    ) THEN
      detail := jsonb_build_object('match_id',NEW.id,'status','ended');
    END IF;
  ELSIF TG_TABLE_NAME='match_state' THEN
    detail := jsonb_build_object('match_id',NEW.match_id,'photos_revealed',false);
    SELECT ARRAY[user1_id,user2_id] INTO recipients FROM public.match_init WHERE id=NEW.match_id;
  ELSIF TG_TABLE_NAME='user_block' THEN
    IF TG_OP='DELETE' THEN
      recipients := ARRAY[OLD.blocker_id,OLD.blocked_id];
    ELSIF EXISTS (SELECT FROM public.match_init WHERE
          user1_id=least(NEW.blocker_id,NEW.blocked_id) AND user2_id=greatest(NEW.blocker_id,NEW.blocked_id)
          AND status IN ('active','awaiting_continuation','confirmed')) THEN
      -- The same transaction closes this match and emits the invalidation.
      RETURN NULL;
    ELSE
      recipients := ARRAY[NEW.blocker_id,NEW.blocked_id];
    END IF;
  ELSE
    SELECT array_agg(CASE WHEN user1_id=NEW.user_id THEN user2_id ELSE user1_id END)
      INTO recipients FROM public.match_init
      WHERE (user1_id=NEW.user_id OR user2_id=NEW.user_id)
        AND status IN ('active','awaiting_continuation','confirmed');
    recipients := array_append(recipients, NEW.user_id);
  END IF;
  INSERT INTO public.outbox_event(id,event_type,aggregate_id,payload)
    SELECT uuidv7(),'realtime.invalidate',uuidv7(),jsonb_build_object('user_id',recipient,'occurred_at',occurred_at) || detail
    FROM unnest(recipients) recipient;
  RETURN NULL;
END
$$;
REVOKE ALL ON FUNCTION fct_invalidate_conversations() FROM PUBLIC, histae_app;

CREATE FUNCTION public.fct_mark_realtime_loss() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
  -- Malformed envelopes must not prevent a poisoned job reaching dead letter.
  IF pg_input_is_valid(NEW.payload->>'user_id','uuid') THEN
    INSERT INTO public.realtime_loss(user_id,revision)
      SELECT user_id, uuidv7() FROM public.user_account
      WHERE user_id=(NEW.payload->>'user_id')::uuid AND deleted_at IS NULL
      ON CONFLICT (user_id) DO UPDATE SET revision=excluded.revision;
  END IF;
  RETURN NULL;
END
$$;
REVOKE ALL ON FUNCTION public.fct_mark_realtime_loss() FROM PUBLIC, histae_app;

-- Invalidate the owner's cache once per transaction even when replacing a
-- purchase also supersedes its predecessor. No receipt or status in the event.
CREATE FUNCTION public.fct_invalidate_subscription() RETURNS trigger
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE recipient uuid;
BEGIN
  IF TG_OP='UPDATE' THEN
    IF TG_TABLE_NAME='billing_store_subscription' THEN
      IF (OLD.user_id,OLD.status,OLD.product_id,OLD.base_plan_id,OLD.billing_period,
          OLD.starts_at,OLD.expires_at,OLD.auto_renew,OLD.superseded)
         IS NOT DISTINCT FROM
         (NEW.user_id,NEW.status,NEW.product_id,NEW.base_plan_id,NEW.billing_period,
          NEW.starts_at,NEW.expires_at,NEW.auto_renew,NEW.superseded) THEN
        RETURN NULL;
      END IF;
    ELSIF TG_TABLE_NAME='user_subscription' THEN
      IF (OLD.user_id,OLD.plan,OLD.current_period_starts_at,OLD.current_period_ends_at)
        IS NOT DISTINCT FROM
         (NEW.user_id,NEW.plan,NEW.current_period_starts_at,NEW.current_period_ends_at) THEN
        RETURN NULL;
      END IF;
    ELSIF OLD.user_id=NEW.user_id THEN
      RETURN NULL;
    END IF;
  END IF;
  recipient := CASE WHEN TG_OP='DELETE' THEN OLD.user_id ELSE NEW.user_id END;
  IF recipient IS NOT NULL AND EXISTS (
      SELECT FROM public.user_account WHERE user_id=recipient AND deleted_at IS NULL
  ) THEN
    INSERT INTO public.outbox_event(id,event_type,aggregate_id,payload)
      VALUES (uuidv7(),'realtime.invalidate',
        public.uuid_generate_v5(recipient,'subscription:' || pg_current_xact_id()::text),
        jsonb_build_object('user_id',recipient,'occurred_at',clock_timestamp(),'subscription',true))
      ON CONFLICT (event_type,aggregate_id) DO NOTHING;
  END IF;
  RETURN NULL;
END
$$;
REVOKE ALL ON FUNCTION public.fct_invalidate_subscription() FROM PUBLIC, histae_app;

CREATE FUNCTION public.fct_keep_sex_lock() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    IF TG_OP = 'UPDATE' THEN
        NEW.sex_locked := OLD.sex_locked OR NEW.sex_locked;
    END IF;
    NEW.sex_locked := NEW.sex_locked OR NEW.sex IS NOT NULL;
    IF TG_OP = 'UPDATE' THEN
        IF (OLD.firstname, OLD.birthdate, OLD.sex, OLD.sex_locked) IS DISTINCT FROM
           (NEW.firstname, NEW.birthdate, NEW.sex, NEW.sex_locked) THEN
            NEW.identity_revision := gen_random_uuid();
        ELSE
            NEW.identity_revision := OLD.identity_revision;
        END IF;
    END IF;
    RETURN NEW;
END;
$$;
REVOKE ALL ON FUNCTION public.fct_keep_sex_lock() FROM PUBLIC;

-- Administration et catalogue juridique

-- Check the exact identity again at the transaction boundary. NULL recent_ms
-- denotes ordinary authenticated access, never a recent-auth operation.
CREATE FUNCTION public.fct_admin_guard(actor uuid, session_key uuid, credential_key uuid,
  expected_role text, recent_ms bigint) RETURNS text
LANGUAGE plpgsql SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE
  s public.admin_session%ROWTYPE;
  checked_at timestamptz;
BEGIN
  PERFORM FROM public.user_account WHERE user_id=actor AND role=expected_role
    AND role IN ('admin','superadmin') AND NOT is_banned AND deleted_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'forbidden'; END IF;
  PERFORM FROM public.admin_webauthn_credential
    WHERE id=credential_key AND user_id=actor AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'session_invalid'; END IF;
  SELECT * INTO s FROM public.admin_session
    WHERE id=session_key AND user_id=actor AND credential_id=credential_key AND revoked_at IS NULL FOR SHARE;
  checked_at:=clock_timestamp();
  IF s.id IS NULL OR least(s.idle_expires_at,s.absolute_expires_at)<=checked_at
      OR s.authenticated_at>checked_at THEN RETURN 'session_invalid'; END IF;
  IF recent_ms IS NOT NULL AND (recent_ms<=0 OR
      extract(epoch FROM checked_at-s.authenticated_at)*1000>recent_ms) THEN RETURN 'reauthenticate'; END IF;
  RETURN 'ok';
END
$$;

-- Writers read the effective version in the next READ COMMITTED statement.
CREATE FUNCTION public.fct_lock_publications() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
  LOCK TABLE public.legal_publication IN SHARE MODE;
END
$$;

CREATE FUNCTION public.fct_legal_version(kind text) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT document_version FROM public.legal_publication WHERE consent_type=kind
$$;
CREATE FUNCTION public.fct_published_onboarding_current(actor uuid) RETURNS boolean
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT (SELECT count(*)=2 FROM public.legal_publication p JOIN public.user_consent c
    USING (consent_type,document_version)
    WHERE c.user_id=actor AND c.granted AND c.withdrawn_at IS NULL
      AND p.consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement'))
    OR EXISTS (SELECT FROM public.user_account WHERE user_id=actor AND role <> 'user')
$$;
CREATE FUNCTION public.fct_confirm_publication(kind text, edition text, confirmed boolean)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
  LOCK TABLE public.legal_publication IN SHARE MODE;
  RETURN confirmed IS NOT NULL AND EXISTS (SELECT FROM public.legal_publication
    WHERE consent_type=kind AND document_version=edition AND (confirmed OR NOT require_explicit));
END
$$;

REVOKE ALL ON FUNCTION public.fct_confirm_publication(text,text,boolean) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.fct_confirm_publication(text,text,boolean) TO histae_app;

CREATE FUNCTION public.fct_protect_translation() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION 'immutable legal translation';
END;
$$;
REVOKE ALL ON FUNCTION public.fct_protect_translation() FROM PUBLIC;

CREATE FUNCTION public.fct_publish_legal_document(
  actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
  kind text, expected text, edition text, dated date, review text
) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  session_row public.admin_session%ROWTYPE;
  current_edition text;
  checked_at timestamptz;
BEGIN
  IF kind IS NULL OR kind NOT IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                                  'sensitive_data_consent','location_consent')
     OR edition IS NULL OR edition COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
     OR (expected IS NOT NULL AND expected COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$')
     OR expected = edition OR review IS NULL OR char_length(review) NOT BETWEEN 1 AND 128
     OR review <> btrim(review) OR review ~ '[[:cntrl:]]'
     OR (dated IS NOT NULL AND dated NOT BETWEEN DATE '0001-01-01' AND DATE '9999-12-31') THEN
    RETURN 'invalid';
  END IF;

  PERFORM 1 FROM public.user_account
    WHERE user_id=actor AND role='superadmin' AND NOT is_banned AND deleted_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'forbidden'; END IF;
  PERFORM 1 FROM public.admin_webauthn_credential
    WHERE id=credential_key AND user_id=actor AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'session_invalid'; END IF;
  SELECT * INTO session_row FROM public.admin_session
    WHERE id=session_key AND user_id=actor AND credential_id=credential_key AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'session_invalid'; END IF;

  -- Conflicts with the 005 reader lock and other publishers, even for an
  -- empty table. Check expiration after all potentially blocking locks.
  LOCK TABLE public.legal_publication IN SHARE ROW EXCLUSIVE MODE;
  SELECT document_version INTO current_edition
    FROM public.legal_publication WHERE consent_type=kind;
  checked_at := clock_timestamp();
  IF LEAST(session_row.idle_expires_at,session_row.absolute_expires_at) <= checked_at THEN
    RETURN 'session_invalid';
  END IF;
  IF recent_ms IS NULL OR recent_ms <= 0 OR session_row.authenticated_at > checked_at
     OR extract(epoch FROM checked_at - session_row.authenticated_at)*1000 > recent_ms THEN
    RETURN 'reauthenticate';
  END IF;
  IF current_edition IS DISTINCT FROM expected THEN RETURN 'conflict'; END IF;
  IF EXISTS (SELECT FROM public.legal_publication_history
             WHERE consent_type=kind AND edition IN (previous_version,document_version))
     OR (current_edition IS NULL AND EXISTS (SELECT FROM public.user_consent
             WHERE consent_type=kind AND document_version=edition)) THEN
    RETURN 'reused';
  END IF;
  IF (SELECT count(*) FROM public.legal_translation t
      WHERE t.consent_type=kind AND t.document_version=edition) <> 4 THEN
    RETURN 'unknown_edition';
  END IF;
  IF current_edition IS NULL THEN
    INSERT INTO public.legal_publication_history(consent_type,document_version)
      SELECT DISTINCT kind,c.document_version FROM public.user_consent c WHERE c.consent_type=kind
      ON CONFLICT DO NOTHING;
  END IF;
  INSERT INTO public.legal_publication_history
    (consent_type, previous_version, document_version, document_date, published_by, published_at, review_reference)
    VALUES (kind, expected, edition, dated, actor, checked_at, review);
  INSERT INTO public.legal_publication (consent_type, document_version, document_date, review_reference)
    VALUES (kind, edition, dated, review)
    ON CONFLICT (consent_type) DO UPDATE SET
      document_version=excluded.document_version, document_date=excluded.document_date, review_reference=excluded.review_reference;
  RETURN 'published';
END
$$;

REVOKE ALL ON FUNCTION public.fct_legal_version(text),
  public.fct_lock_publications(), public.fct_published_onboarding_current(uuid),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,date,text)
  FROM PUBLIC, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_legal_version(text),
  public.fct_lock_publications(), public.fct_published_onboarding_current(uuid),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,date,text)
  TO histae_app;

CREATE FUNCTION public.fct_update_legal_review_reference(
  actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
  kind text, expected_version text, expected_reference text, new_reference text
) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  session_row public.admin_session%ROWTYPE;
  current_doc public.legal_publication%ROWTYPE;
  checked_at timestamptz;
BEGIN
  IF expected_version IS NULL OR new_reference IS NULL
     OR char_length(new_reference) NOT BETWEEN 1 AND 128
     OR new_reference ~ '^[[:space:]]|[[:space:]]$|[[:cntrl:]]' THEN
    RETURN 'invalid';
  END IF;

  PERFORM 1 FROM public.user_account
    WHERE user_id=actor AND role='superadmin' AND NOT is_banned AND deleted_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'forbidden'; END IF;
  PERFORM 1 FROM public.admin_webauthn_credential
    WHERE id=credential_key AND user_id=actor AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'session_invalid'; END IF;
  SELECT * INTO session_row FROM public.admin_session
    WHERE id=session_key AND user_id=actor AND credential_id=credential_key AND revoked_at IS NULL FOR SHARE;
  IF NOT FOUND THEN RETURN 'session_invalid'; END IF;

  -- Take the writer lock before the row lock, in the same order as publication.
  LOCK TABLE public.legal_publication IN ROW EXCLUSIVE MODE;
  SELECT * INTO current_doc FROM public.legal_publication WHERE consent_type=kind FOR UPDATE;
  checked_at := clock_timestamp();
  IF LEAST(session_row.idle_expires_at,session_row.absolute_expires_at) <= checked_at THEN
    RETURN 'session_invalid';
  END IF;
  IF recent_ms IS NULL OR recent_ms <= 0 OR session_row.authenticated_at > checked_at
     OR extract(epoch FROM checked_at - session_row.authenticated_at)*1000 > recent_ms THEN
    RETURN 'reauthenticate';
  END IF;
  IF current_doc.document_version IS DISTINCT FROM expected_version THEN RETURN 'conflict'; END IF;
  IF current_doc.review_reference IS DISTINCT FROM expected_reference THEN RETURN 'reference_conflict'; END IF;
  IF current_doc.review_reference = new_reference THEN RETURN 'invalid'; END IF;

  UPDATE public.legal_publication SET review_reference=new_reference WHERE consent_type=kind;
  INSERT INTO public.legal_review_reference_history
    (consent_type,document_version,previous_reference,review_reference,changed_by)
    VALUES (kind,current_doc.document_version,current_doc.review_reference,new_reference,actor);
  RETURN 'updated';
END
$$;
REVOKE ALL ON FUNCTION public.fct_update_legal_review_reference(uuid,uuid,uuid,bigint,text,text,text,text)
  FROM PUBLIC, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_update_legal_review_reference(uuid,uuid,uuid,bigint,text,text,text,text)
  TO histae_app;

CREATE FUNCTION public.fct_change_legal_mode(actor uuid, session_key uuid, credential_key uuid,
  recent_ms bigint, kind text, expected_version text, expected_mode boolean, new_mode boolean,
  justification text, confirm_disable boolean) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE
  doc public.legal_publication%ROWTYPE;
  auth text;
BEGIN
  IF recent_ms IS NULL OR new_mode IS NULL OR expected_mode IS NULL OR expected_mode=new_mode
    OR justification IS NULL OR char_length(btrim(justification)) NOT BETWEEN 3 AND 1000
    OR confirm_disable IS DISTINCT FROM (NOT new_mode) THEN RETURN 'invalid'; END IF;
  auth:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
  IF auth<>'ok' THEN RETURN auth; END IF;
  LOCK TABLE public.legal_publication IN ROW EXCLUSIVE MODE;
  SELECT * INTO doc FROM public.legal_publication WHERE consent_type=kind FOR UPDATE;
  auth:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
  IF auth<>'ok' THEN RETURN auth; END IF;
  IF doc.document_version IS NULL OR doc.document_version IS DISTINCT FROM expected_version THEN RETURN 'conflict'; END IF;
  IF doc.require_explicit<>expected_mode THEN RETURN 'mode_conflict'; END IF;
  UPDATE public.legal_publication SET require_explicit=new_mode WHERE consent_type=kind;
  INSERT INTO public.legal_mode_history(consent_type,document_version,previous_mode,require_explicit,reason,changed_by)
    VALUES(kind,expected_version,expected_mode,new_mode,btrim(justification),actor);
  RETURN 'updated';
END
$$;

-- Never grant application accounts a direct history read. Only actual
-- publications have a timestamp. Composite keys break ties without rewriting
-- the immutable history or inventing publication dates for imported editions.
CREATE FUNCTION public.fct_legal_history(actor uuid, session_key uuid, credential_key uuid,
  corrections boolean, after_key text, page_size integer)
RETURNS TABLE(entry jsonb, sort_key text)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
  IF page_size IS NULL OR page_size NOT BETWEEN 1 AND 101 OR
    public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL)<>'ok'
    THEN RAISE EXCEPTION 'Administrative authorization required' USING ERRCODE='42501'; END IF;
  IF corrections THEN
    RETURN QUERY SELECT to_jsonb(h),h.id::text FROM public.legal_review_reference_history h
      WHERE after_key IS NULL OR h.id<after_key::uuid ORDER BY h.id DESC LIMIT page_size;
  ELSE
    RETURN QUERY SELECT to_jsonb(h),k.marker FROM public.legal_publication_history h
      CROSS JOIN LATERAL (SELECT to_char(h.published_at AT TIME ZONE 'UTC','YYYYMMDDHH24MISSUS')||':'||
        h.consent_type||':'||h.document_version AS marker) k
      WHERE h.published_at IS NOT NULL AND (after_key IS NULL OR k.marker COLLATE "C"<after_key)
      ORDER BY k.marker COLLATE "C" DESC LIMIT page_size;
  END IF;
END
$$;
REVOKE ALL ON FUNCTION public.fct_admin_guard(uuid,uuid,uuid,text,bigint),
  public.fct_change_legal_mode(uuid,uuid,uuid,bigint,text,text,boolean,boolean,text,boolean),
  public.fct_legal_history(uuid,uuid,uuid,boolean,text,integer)
  FROM PUBLIC,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_admin_guard(uuid,uuid,uuid,text,bigint),
  public.fct_change_legal_mode(uuid,uuid,uuid,bigint,text,text,boolean,boolean,text,boolean),
  public.fct_legal_history(uuid,uuid,uuid,boolean,text,integer) TO histae_app;

CREATE FUNCTION public.fct_read_legal_editor(actor uuid, session_key uuid, credential_key uuid, doc text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
 IF public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL)<>'ok' THEN RETURN NULL; END IF;
 RETURN (SELECT jsonb_build_object(
   'slug',c.slug,'consent_type',c.consent_type,'active_version',c.active_version,
   'content_version',c.content_version,'translations',e.translations,
   'draft',to_jsonb(d),
   'history',(SELECT jsonb_agg(jsonb_build_object('version',h.version,
     'published_at',h.published_at,'published_by',h.published_by,
     'document_date',h.document_date) ORDER BY h.published_at DESC NULLS LAST)
     FROM public.legal_edition h WHERE h.slug=c.slug))
   FROM public.legal_current c JOIN public.legal_edition e ON e.slug=c.slug AND e.version=c.content_version
   LEFT JOIN public.legal_draft d ON d.slug=c.slug WHERE c.slug=doc);
END
$$;

CREATE FUNCTION public.fct_edit_legal_content(actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
 doc text, expected text, draft_revision uuid, action text, body jsonb, review text, dated date)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE
 auth_result text;
 current_row public.legal_current%ROWTYPE;
 draft public.legal_draft%ROWTYPE;
 edition text;
 outcome text;
BEGIN
 IF recent_ms IS NULL OR recent_ms<=0 OR action IS NULL OR action NOT IN ('save','review','publish','discard') THEN RETURN 'invalid'; END IF;
 auth_result:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
 IF auth_result<>'ok' THEN RETURN auth_result; END IF;
 PERFORM FROM public.legal_document WHERE slug=doc FOR UPDATE;
 IF NOT FOUND THEN RETURN 'invalid'; END IF;
 -- Serialize with the existing catalogue publication path, including first publication.
 LOCK TABLE public.legal_publication IN SHARE ROW EXCLUSIVE MODE;
 SELECT * INTO current_row FROM public.legal_current WHERE slug=doc;
 SELECT * INTO draft FROM public.legal_draft WHERE slug=doc;
 auth_result:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
 IF auth_result<>'ok' THEN RETURN auth_result; END IF;
 IF current_row.active_version IS DISTINCT FROM expected OR draft.revision IS DISTINCT FROM draft_revision
   OR (action<>'discard' AND draft.revision IS NOT NULL AND draft.base_version IS DISTINCT FROM expected)
 THEN RETURN 'conflict'; END IF;
 IF action='discard' THEN
   DELETE FROM public.legal_draft WHERE slug=doc;
   RETURN 'updated';
 END IF;
 IF action IN ('save','review') THEN
   IF body IS NULL OR NOT public.legal_content_valid(body,action='review') THEN RETURN 'invalid'; END IF;
   INSERT INTO public.legal_draft(slug,base_version,translations,in_review,edited_by)
     VALUES(doc,expected,body,action='review',actor)
   ON CONFLICT (slug) DO UPDATE SET translations=excluded.translations,in_review=excluded.in_review,
     revision=gen_random_uuid(),edited_at=clock_timestamp(),edited_by=actor;
   RETURN 'updated';
 END IF;
 IF draft.revision IS NULL OR NOT draft.in_review OR body IS NOT NULL OR review IS NULL
   OR review<>btrim(review) OR review ~ '[[:cntrl:]]' OR char_length(review) NOT BETWEEN 1 AND 128
   OR (dated IS NOT NULL AND dated NOT BETWEEN DATE '0001-01-01' AND DATE '9999-12-31')
 THEN RETURN 'invalid'; END IF;
 edition:=public.legal_content_version(doc,draft.translations);
 IF EXISTS(SELECT FROM public.legal_edition WHERE slug=doc AND version=edition) THEN RETURN 'reused'; END IF;
 -- A failed catalogue operation must roll back both the texts and the allow-list.
 BEGIN
   INSERT INTO public.legal_edition VALUES(doc,edition,draft.translations,actor,clock_timestamp(),review,dated);
   IF current_row.consent_type IS NULL THEN
     UPDATE public.legal_document SET policy_version=edition WHERE slug=doc;
   ELSE
     INSERT INTO public.legal_translation
       SELECT current_row.consent_type,edition,lang,
         'https://www.histae.com/'||lang||'/legal/'||doc||'/'||edition||'/',
         encode(sha256(convert_to(content,'UTF8')),'hex')
       FROM jsonb_each_text(draft.translations) AS t(lang,content);
     outcome:=public.fct_publish_legal_document(actor,session_key,credential_key,recent_ms,
        current_row.consent_type,expected,edition,dated,review);
     IF outcome<>'published' THEN RAISE EXCEPTION USING ERRCODE='HL001'; END IF;
   END IF;
   DELETE FROM public.legal_draft WHERE slug=doc;
 EXCEPTION WHEN SQLSTATE 'HL001' THEN RETURN outcome;
 END;
 RETURN 'published';
END
$$;
REVOKE ALL ON FUNCTION public.fct_read_legal_editor(uuid,uuid,uuid,text),
 public.fct_edit_legal_content(uuid,uuid,uuid,bigint,text,text,uuid,text,jsonb,text,date)
 FROM PUBLIC,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_read_legal_editor(uuid,uuid,uuid,text),
 public.fct_edit_legal_content(uuid,uuid,uuid,bigint,text,text,uuid,text,jsonb,text,date) TO histae_app;

-- Administrative metadata only. Never return the body of a private draft.
CREATE FUNCTION public.fct_legal_overview(actor uuid, session_key uuid, credential_key uuid)
RETURNS TABLE(item jsonb, kind text, active text, dated date, review text, explicit_mode boolean)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
  IF public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL) IS DISTINCT FROM 'ok'
    THEN RAISE EXCEPTION 'Administrative authorization required' USING ERRCODE='42501'; END IF;
  RETURN QUERY
  SELECT jsonb_build_object(
    'slug',c.slug,'consent_type',c.consent_type,'active_version',c.active_version,
    'content_version',c.content_version,
    'document_date',CASE WHEN c.consent_type IS NULL THEN e.document_date ELSE p.document_date END,
    'published_at',CASE WHEN c.consent_type IS NULL THEN e.published_at ELSE h.published_at END,
    'verified',coalesce(c.active_version=e.version AND
      e.version=public.legal_content_version(c.slug,e.translations) AND
      (c.consent_type IS NULL OR e.version=ANY(a.versions)),false),
    'draft_status',CASE WHEN d.revision IS NULL THEN 'none'
      WHEN d.base_version IS DISTINCT FROM c.active_version THEN 'stale'
      WHEN d.in_review THEN 'review' ELSE 'saved' END,
    'publishable_versions',ARRAY(
      SELECT v FROM unnest(a.versions) AS x(v)
      WHERE v IS DISTINCT FROM c.active_version AND NOT EXISTS (
        SELECT FROM public.legal_publication_history old
        WHERE old.consent_type=c.consent_type AND v IN (old.previous_version,old.document_version))
      AND (c.active_version IS NOT NULL OR NOT EXISTS (
        SELECT FROM public.user_consent u WHERE u.consent_type=c.consent_type AND u.document_version=v))
      ORDER BY v)),
    p.consent_type,p.document_version,p.document_date,p.review_reference,p.require_explicit
  FROM public.legal_current c
  LEFT JOIN public.legal_edition e ON e.slug=c.slug AND e.version=c.content_version
  LEFT JOIN public.legal_publication p ON p.consent_type=c.consent_type
  LEFT JOIN public.legal_publication_history h
    ON h.consent_type=c.consent_type AND h.document_version=c.active_version
  LEFT JOIN public.legal_draft d ON d.slug=c.slug
  CROSS JOIN LATERAL (
    SELECT ARRAY(
      SELECT t.document_version FROM public.legal_translation t
      JOIN public.legal_edition b ON b.slug=c.slug AND b.version=t.document_version
      WHERE t.consent_type=c.consent_type AND
        (t.document_version=c.active_version OR b.published_at IS NULL)
      GROUP BY t.document_version
      HAVING count(*)=4 AND bool_and(t.document_sha256=
        encode(sha256(convert_to(b.translations->>t.document_language,'UTF8')),'hex'))
    ) AS versions
  ) a ORDER BY c.slug;
END
$$;

-- Apply the document scope before pagination. Imported editions have no inferred date or author.
CREATE FUNCTION public.fct_legal_document_history(actor uuid, session_key uuid, credential_key uuid,
  doc text, section text, after_key text, page_size integer)
RETURNS TABLE(entry jsonb, sort_key text)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE kind text;
BEGIN
  IF page_size IS NULL OR page_size NOT BETWEEN 1 AND 101 OR
    public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL) IS DISTINCT FROM 'ok'
    THEN RAISE EXCEPTION 'Administrative authorization required' USING ERRCODE='42501'; END IF;
  SELECT consent_type INTO STRICT kind FROM public.legal_document WHERE slug=doc;
  IF section='references' THEN
    RETURN QUERY SELECT to_jsonb(h),h.id::text FROM public.legal_review_reference_history h
      WHERE h.consent_type=kind AND (after_key IS NULL OR h.id<after_key::uuid)
      ORDER BY h.id DESC LIMIT page_size;
  ELSIF section='modes' THEN
    RETURN QUERY SELECT to_jsonb(h),h.id::text FROM public.legal_mode_history h
      WHERE h.consent_type=kind AND (after_key IS NULL OR h.id<after_key::uuid)
      ORDER BY h.id DESC LIMIT page_size;
  ELSIF section='publications' THEN
    RETURN QUERY SELECT to_jsonb(h),k.marker FROM public.legal_publication_history h
      CROSS JOIN LATERAL (SELECT to_char(h.published_at AT TIME ZONE 'UTC','YYYYMMDDHH24MISSUS')||':'||
        h.document_version AS marker) k
      WHERE h.consent_type=kind AND h.published_at IS NOT NULL
        AND (after_key IS NULL OR k.marker COLLATE "C"<after_key)
      ORDER BY k.marker COLLATE "C" DESC LIMIT page_size;
  ELSIF section='editions' THEN
    RETURN QUERY SELECT jsonb_build_object('slug',e.slug,'document_version',e.version,
      'published_at',coalesce(h.published_at,e.published_at),'published_by',coalesce(h.published_by,e.published_by),
      'review_reference',coalesce(h.review_reference,e.review_reference),
      'document_date',coalesce(h.document_date,e.document_date)),k.marker
      FROM public.legal_edition e LEFT JOIN public.legal_publication_history h
        ON h.consent_type=kind AND h.document_version=e.version
      CROSS JOIN LATERAL (SELECT coalesce(to_char(coalesce(h.published_at,e.published_at)
        AT TIME ZONE 'UTC','YYYYMMDDHH24MISSUS'),'00000000000000000000')||':'||e.version AS marker) k
      WHERE e.slug=doc AND (after_key IS NULL OR k.marker COLLATE "C"<after_key)
      ORDER BY k.marker COLLATE "C" DESC LIMIT page_size;
  ELSE
    RAISE EXCEPTION 'Invalid history section' USING ERRCODE='22023';
  END IF;
END
$$;
REVOKE ALL ON FUNCTION public.fct_legal_overview(uuid,uuid,uuid),
  public.fct_legal_document_history(uuid,uuid,uuid,text,text,text,integer)
  FROM PUBLIC,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_legal_overview(uuid,uuid,uuid),
  public.fct_legal_document_history(uuid,uuid,uuid,text,text,text,integer) TO histae_app;
