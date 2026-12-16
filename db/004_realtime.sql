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
CREATE TRIGGER invalidate_match AFTER UPDATE OF status ON match_init
FOR EACH ROW WHEN (OLD.status IS DISTINCT FROM NEW.status AND NEW.status IN ('ended','expired'))
EXECUTE FUNCTION fct_invalidate_conversations();
CREATE TRIGGER invalidate_reveal AFTER UPDATE OF revealed ON match_state
FOR EACH ROW WHEN (OLD.revealed AND NOT NEW.revealed) EXECUTE FUNCTION fct_invalidate_conversations();
CREATE TRIGGER invalidate_account AFTER UPDATE OF is_banned,deleted_at ON user_account
FOR EACH ROW WHEN (OLD.is_banned IS DISTINCT FROM NEW.is_banned OR OLD.deleted_at IS DISTINCT FROM NEW.deleted_at)
EXECUTE FUNCTION fct_invalidate_conversations();
CREATE TRIGGER invalidate_block AFTER INSERT OR DELETE ON user_block
FOR EACH ROW EXECUTE FUNCTION fct_invalidate_conversations();
CREATE TRIGGER invalidate_withdrawal AFTER INSERT ON user_consent
FOR EACH ROW WHEN (NOT NEW.granted) EXECUTE FUNCTION fct_invalidate_conversations();
