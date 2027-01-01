-- Installer après les tables et les fonctions de 003.

CREATE TRIGGER trg_keep_match_pair BEFORE UPDATE OF user1_id, user2_id ON match_init
FOR EACH ROW WHEN (OLD.user1_id IS DISTINCT FROM NEW.user1_id OR OLD.user2_id IS DISTINCT FROM NEW.user2_id)
EXECUTE FUNCTION fct_keep_match_pair();

CREATE TRIGGER trg_live_message BEFORE INSERT OR UPDATE OF match_id, sender_id ON chat_message
FOR EACH ROW EXECUTE FUNCTION fct_require_live_match();

-- @end-017

CREATE TRIGGER trg_enforce_user_age BEFORE INSERT OR UPDATE ON user_profile FOR EACH ROW EXECUTE FUNCTION fct_check_user_age();

CREATE TRIGGER trg_erase_mobile_sessions AFTER UPDATE OF deleted_at ON user_account FOR EACH ROW WHEN ((new.deleted_at IS NOT NULL)) EXECUTE FUNCTION fct_erase_mobile_sessions();

CREATE TRIGGER trg_erase_notifications AFTER UPDATE OF deleted_at ON user_account FOR EACH ROW WHEN ((new.deleted_at IS NOT NULL)) EXECUTE FUNCTION fct_erase_notifications();

CREATE TRIGGER trg_live_answer BEFORE INSERT OR UPDATE ON user_profile_answer FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');


CREATE TRIGGER trg_live_block BEFORE INSERT ON user_block FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('blocker_id', 'blocked_id');


CREATE TRIGGER trg_live_consent BEFORE INSERT ON user_consent FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_device BEFORE INSERT OR UPDATE ON device_token FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_dsr BEFORE INSERT ON data_subject_request FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_match BEFORE INSERT ON match_init FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user1_id', 'user2_id');

CREATE TRIGGER trg_live_match_state BEFORE INSERT OR UPDATE ON match_state FOR EACH ROW EXECUTE FUNCTION fct_require_live_match();

CREATE TRIGGER trg_live_moderation BEFORE INSERT OR UPDATE ON content_moderation_case FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_notification BEFORE INSERT ON notification FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_photo BEFORE INSERT OR UPDATE ON user_photo FOR EACH ROW WHEN ((new.status <> 'deleting'::text)) EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_photo_request BEFORE INSERT ON photo_upload_request FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_preferences BEFORE INSERT OR UPDATE ON user_preferences FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_presence BEFORE INSERT OR UPDATE OF user_id, latitude, longitude, updated_at ON user_presence FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_presence_freshness BEFORE UPDATE OF is_location_fresh ON user_presence FOR EACH ROW WHEN (new.is_location_fresh) EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_profile BEFORE INSERT OR UPDATE ON user_profile FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_report BEFORE INSERT ON user_report FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('reporter_id');

CREATE TRIGGER trg_live_subscription BEFORE INSERT OR UPDATE ON user_subscription FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_trait BEFORE INSERT OR UPDATE ON user_trait FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_swipe BEFORE INSERT OR UPDATE ON swipe_decision FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('actor_id', 'target_id');

-- Continuation et inactivité

CREATE TRIGGER trg_live_continuation_wallet BEFORE INSERT OR UPDATE ON continuation_wallet FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_live_continuation_reservation BEFORE INSERT OR UPDATE ON continuation_reservation FOR EACH ROW EXECUTE FUNCTION fct_require_live_match();

CREATE TRIGGER trg_live_advertising_reward BEFORE INSERT OR UPDATE ON advertising_reward_intent FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_continuation_subscription BEFORE INSERT OR UPDATE OR DELETE ON user_subscription FOR EACH ROW EXECUTE FUNCTION fct_lock_continuation_subscription();

CREATE TRIGGER trg_continuation_store_subscription BEFORE INSERT OR UPDATE OR DELETE ON billing_store_subscription FOR EACH ROW EXECUTE FUNCTION fct_lock_continuation_subscription();

CREATE TRIGGER trg_continuation_complimentary_premium BEFORE INSERT OR UPDATE OR DELETE ON complimentary_premium_grant FOR EACH ROW EXECUTE FUNCTION fct_lock_continuation_subscription();

CREATE TRIGGER trg_live_complimentary_premium BEFORE INSERT OR UPDATE OF user_id,granted_at ON complimentary_premium_grant FOR EACH ROW EXECUTE FUNCTION fct_require_live_account('user_id');

CREATE TRIGGER trg_match_inactivity BEFORE INSERT OR UPDATE OF status, last_message_at
      ON match_init FOR EACH ROW EXECUTE FUNCTION fct_track_match_inactivity();

CREATE TRIGGER trg_save_data_request_reply AFTER UPDATE OF response ON data_subject_request
FOR EACH ROW EXECUTE FUNCTION fct_save_data_request_reply();

CREATE TRIGGER trg_worker_outbox_event_type BEFORE INSERT ON outbox_event
FOR EACH ROW EXECUTE FUNCTION fct_require_worker_outbox_event_type();

CREATE TRIGGER trg_worker_notification_type BEFORE INSERT ON notification
FOR EACH ROW EXECUTE FUNCTION fct_require_worker_notification_type();

-- Invalidation des conversations et des abonnements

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

CREATE TRIGGER mark_realtime_loss AFTER UPDATE OF status ON public.outbox_event
FOR EACH ROW WHEN (NEW.event_type='realtime.invalidate' AND NEW.status='dead_letter'
                   AND OLD.status IS DISTINCT FROM NEW.status)
EXECUTE FUNCTION public.fct_mark_realtime_loss();

CREATE TRIGGER invalidate_store_subscription AFTER INSERT OR UPDATE OF
  user_id,status,product_id,base_plan_id,billing_period,starts_at,expires_at,auto_renew,superseded
  OR DELETE ON public.billing_store_subscription
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();
CREATE TRIGGER invalidate_internal_subscription AFTER INSERT OR UPDATE OR DELETE ON public.user_subscription
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();
CREATE TRIGGER invalidate_complimentary_subscription AFTER INSERT OR UPDATE OF user_id OR DELETE ON public.complimentary_premium_grant
FOR EACH ROW EXECUTE FUNCTION public.fct_invalidate_subscription();

-- Identité et immutabilité des éditions

CREATE TRIGGER trg_keep_sex_lock BEFORE INSERT OR UPDATE OF firstname, birthdate, sex, sex_locked, identity_revision
ON public.user_profile FOR EACH ROW EXECUTE FUNCTION public.fct_keep_sex_lock();

CREATE TRIGGER trg_immutable_translation BEFORE UPDATE OR DELETE OR TRUNCATE
ON public.legal_translation FOR EACH STATEMENT EXECUTE FUNCTION public.fct_protect_translation();

CREATE TRIGGER trg_immutable_content BEFORE UPDATE OR DELETE OR TRUNCATE
ON public.legal_edition FOR EACH STATEMENT EXECUTE FUNCTION public.fct_protect_translation();
