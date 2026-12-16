CREATE OR REPLACE FUNCTION fct_run_privacy_retention(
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
  DELETE FROM swipe_decision WHERE (actor_id, target_id) IN (
    SELECT actor_id, target_id FROM swipe_decision WHERE expires_at <= cutoff
    ORDER BY expires_at, actor_id, target_id LIMIT p_limit);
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
  DELETE FROM account_tombstone WHERE phone_number_hash IN (
    SELECT phone_number_hash FROM account_tombstone WHERE expires_at <= cutoff
    ORDER BY expires_at LIMIT p_limit);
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
  DELETE FROM billing_store_subscription WHERE id IN (SELECT id FROM billing_store_subscription WHERE expires_at <= cutoff - interval '400 days' AND next_check_at <= cutoff ORDER BY expires_at,id LIMIT p_limit);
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
CREATE OR REPLACE FUNCTION fct_run_privacy_retention(p_now timestamptz, p_limit bigint)
RETURNS bigint[] LANGUAGE sql SECURITY DEFINER
SET search_path = pg_catalog, public, pg_temp
AS $$
  SELECT public.fct_run_privacy_retention(p_now, p_limit, 3600, 86400)
$$;
REVOKE EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_run_privacy_retention(timestamptz, bigint) TO histae_maintenance;
