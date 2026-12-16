-- Only the migration owner publishes editions. The table lock also serializes
-- a legacy acceptance against the first publication (no row to lock yet).
ALTER TABLE public.legal_publication ADD COLUMN require_explicit boolean NOT NULL DEFAULT false;
CREATE OR REPLACE FUNCTION public.fct_confirm_publication(kind text, edition text, confirmed boolean)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE publication public.legal_publication%ROWTYPE;
BEGIN
  IF kind IS NULL OR kind NOT IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                                   'sensitive_data_consent','location_consent')
     OR confirmed IS NULL OR edition IS NULL OR btrim(edition) = '' THEN
    RETURN false;
  END IF;
  LOCK TABLE public.legal_publication IN SHARE MODE;
  SELECT * INTO publication FROM public.legal_publication WHERE consent_type=kind;
  IF NOT FOUND THEN
    RETURN NOT confirmed;
  END IF;
  RETURN publication.document_version=edition AND (confirmed OR NOT publication.require_explicit);
END
$$;
REVOKE ALL ON FUNCTION public.fct_confirm_publication(text,text,boolean) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.fct_confirm_publication(text,text,boolean) TO histae_app;

-- One opaque change token per affected account, independent of DLQ retention.
-- It is only compared for equality, never ordered or used for event replay.
CREATE TABLE public.realtime_loss (
  user_id uuid PRIMARY KEY REFERENCES public.user_account(user_id) ON DELETE CASCADE,
  revision uuid NOT NULL
);
REVOKE ALL ON public.realtime_loss FROM PUBLIC, histae_app, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT SELECT ON public.realtime_loss TO histae_app;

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
CREATE TRIGGER mark_realtime_loss AFTER UPDATE OF status ON public.outbox_event
FOR EACH ROW WHEN (NEW.event_type='realtime.invalidate' AND NEW.status='dead_letter'
                   AND OLD.status IS DISTINCT FROM NEW.status)
EXECUTE FUNCTION public.fct_mark_realtime_loss();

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
CREATE TRIGGER invalidate_store_subscription AFTER INSERT OR UPDATE OF
  user_id,status,product_id,base_plan_id,billing_period,starts_at,expires_at,auto_renew,superseded
  OR DELETE ON public.billing_store_subscription
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();
CREATE TRIGGER invalidate_internal_subscription AFTER INSERT OR UPDATE OR DELETE ON public.user_subscription
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();
CREATE TRIGGER invalidate_complimentary_subscription AFTER INSERT OR UPDATE OF user_id OR DELETE ON public.complimentary_premium_grant
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();
