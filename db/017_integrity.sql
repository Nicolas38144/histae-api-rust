-- Upgrade either 016 ledger in one transaction. Reject inconsistent data
-- without modifying messages, ownership, subscription history or locations.
-- The migrator installs the shared function and trigger sections of 003/002.
ALTER TABLE public.match_init
    ADD CONSTRAINT chk_match_initiator CHECK (continuation_initiator_id IN (user1_id, user2_id));

-- No concurrent writes between checking old memberships and installing the guards.
LOCK TABLE public.match_state, public.continuation_reservation, public.chat_message
    IN SHARE ROW EXCLUSIVE MODE;
DO $$
BEGIN
    IF EXISTS (
        SELECT FROM (
            SELECT match_id, user_id FROM public.match_state
            UNION ALL SELECT match_id, user_id FROM public.continuation_reservation
            UNION ALL SELECT match_id, sender_id FROM public.chat_message
        ) AS child
        JOIN public.match_init m ON m.id = child.match_id
        WHERE child.user_id NOT IN (m.user1_id, m.user2_id)
    ) THEN
        RAISE EXCEPTION USING ERRCODE = '23514', MESSAGE = 'match_participant_required';
    END IF;
END;
$$;
DROP TRIGGER trg_live_message ON public.chat_message;

ALTER TABLE public.user_photo ADD CONSTRAINT uq_photo_owner UNIQUE (user_id, id);
-- The new unique key covers the exact same columns in the same order.
DROP INDEX IF EXISTS public.idx_user_photo_user_id;
ALTER TABLE public.user_profile_answer ADD CONSTRAINT uq_answer_owner UNIQUE (user_id, id);
ALTER TABLE public.photo_upload_request
    DROP CONSTRAINT photo_upload_request_photo_id_fkey,
    ADD CONSTRAINT fk_upload_photo_owner FOREIGN KEY (user_id, photo_id)
        REFERENCES public.user_photo(user_id, id) ON DELETE SET NULL (photo_id);
ALTER TABLE public.content_moderation_case
    DROP CONSTRAINT content_moderation_case_photo_id_fkey,
    DROP CONSTRAINT content_moderation_case_profile_answer_id_fkey,
    ADD CONSTRAINT chk_moderation_bio_owner CHECK (bio_user_id IS NULL OR bio_user_id = user_id),
    ADD CONSTRAINT fk_moderation_photo_owner FOREIGN KEY (user_id, photo_id)
        REFERENCES public.user_photo(user_id, id) ON DELETE CASCADE,
    ADD CONSTRAINT fk_moderation_answer_owner FOREIGN KEY (user_id, profile_answer_id)
        REFERENCES public.user_profile_answer(user_id, id) ON DELETE CASCADE;

ALTER TABLE public.billing_store_account ADD CONSTRAINT uq_store_account_owner UNIQUE (id, user_id);
ALTER TABLE public.billing_store_subscription
    ADD CONSTRAINT fk_subscription_owner FOREIGN KEY (account_id, user_id)
        REFERENCES public.billing_store_account(id, user_id);

ALTER TABLE public.user_presence
    ADD CONSTRAINT chk_presence_pair CHECK ((latitude IS NULL) = (longitude IS NULL)),
    ADD CONSTRAINT chk_presence_latitude CHECK (latitude BETWEEN -90 AND 90),
    ADD CONSTRAINT chk_presence_longitude CHECK (longitude BETWEEN -180 AND 180),
    ADD CONSTRAINT chk_presence_fresh CHECK (NOT is_location_fresh OR latitude IS NOT NULL);
