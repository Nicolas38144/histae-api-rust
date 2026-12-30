-- Count partial failures separately from completed items. Keep the existing
-- status vocabulary for clients of the administration API.
ALTER TABLE public.maintenance_job_status
    ADD COLUMN failed_count bigint NOT NULL DEFAULT 0 CHECK (failed_count >= 0);
GRANT SELECT (status, finished_at), UPDATE (failed_count)
    ON public.maintenance_job_status TO histae_outbox, histae_maintenance;

-- Never consume a scheduling slot for a disabled provider or for a job
-- awaiting processing or an operator decision. A concurrent enqueue must
-- also win over a change to next_check_at.
DROP FUNCTION public.fct_schedule_store_reconciliation();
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
