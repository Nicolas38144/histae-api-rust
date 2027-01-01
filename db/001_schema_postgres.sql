-- PostgreSQL 18, schéma 016. Installation par db-migrate sur une base vide.
-- Les contraintes du catalogue utilisent les fonctions de validation de 003.

CREATE EXTENSION IF NOT EXISTS "pgcrypto";
CREATE EXTENSION IF NOT EXISTS "uuid-ossp";
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE EXTENSION IF NOT EXISTS postgis WITH SCHEMA public;

-- Tables, contraintes et index (parents avant leurs dépendants).
-- Les auto-références restent dans CREATE TABLE ; aucune clé étrangère n’est différée.

-- Comptes et authentification mobile

CREATE TABLE user_account (
    user_id uuid DEFAULT uuid_generate_v4() NOT NULL,
    role text DEFAULT 'user'::text NOT NULL,
    phone_number_hash text NOT NULL,
    phone_number_encrypted bytea NOT NULL,
    is_banned boolean DEFAULT false NOT NULL,
    is_review_account boolean NOT NULL DEFAULT false,
    discovery_paused boolean DEFAULT false NOT NULL,
    preferred_language text DEFAULT 'fr' NOT NULL CHECK (preferred_language IN ('fr','en','es','it')),
    banned_at timestamp with time zone,
    banned_reason text,
    banned_by uuid,
    deleted_at timestamp with time zone,
    anonymized_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    admin_login_not_before timestamptz,
    CONSTRAINT user_account_role_check CHECK ((role = ANY (ARRAY['user'::text, 'admin'::text, 'superadmin'::text]))),
    CONSTRAINT user_account_review_role_check CHECK (NOT is_review_account OR role='user'),
    CONSTRAINT user_account_phone_number_hash_key UNIQUE (phone_number_hash),
    CONSTRAINT user_account_pkey PRIMARY KEY (user_id),
    CONSTRAINT user_account_banned_by_fkey FOREIGN KEY (banned_by) REFERENCES user_account(user_id) ON DELETE SET NULL
);

CREATE INDEX idx_user_account_active_created ON user_account USING btree (created_at DESC, user_id DESC) WHERE (deleted_at IS NULL);

CREATE UNIQUE INDEX uq_user_account_single_superadmin ON user_account USING btree (role) WHERE (role = 'superadmin'::text);

-- PostgreSQL is the canonical store for immutable discovery decisions.
CREATE TABLE swipe_decision (
    actor_id uuid NOT NULL,
    target_id uuid NOT NULL,
    decision text NOT NULL,
    swiped_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone DEFAULT (now() + '30 days'::interval) NOT NULL,
    CONSTRAINT swipe_decision_pkey PRIMARY KEY (actor_id, target_id),
    CONSTRAINT swipe_decision_actor_id_fkey FOREIGN KEY (actor_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT swipe_decision_target_id_fkey FOREIGN KEY (target_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT swipe_decision_distinct_users_check CHECK (actor_id <> target_id),
    CONSTRAINT swipe_decision_decision_check CHECK (decision = ANY (ARRAY['like'::text, 'pass'::text])),
    CONSTRAINT swipe_decision_retention_30_days_check CHECK (expires_at = swiped_at + '30 days'::interval)
);

COMMENT ON TABLE swipe_decision IS 'Canonical immutable likes and passes retained for 30 days.';

CREATE INDEX idx_swipe_decision_target_actor ON swipe_decision USING btree (target_id, actor_id);
CREATE INDEX idx_swipe_decision_actor_swiped_target ON swipe_decision USING btree (actor_id, swiped_at, target_id) INCLUDE (decision, expires_at);
CREATE INDEX idx_swipe_decision_expires ON swipe_decision USING btree (expires_at, actor_id, target_id);

CREATE TABLE account_tombstone (
    phone_number_hash text NOT NULL,
    reason text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    CONSTRAINT account_tombstone_reason_check CHECK ((reason = 'banned_account'::text)),
    CONSTRAINT account_tombstone_pkey PRIMARY KEY (phone_number_hash)
);

CREATE INDEX idx_account_tombstone_expiry ON account_tombstone USING btree (expires_at, phone_number_hash);

-- BEGIN sms safety
CREATE TABLE IF NOT EXISTS sms_send_control (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    suspended boolean NOT NULL DEFAULT false,
    version bigint NOT NULL DEFAULT 0 CHECK (version >= 0),
    updated_at timestamptz
);

-- No OTP/user FK: expiring a code or deleting an account must not reset the budget.
CREATE TABLE IF NOT EXISTS sms_send_attempt (
    delivery_id uuid PRIMARY KEY,
    phone_hash text NOT NULL,
    reserved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX IF NOT EXISTS idx_sms_attempt_phone_time ON sms_send_attempt(phone_hash, reserved_at);
CREATE INDEX IF NOT EXISTS idx_sms_attempt_time ON sms_send_attempt(reserved_at, delivery_id);
COMMENT ON TABLE sms_send_attempt IS 'Provider attempts reserved before dispatch. HMAC phone keys only; retained for at most 25 hours plus maintenance lag.';
-- END sms safety

-- BEGIN mobile otp queue
CREATE TABLE IF NOT EXISTS mobile_otp_request (
    id uuid PRIMARY KEY,
    phone_hash text NOT NULL CHECK (phone_hash ~ '^[a-f0-9]{64}$'),
    encrypted_phone bytea,
    registration boolean NOT NULL,
    challenge_id uuid,
    language text NOT NULL CHECK (language IN ('fr','en','es','it')),
    created_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    resend_at timestamptz NOT NULL,
    CHECK (expires_at > created_at AND resend_at > created_at),
    CHECK (encrypted_phone IS NULL OR octet_length(encrypted_phone) >= 40)
);
CREATE INDEX IF NOT EXISTS idx_mobile_otp_phone_time ON mobile_otp_request(phone_hash, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_mobile_otp_expiry ON mobile_otp_request(expires_at, id);
COMMENT ON TABLE mobile_otp_request IS 'Short-lived mobile OTP intents for transactional outbox dispatch. Phone encrypted with purpose and request binding, erased after processing or expiry. No OTP plaintext.';
-- END mobile otp queue

CREATE TABLE otp_verification (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    phone_number_hash text NOT NULL,
    otp_hash text NOT NULL,
    language text DEFAULT 'fr' NOT NULL CHECK (language IN ('fr','en','es','it')),
    expires_at timestamp with time zone NOT NULL,
    used boolean DEFAULT false NOT NULL,
    channel text NOT NULL DEFAULT 'mobile' CHECK (channel IN ('mobile', 'mobile_challenge', 'web')),
    verification_attempts smallint NOT NULL DEFAULT 0 CHECK (verification_attempts BETWEEN 0 AND 5),
    idempotency_key uuid DEFAULT uuid_generate_v4() NOT NULL,
    delivery_status text DEFAULT 'pending'::text NOT NULL,
    provider text DEFAULT 'sweego'::text NOT NULL,
    provider_transaction_id text,
    provider_message_id text,
    delivery_error_code text,
    sent_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    attempt_number bigint GENERATED ALWAYS AS IDENTITY NOT NULL,
    settlement_deadline timestamp with time zone DEFAULT (clock_timestamp() + '00:00:35'::interval) NOT NULL,
    provider_sent_at timestamp with time zone,
    failed_at timestamp with time zone,
    last_webhook_at timestamp with time zone,
    CONSTRAINT chk_otp_delivery_status CHECK ((delivery_status = ANY (ARRAY['pending'::text, 'accepted'::text, 'sent'::text, 'failed'::text, 'unknown'::text]))),
    CONSTRAINT otp_verification_pkey PRIMARY KEY (id)
);

COMMENT ON COLUMN otp_verification.sent_at IS 'First acceptance/enqueue confirmation observed locally; not proof of handset delivery.';

COMMENT ON COLUMN otp_verification.provider_sent_at IS 'Local receipt time of authenticated sms_sent; Sweego does not document this as handset delivery.';

CREATE INDEX idx_otp_expires ON otp_verification USING btree (expires_at, id);

CREATE UNIQUE INDEX idx_otp_channel_idempotency ON otp_verification (channel, idempotency_key);

CREATE UNIQUE INDEX idx_otp_one_usable_legacy_phone ON otp_verification (phone_number_hash)
    WHERE channel = 'mobile' AND delivery_status IN ('accepted', 'sent') AND NOT used;

CREATE INDEX idx_otp_phone ON otp_verification USING btree (phone_number_hash);

CREATE INDEX idx_otp_phone_attempt ON otp_verification USING btree (phone_number_hash, attempt_number DESC);

CREATE TABLE refresh_token_family (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    created_at timestamp with time zone NOT NULL,
    last_refreshed_at timestamp with time zone NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone,
    revocation_reason text,
    review_cycle_hash text CHECK (review_cycle_hash ~ '^[0-9a-f]{64}$'),
    CONSTRAINT chk_refresh_family_revocation CHECK ((((revoked_at IS NULL) AND (revocation_reason IS NULL)) OR ((revoked_at IS NOT NULL) AND (revocation_reason IS NOT NULL) AND (revocation_reason = ANY (ARRAY['replay'::text, 'logout'::text, 'logout_all'::text, 'user_revoked'::text, 'banned'::text, 'review_closed'::text]))))),
    CONSTRAINT refresh_token_family_id_user_id_key UNIQUE (id, user_id),
    CONSTRAINT refresh_token_family_pkey PRIMARY KEY (id),
    CONSTRAINT refresh_token_family_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_refresh_family_expiry ON refresh_token_family USING btree (expires_at, id);

CREATE INDEX idx_refresh_family_user_created ON refresh_token_family USING btree (user_id, created_at DESC, id DESC);

CREATE TABLE refresh_tokens (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    token_hash text NOT NULL,
    jti uuid NOT NULL,
    revoked boolean DEFAULT false NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    family_id uuid NOT NULL,
    parent_token_id uuid,
    rotated_at timestamp with time zone,
    rotation_request_hash text,
    rotation_result bytea,
    CONSTRAINT chk_refresh_not_own_parent CHECK ((parent_token_id IS DISTINCT FROM id)),
    CONSTRAINT chk_refresh_rotation CHECK (((rotated_at IS NULL) OR revoked)),
    CONSTRAINT refresh_tokens_jti_key UNIQUE (jti),
    CONSTRAINT refresh_tokens_pkey PRIMARY KEY (id),
    CONSTRAINT uq_refresh_id_family UNIQUE (id, family_id),
    CONSTRAINT fk_refresh_family_owner FOREIGN KEY (family_id, user_id) REFERENCES refresh_token_family(id, user_id) ON DELETE CASCADE,
    CONSTRAINT fk_refresh_parent FOREIGN KEY (parent_token_id, family_id) REFERENCES refresh_tokens(id, family_id) ON DELETE SET NULL (parent_token_id),
    CONSTRAINT refresh_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_refresh_tokens_expires ON refresh_tokens USING btree (expires_at, id);

CREATE INDEX idx_refresh_recovery_expiry ON refresh_tokens USING btree (rotated_at, id) WHERE rotation_result IS NOT NULL;

CREATE INDEX idx_refresh_tokens_family ON refresh_tokens USING btree (family_id);

CREATE INDEX idx_refresh_tokens_user ON refresh_tokens USING btree (user_id);

CREATE UNIQUE INDEX uq_refresh_family_active ON refresh_tokens USING btree (family_id) WHERE (revoked = false);

CREATE UNIQUE INDEX uq_refresh_token_child ON refresh_tokens USING btree (parent_token_id) WHERE (parent_token_id IS NOT NULL);

CREATE TABLE device_token (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    token text NOT NULL,
    language text CHECK (language IN ('fr','en','es','it')),
    platform text NOT NULL,
    app_version text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone,
    session_id uuid,
    CONSTRAINT device_token_app_version_check CHECK (((app_version IS NULL) OR ((octet_length(app_version) >= 1) AND (octet_length(app_version) <= 50)))),
    CONSTRAINT device_token_platform_check CHECK ((platform = ANY (ARRAY['ios'::text, 'android'::text]))),
    CONSTRAINT device_token_pkey PRIMARY KEY (id),
    CONSTRAINT device_token_token_key UNIQUE (token),
    CONSTRAINT device_token_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT fk_device_session_owner FOREIGN KEY (session_id, user_id) REFERENCES refresh_token_family(id, user_id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX idx_device_session ON device_token USING btree (session_id) WHERE (session_id IS NOT NULL);

CREATE INDEX idx_device_token_user ON device_token USING btree (user_id, last_used_at DESC NULLS LAST, id);

-- Profils, consentements et catalogues

CREATE TABLE user_profile (
    user_id uuid NOT NULL,
    firstname text NOT NULL,
    birthdate date NOT NULL,
    sex text,
    bio text,
    sex_locked boolean NOT NULL DEFAULT false,
    identity_revision uuid NOT NULL DEFAULT gen_random_uuid(),
    CONSTRAINT user_profile_sex_check CHECK ((sex = ANY (ARRAY['male'::text, 'female'::text, 'other'::text]))),
    CONSTRAINT user_profile_pkey PRIMARY KEY (user_id),
    CONSTRAINT user_profile_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_user_profile_discovery ON user_profile USING btree (sex, birthdate, user_id) WHERE (sex IS NOT NULL);

CREATE INDEX idx_user_profile_firstname_trgm ON user_profile USING gin (firstname gin_trgm_ops);

CREATE TABLE user_preferences (
    user_id uuid NOT NULL,
    min_age integer DEFAULT 18 NOT NULL,
    max_age integer DEFAULT 99 NOT NULL,
    max_distance_km integer DEFAULT 50 NOT NULL,
    looking_for text DEFAULT 'male'::text NOT NULL,
    CONSTRAINT chk_age_range CHECK (((min_age >= 18) AND (max_age >= min_age) AND (max_age <= 99))),
    CONSTRAINT chk_distance CHECK ((max_distance_km > 0)),
    CONSTRAINT user_preferences_looking_for_check CHECK ((looking_for = ANY (ARRAY['male'::text, 'female'::text, 'both'::text, 'other'::text]))),
    CONSTRAINT user_preferences_pkey PRIMARY KEY (user_id),
    CONSTRAINT user_preferences_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE TABLE user_presence (
    user_id uuid NOT NULL,
    latitude numeric(9,6),
    longitude numeric(9,6),
    is_location_fresh boolean DEFAULT false NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    location_changed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT user_presence_pkey PRIMARY KEY (user_id),
    CONSTRAINT user_presence_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_user_presence_location ON user_presence USING btree (latitude, longitude) INCLUDE (user_id, updated_at) WHERE (is_location_fresh = true);

CREATE INDEX idx_user_presence_updated ON user_presence USING btree (updated_at, user_id);

CREATE INDEX idx_user_presence_geography ON user_presence USING gist
  ((public.st_setsrid(public.st_makepoint(longitude::double precision, latitude::double precision), 4326)::public.geography))
  WHERE is_location_fresh AND latitude BETWEEN -90 AND 90 AND longitude BETWEEN -180 AND 180;

CREATE INDEX idx_user_presence_discovery_geography ON user_presence USING gist
  ((public.st_setsrid(public.st_makepoint(longitude::double precision, latitude::double precision), 4326)::public.geography))
  WHERE latitude BETWEEN -90 AND 90 AND longitude BETWEEN -180 AND 180;

CREATE TABLE user_consent (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    event_sequence bigserial NOT NULL,
    user_id uuid NOT NULL,
    consent_type text NOT NULL,
    granted boolean NOT NULL,
    document_version text NOT NULL,
    document_language text DEFAULT 'fr' NOT NULL CHECK (document_language IN ('fr','en','es','it')),
    ip_address text,
    user_agent text,
    granted_at timestamp with time zone DEFAULT now() NOT NULL,
    withdrawn_at timestamp with time zone,
    document_confirmed boolean NOT NULL DEFAULT false,
    CONSTRAINT user_consent_consent_type_check CHECK ((consent_type = ANY (ARRAY['terms_of_service_acceptance'::text, 'privacy_notice_acknowledgement'::text, 'sensitive_data_consent'::text, 'location_consent'::text]))),
    CONSTRAINT user_consent_pkey PRIMARY KEY (id),
    CONSTRAINT user_consent_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE UNIQUE INDEX idx_consent_active ON user_consent USING btree (user_id, consent_type) WHERE ((withdrawn_at IS NULL) AND (granted = true));

CREATE UNIQUE INDEX idx_consent_event_sequence ON user_consent USING btree (event_sequence);

CREATE INDEX idx_consent_type ON user_consent USING btree (user_id, consent_type, event_sequence DESC);

CREATE INDEX idx_user_consent_user_event ON user_consent USING btree (user_id, event_sequence);

CREATE INDEX idx_consent_withdrawn ON user_consent USING btree (withdrawn_at, id) WHERE (withdrawn_at IS NOT NULL);

CREATE TABLE trait (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    name text NOT NULL,
    CONSTRAINT trait_name_key UNIQUE (name),
    CONSTRAINT trait_pkey PRIMARY KEY (id)
);

CREATE TABLE user_trait (
    user_id uuid NOT NULL,
    trait_id uuid NOT NULL,
    CONSTRAINT user_trait_pkey PRIMARY KEY (user_id, trait_id),
    CONSTRAINT user_trait_trait_id_fkey FOREIGN KEY (trait_id) REFERENCES trait(id) ON DELETE CASCADE,
    CONSTRAINT user_trait_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE TABLE profile_question (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    code text NOT NULL,
    prompt text NOT NULL,
    category text NOT NULL,
    display_order integer DEFAULT 100 NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    updated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT chk_profile_question_category CHECK ((category = ANY (ARRAY['daily_life'::text, 'personality'::text, 'interests'::text, 'relationships'::text, 'conversation'::text]))),
    CONSTRAINT chk_profile_question_code CHECK ((code ~ '^[a-z][a-z0-9_]{2,63}$'::text)),
    CONSTRAINT chk_profile_question_display_order CHECK (((display_order >= 0) AND (display_order <= 10000))),
    CONSTRAINT chk_profile_question_prompt CHECK (prompt = btrim(prompt) AND char_length(prompt) BETWEEN 3 AND 1000),
    CONSTRAINT profile_question_code_key UNIQUE (code),
    CONSTRAINT profile_question_pkey PRIMARY KEY (id)
);

CREATE INDEX idx_profile_question_catalog ON profile_question USING btree (display_order, id);

CREATE UNIQUE INDEX uq_profile_question_prompt_ci ON profile_question (public.digest(lower(prompt), 'sha256'));

CREATE TABLE user_profile_answer (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    question_id uuid NOT NULL,
    answer text NOT NULL,
    "position" smallint NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    updated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT chk_user_profile_answer_position CHECK ((("position" >= 1) AND ("position" <= 3))),
    CONSTRAINT chk_user_profile_answer_text CHECK (answer = btrim(answer) AND char_length(answer) BETWEEN 10 AND 1000),
    CONSTRAINT uq_user_profile_answer_position UNIQUE (user_id, "position"),
    CONSTRAINT uq_user_profile_answer_question UNIQUE (user_id, question_id),
    CONSTRAINT user_profile_answer_pkey PRIMARY KEY (id),
    CONSTRAINT user_profile_answer_question_id_fkey FOREIGN KEY (question_id) REFERENCES profile_question(id) ON DELETE CASCADE,
    CONSTRAINT user_profile_answer_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_profile(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_user_profile_answer_question ON user_profile_answer USING btree (question_id);

-- Photos et modération

CREATE TABLE user_photo (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    object_key text NOT NULL,
    status text NOT NULL,
    mime_type text,
    size_bytes integer,
    width integer,
    height integer,
    sha256 bytea,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chk_user_photo_height CHECK (((height IS NULL) OR ((height >= 1) AND (height <= 2048)))),
    CONSTRAINT chk_user_photo_metadata_completeness CHECK ((((mime_type IS NULL) AND (size_bytes IS NULL) AND (width IS NULL) AND (height IS NULL) AND (sha256 IS NULL)) OR ((mime_type IS NOT NULL) AND (size_bytes IS NOT NULL) AND (width IS NOT NULL) AND (height IS NOT NULL) AND (sha256 IS NOT NULL)))),
    CONSTRAINT chk_user_photo_mime_type CHECK (((mime_type IS NULL) OR (mime_type = 'image/webp'::text))),
    CONSTRAINT chk_user_photo_object_key CHECK ((object_key = (((('profile-photos/'::text || (user_id)::text) || '/'::text) || (id)::text) || '.webp'::text))),
    CONSTRAINT chk_user_photo_ready_metadata CHECK (((status <> 'ready'::text) OR ((mime_type IS NOT NULL) AND (size_bytes IS NOT NULL) AND (width IS NOT NULL) AND (height IS NOT NULL) AND (sha256 IS NOT NULL)))),
    CONSTRAINT chk_user_photo_sha256 CHECK (((sha256 IS NULL) OR (octet_length(sha256) = 32))),
    CONSTRAINT chk_user_photo_size CHECK (((size_bytes IS NULL) OR ((size_bytes >= 1) AND (size_bytes <= 500000)))),
    CONSTRAINT chk_user_photo_width CHECK (((width IS NULL) OR ((width >= 1) AND (width <= 2048)))),
    CONSTRAINT user_photo_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'processing'::text, 'ready'::text, 'deleting'::text]))),
    CONSTRAINT user_photo_object_key_key UNIQUE (object_key),
    CONSTRAINT user_photo_pkey PRIMARY KEY (id),
    CONSTRAINT user_photo_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_profile(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE user_photo IS 'Private, versioned profile-photo objects and their recoverable cross-storage lifecycle.';

COMMENT ON COLUMN user_photo.object_key IS 'Provider-neutral private S3 key; never a public or signed URL.';

COMMENT ON COLUMN user_photo.sha256 IS 'SHA-256 digest of the normalized WebP bytes.';

CREATE INDEX idx_user_photo_cleanup ON user_photo USING btree (status, updated_at, id) WHERE (status = ANY (ARRAY['pending'::text, 'processing'::text, 'deleting'::text]));

CREATE INDEX idx_user_photo_reconciliation ON user_photo USING btree (updated_at DESC, id DESC) WHERE (status = ANY (ARRAY['pending'::text, 'processing'::text, 'deleting'::text]));

CREATE UNIQUE INDEX uq_user_photo_in_progress ON user_photo USING btree (user_id) WHERE (status = ANY (ARRAY['pending'::text, 'processing'::text]));

CREATE UNIQUE INDEX uq_user_photo_ready ON user_photo USING btree (user_id) WHERE (status = 'ready'::text);

CREATE TABLE photo_upload_request (
    user_id uuid NOT NULL,
    idempotency_key uuid NOT NULL,
    request_sha256 bytea NOT NULL,
    photo_id uuid,
    status text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone DEFAULT (now() + '24:00:00'::interval) NOT NULL,
    CONSTRAINT chk_photo_upload_request_expiry CHECK ((expires_at > created_at)),
    CONSTRAINT photo_upload_request_request_sha256_check CHECK ((octet_length(request_sha256) = 32)),
    CONSTRAINT photo_upload_request_status_check CHECK (
        status IN ('processing', 'completed', 'consumed')
        OR (status = 'retryable' AND photo_id IS NULL)
    ),
    CONSTRAINT photo_upload_request_photo_id_key UNIQUE (photo_id),
    CONSTRAINT photo_upload_request_pkey PRIMARY KEY (user_id, idempotency_key),
    CONSTRAINT photo_upload_request_photo_id_fkey FOREIGN KEY (photo_id) REFERENCES user_photo(id) ON DELETE SET NULL,
    CONSTRAINT photo_upload_request_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_profile(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE photo_upload_request IS 'Short-lived idempotency records for profile-photo uploads; request hashes never contain the source image.';

COMMENT ON COLUMN photo_upload_request.request_sha256 IS 'SHA-256 of the filename, declared MIME type and source bytes.';

CREATE INDEX idx_photo_upload_request_expires ON photo_upload_request USING btree (expires_at, user_id, idempotency_key);

CREATE TABLE content_moderation_case (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    content_type text NOT NULL,
    photo_id uuid,
    bio_user_id uuid,
    profile_answer_id uuid,
    status text NOT NULL,
    reason_codes text[] DEFAULT ARRAY[]::text[] NOT NULL,
    policy_version text NOT NULL,
    version integer DEFAULT 1 NOT NULL,
    reviewed_by uuid,
    reviewed_at timestamp with time zone,
    review_reason text,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    updated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT chk_content_moderation_policy_version CHECK ((policy_version ~ '^[a-z0-9][a-z0-9_.-]{0,63}$'::text)),
    CONSTRAINT chk_content_moderation_reason_codes CHECK ((reason_codes <@ ARRAY['spam'::text, 'insult'::text, 'personal_contact'::text, 'sexual_content'::text])),
    CONSTRAINT chk_content_moderation_review_reason CHECK (review_reason IS NULL OR (review_reason = btrim(review_reason) AND char_length(review_reason) BETWEEN 3 AND 1000)),
    CONSTRAINT chk_content_moderation_source CHECK ((((content_type = 'photo'::text) AND (photo_id IS NOT NULL) AND (bio_user_id IS NULL) AND (profile_answer_id IS NULL)) OR ((content_type = 'bio'::text) AND (photo_id IS NULL) AND (bio_user_id IS NOT NULL) AND (profile_answer_id IS NULL)) OR ((content_type = 'profile_answer'::text) AND (photo_id IS NULL) AND (bio_user_id IS NULL) AND (profile_answer_id IS NOT NULL)))),
    CONSTRAINT content_moderation_case_content_type_check CHECK ((content_type = ANY (ARRAY['photo'::text, 'bio'::text, 'profile_answer'::text]))),
    CONSTRAINT content_moderation_case_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'approved'::text, 'rejected'::text]))),
    CONSTRAINT content_moderation_case_version_check CHECK ((version > 0)),
    CONSTRAINT content_moderation_case_pkey PRIMARY KEY (id),
    CONSTRAINT content_moderation_case_bio_user_id_fkey FOREIGN KEY (bio_user_id) REFERENCES user_profile(user_id) ON DELETE CASCADE,
    CONSTRAINT content_moderation_case_photo_id_fkey FOREIGN KEY (photo_id) REFERENCES user_photo(id) ON DELETE CASCADE,
    CONSTRAINT content_moderation_case_profile_answer_id_fkey FOREIGN KEY (profile_answer_id) REFERENCES user_profile_answer(id) ON DELETE CASCADE,
    CONSTRAINT content_moderation_case_reviewed_by_fkey FOREIGN KEY (reviewed_by) REFERENCES user_account(user_id) ON DELETE SET NULL,
    CONSTRAINT content_moderation_case_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE content_moderation_case IS 'Current moderation decision for one active photo, bio, or profile answer. Source content remains in its domain table.';

COMMENT ON COLUMN content_moderation_case.reason_codes IS 'Closed, non-sensitive signal codes only; never provider output or user content.';

CREATE INDEX idx_content_moderation_queue ON content_moderation_case USING btree (status, updated_at DESC, id DESC);

CREATE INDEX idx_content_moderation_type_updated ON content_moderation_case USING btree (content_type, updated_at DESC, id DESC);

CREATE INDEX idx_content_moderation_updated ON content_moderation_case USING btree (updated_at DESC, id DESC);

CREATE INDEX idx_content_moderation_user ON content_moderation_case USING btree (user_id, updated_at DESC);

CREATE UNIQUE INDEX uq_content_moderation_bio ON content_moderation_case USING btree (bio_user_id) WHERE (bio_user_id IS NOT NULL);

CREATE UNIQUE INDEX uq_content_moderation_photo ON content_moderation_case USING btree (photo_id) WHERE (photo_id IS NOT NULL);

CREATE UNIQUE INDEX uq_content_moderation_profile_answer ON content_moderation_case USING btree (profile_answer_id) WHERE (profile_answer_id IS NOT NULL);

-- Abonnements et facturation

CREATE TABLE subscription_plan (
    code text NOT NULL,
    display_name text NOT NULL,
    monthly_price_cents integer NOT NULL,
    annual_price_cents integer NOT NULL,
    currency character(3) DEFAULT 'EUR'::bpchar NOT NULL,
    weekly_continuation_limit smallint,
    is_active boolean DEFAULT true NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT subscription_plan_annual_price_cents_check CHECK ((annual_price_cents >= 0)),
    CONSTRAINT subscription_plan_check CHECK ((annual_price_cents <= (monthly_price_cents * 12))),
    CONSTRAINT subscription_plan_currency_check CHECK ((currency ~ '^[A-Z]{3}$'::text)),
    CONSTRAINT subscription_plan_monthly_price_cents_check CHECK ((monthly_price_cents >= 0)),
    CONSTRAINT subscription_plan_weekly_continuation_limit_check CHECK (((weekly_continuation_limit IS NULL) OR (weekly_continuation_limit >= 0))),
    CONSTRAINT subscription_plan_pkey PRIMARY KEY (code)
);

CREATE TABLE subscription_plan_feature (
    plan_code text NOT NULL,
    feature_code text NOT NULL,
    display_name text NOT NULL,
    description text NOT NULL,
    feature_value jsonb DEFAULT '{}'::jsonb NOT NULL,
    sort_order smallint DEFAULT 0 NOT NULL,
    CONSTRAINT subscription_plan_feature_pkey PRIMARY KEY (plan_code, feature_code),
    CONSTRAINT subscription_plan_feature_plan_code_fkey FOREIGN KEY (plan_code) REFERENCES subscription_plan(code) ON DELETE CASCADE
);

-- Internal, non-commercial entitlements. Purchases are verified by stores only.
CREATE TABLE user_subscription (
    user_id uuid PRIMARY KEY REFERENCES user_account(user_id) ON DELETE CASCADE,
    plan text NOT NULL DEFAULT 'free' REFERENCES subscription_plan(code),
    current_period_starts_at timestamptz,
    current_period_ends_at timestamptz,
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_user_subscription_plan_updated ON user_subscription(plan,updated_at);

-- BEGIN complimentary premium
CREATE TABLE IF NOT EXISTS complimentary_premium_grant (
    user_id uuid PRIMARY KEY REFERENCES user_account(user_id) ON DELETE CASCADE,
    granted_by uuid REFERENCES user_account(user_id) ON DELETE SET NULL,
    granted_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
COMMENT ON TABLE complimentary_premium_grant IS 'Revocable Premium access offered by a superadmin, independent of provider subscriptions. History is retained in the access audit log.';
CREATE INDEX IF NOT EXISTS idx_complimentary_premium_granted_by ON complimentary_premium_grant(granted_by) WHERE granted_by IS NOT NULL;
-- END complimentary premium

-- BEGIN store billing
CREATE TABLE IF NOT EXISTS billing_store_account (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id uuid UNIQUE REFERENCES user_account(user_id) ON DELETE SET NULL,
    google_account_id text NOT NULL UNIQUE CHECK (google_account_id ~ '^[0-9a-f]{64}$'),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE IF NOT EXISTS billing_store_subscription (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id uuid REFERENCES user_account(user_id) ON DELETE SET NULL,
    account_id uuid NOT NULL REFERENCES billing_store_account(id),
    provider text NOT NULL CHECK (provider IN ('app_store','google_play')),
    original_id text NOT NULL,
    reference_encrypted bytea NOT NULL,
    environment text NOT NULL CHECK (environment IN ('production','sandbox')),
    product_id text NOT NULL,
    base_plan_id text,
    transaction_id text NOT NULL,
    billing_period text NOT NULL CHECK (billing_period IN ('monthly','annual')),
    status text NOT NULL CHECK (status IN ('pending','active','grace_period','past_due','on_hold','paused','canceled','expired','revoked')),
    starts_at timestamptz NOT NULL,
    expires_at timestamptz NOT NULL,
    auto_renew boolean NOT NULL,
    acknowledged boolean NOT NULL DEFAULT false,
    superseded boolean NOT NULL DEFAULT false,
    verified_at timestamptz NOT NULL,
    next_check_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(provider, environment, original_id)
);
CREATE INDEX IF NOT EXISTS idx_store_subscription_user ON billing_store_subscription(user_id, expires_at DESC);
CREATE INDEX IF NOT EXISTS idx_store_subscription_due ON billing_store_subscription(next_check_at, id) WHERE user_id IS NOT NULL;
CREATE TABLE IF NOT EXISTS billing_store_notification (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    provider text NOT NULL CHECK (provider IN ('app_store','google_play')),
    provider_event_id text NOT NULL,
    reference_encrypted bytea,
    received_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    processed_at timestamptz,
    UNIQUE(provider, provider_event_id)
);
CREATE INDEX IF NOT EXISTS idx_store_notification_received ON billing_store_notification(received_at, id);
CREATE TABLE IF NOT EXISTS billing_store_finance (
    provider text NOT NULL CHECK (provider IN ('app_store','google_play')),
    report_id text NOT NULL,
    row_id text NOT NULL,
    paid_at timestamptz NOT NULL,
    currency text NOT NULL CHECK (currency ~ '^[A-Z]{3}$'),
    gross_cents bigint NOT NULL,
    net_cents bigint,
    imported_by uuid REFERENCES user_account(user_id) ON DELETE SET NULL,
    imported_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(provider, report_id, row_id)
);
CREATE INDEX IF NOT EXISTS idx_store_finance_paid ON billing_store_finance(paid_at, provider, currency);
-- END store billing

-- BEGIN web account
CREATE TABLE IF NOT EXISTS web_account_challenge (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    idempotency_key uuid NOT NULL UNIQUE,
    requested_user_id uuid NOT NULL,
    user_id uuid REFERENCES user_account(user_id) ON DELETE CASCADE,
    phone_hash text NOT NULL,
    language text NOT NULL,
    attempts smallint NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
    consumed boolean NOT NULL DEFAULT false,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT clock_timestamp()+interval '10 minutes'
);
CREATE INDEX IF NOT EXISTS idx_web_challenge_expiry ON web_account_challenge(expires_at, id);
CREATE TABLE IF NOT EXISTS web_account_session (
    token_hash text PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES user_account(user_id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT clock_timestamp()+interval '30 minutes'
);
CREATE INDEX IF NOT EXISTS idx_web_session_expiry ON web_account_session(expires_at);
-- END web account

CREATE TABLE match_init (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user1_id uuid NOT NULL,
    user2_id uuid NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    expires_at timestamp with time zone DEFAULT (now() + '24:00:00'::interval) NOT NULL,
    purge_after timestamp with time zone,
    continuation_initiator_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_message_at timestamp with time zone,
    photo_reveal_version bigint NOT NULL DEFAULT 0 CHECK (photo_reveal_version >= 0),
    CONSTRAINT match_init_check CHECK ((user1_id < user2_id)),
    CONSTRAINT match_init_status_check CHECK ((status = ANY (ARRAY['awaiting_continuation'::text, 'active'::text, 'confirmed'::text, 'expired'::text, 'ended'::text]))),
    CONSTRAINT match_init_pkey PRIMARY KEY (id),
    CONSTRAINT match_init_user1_id_user2_id_key UNIQUE (user1_id, user2_id),
    CONSTRAINT match_init_continuation_initiator_id_fkey FOREIGN KEY (continuation_initiator_id) REFERENCES user_account(user_id) ON DELETE SET NULL,
    CONSTRAINT match_init_user1_id_fkey FOREIGN KEY (user1_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT match_init_user2_id_fkey FOREIGN KEY (user2_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_match_init_activity ON match_init USING btree (COALESCE(last_message_at, created_at) DESC, id DESC);

CREATE INDEX idx_match_init_to_expire ON match_init USING btree (expires_at) WHERE (status = ANY (ARRAY['active'::text, 'awaiting_continuation'::text]));

CREATE INDEX idx_match_init_to_purge ON match_init USING btree (purge_after) WHERE (status = ANY (ARRAY['expired'::text, 'ended'::text]));

CREATE INDEX idx_match_init_confirmed_expiry ON match_init (expires_at, id) WHERE status = 'confirmed';

CREATE INDEX idx_match_init_user1 ON match_init USING btree (user1_id);

CREATE INDEX idx_match_init_user1_created ON match_init USING btree (user1_id, created_at, id);

CREATE INDEX idx_match_init_user1_activity ON match_init USING btree (user1_id, COALESCE(last_message_at, created_at) DESC, id DESC) WHERE (status <> 'ended'::text);

CREATE INDEX idx_match_init_user2 ON match_init USING btree (user2_id);

CREATE INDEX idx_match_init_user2_created ON match_init USING btree (user2_id, created_at, id);

CREATE INDEX idx_match_init_user2_activity ON match_init USING btree (user2_id, COALESCE(last_message_at, created_at) DESC, id DESC) WHERE (status <> 'ended'::text);

CREATE TABLE match_state (
    match_id uuid NOT NULL,
    user_id uuid NOT NULL,
    revealed boolean DEFAULT false NOT NULL,
    continued boolean DEFAULT false NOT NULL,
    CONSTRAINT match_state_pkey PRIMARY KEY (match_id, user_id),
    CONSTRAINT match_state_match_id_fkey FOREIGN KEY (match_id) REFERENCES match_init(id) ON DELETE CASCADE,
    CONSTRAINT match_state_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_match_state_user ON match_state USING btree (user_id);

-- BEGIN notification preferences
CREATE TABLE IF NOT EXISTS user_notification_preference (
    user_id uuid PRIMARY KEY REFERENCES user_account(user_id) ON DELETE CASCADE,
    messages boolean NOT NULL DEFAULT true,
    new_matches boolean NOT NULL DEFAULT true,
    continuations boolean NOT NULL DEFAULT true,
    photos boolean NOT NULL DEFAULT true,
    reminders boolean NOT NULL DEFAULT true,
    account_security boolean NOT NULL DEFAULT true,
    discreet boolean NOT NULL DEFAULT false
);
CREATE TABLE IF NOT EXISTS match_notification_preference (
    match_id uuid NOT NULL,
    user_id uuid NOT NULL,
    muted boolean NOT NULL DEFAULT false,
    muted_until timestamptz,
    PRIMARY KEY (match_id,user_id),
    FOREIGN KEY (match_id,user_id) REFERENCES match_state(match_id,user_id) ON DELETE CASCADE,
    CHECK (muted OR muted_until IS NULL)
);
CREATE INDEX IF NOT EXISTS idx_match_notification_preference_user ON match_notification_preference(user_id);
-- END notification preferences

CREATE TABLE chat_message (
    id uuid DEFAULT uuidv7() NOT NULL,
    match_id uuid NOT NULL,
    sender_id uuid NOT NULL,
    idempotency_key uuid,
    content text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    read_at timestamp with time zone,
    CONSTRAINT chat_message_pkey PRIMARY KEY (id),
    CONSTRAINT chat_message_match_id_fkey FOREIGN KEY (match_id) REFERENCES match_init(id) ON DELETE CASCADE,
    CONSTRAINT chat_message_sender_id_fkey FOREIGN KEY (sender_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_chat_message_match_unread ON chat_message USING btree (match_id, created_at DESC, id DESC) INCLUDE (sender_id) WHERE (read_at IS NULL);

CREATE INDEX idx_chat_message_sender_created ON chat_message USING btree (sender_id, created_at, id);

CREATE UNIQUE INDEX idx_chat_message_sender_idempotency ON chat_message USING btree (sender_id, idempotency_key) WHERE (idempotency_key IS NOT NULL);

CREATE INDEX idx_message_match_created_desc ON chat_message USING btree (match_id, created_at DESC, id DESC);

CREATE TABLE continuation_usage (
    user_id uuid NOT NULL,
    week_start date NOT NULL,
    used_count smallint DEFAULT 0 NOT NULL,
    free_used_count smallint DEFAULT 0 NOT NULL CHECK (free_used_count >= 0),
    CONSTRAINT continuation_usage_used_count_check CHECK ((used_count >= 0)),
    CONSTRAINT continuation_usage_pkey PRIMARY KEY (user_id, week_start),
    CONSTRAINT continuation_usage_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

-- BEGIN continuation credits
CREATE TABLE IF NOT EXISTS continuation_wallet (
    user_id uuid PRIMARY KEY REFERENCES user_account(user_id) ON DELETE CASCADE,
    advertising_credits smallint NOT NULL DEFAULT 0 CHECK (advertising_credits BETWEEN 0 AND 3),
    week_start date NOT NULL DEFAULT date_trunc('week', now() AT TIME ZONE 'UTC')::date
        CHECK (extract(isodow FROM week_start) = 1)
);

CREATE TABLE IF NOT EXISTS continuation_reservation (
    match_id uuid NOT NULL REFERENCES match_init(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES user_account(user_id) ON DELETE CASCADE,
    source text NOT NULL CHECK (source IN ('free', 'advertising', 'premium')),
    week_start date NOT NULL,
    PRIMARY KEY (match_id, user_id)
);
CREATE INDEX IF NOT EXISTS idx_continuation_reservation_user ON continuation_reservation(user_id);

CREATE TABLE IF NOT EXISTS advertising_reward_intent (
    id uuid PRIMARY KEY DEFAULT uuid_generate_v4(),
    user_id uuid NOT NULL REFERENCES user_account(user_id) ON DELETE CASCADE,
    ad_unit text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT clock_timestamp() + INTERVAL '15 minutes',
    completed_at timestamptz,
    credited_at timestamptz,
    cancelled_at timestamptz,
    transaction_hash text UNIQUE,
    CHECK (expires_at > created_at),
    CHECK (cancelled_at IS NULL OR completed_at IS NULL),
    CHECK ((completed_at IS NULL) = (transaction_hash IS NULL)),
    CONSTRAINT advertising_reward_credit_completion_check
        CHECK (credited_at IS NULL OR completed_at IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS idx_advertising_reward_owner ON advertising_reward_intent(user_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_advertising_reward_retention ON advertising_reward_intent(created_at);
-- END continuation credits

CREATE TABLE user_block (
    blocker_id uuid NOT NULL,
    blocked_id uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT user_block_check CHECK ((blocker_id <> blocked_id)),
    CONSTRAINT user_block_pkey PRIMARY KEY (blocker_id, blocked_id),
    CONSTRAINT user_block_blocked_id_fkey FOREIGN KEY (blocked_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT user_block_blocker_id_fkey FOREIGN KEY (blocker_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_user_block_blocked ON user_block USING btree (blocked_id);

CREATE INDEX idx_user_block_blocker_created ON user_block USING btree (blocker_id, created_at DESC, blocked_id);

CREATE TABLE user_report (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    reporter_id uuid NOT NULL,
    reported_id uuid NOT NULL,
    match_id uuid,
    reason text NOT NULL,
    description text,
    status text DEFAULT 'pending'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    resolved_at timestamp with time zone,
    public_response text CONSTRAINT user_report_public_response_check
        CHECK (public_response IS NULL OR char_length(public_response) BETWEEN 1 AND 2000),
    CONSTRAINT user_report_check CHECK ((reporter_id <> reported_id)),
    CONSTRAINT user_report_reason_check CHECK ((reason = ANY (ARRAY['inappropriate_content'::text, 'fake_profile'::text, 'harassment'::text, 'spam'::text, 'other'::text]))),
    CONSTRAINT user_report_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'reviewed'::text, 'dismissed'::text]))),
    CONSTRAINT user_report_pkey PRIMARY KEY (id),
    CONSTRAINT user_report_match_id_fkey FOREIGN KEY (match_id) REFERENCES match_init(id) ON DELETE SET NULL,
    CONSTRAINT user_report_reported_id_fkey FOREIGN KEY (reported_id) REFERENCES user_account(user_id) ON DELETE CASCADE,
    CONSTRAINT user_report_reporter_id_fkey FOREIGN KEY (reporter_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_user_report_created_desc ON user_report USING btree (created_at DESC, id DESC);

CREATE INDEX idx_user_report_match_created ON user_report USING btree (match_id, created_at, id) WHERE (match_id IS NOT NULL);

CREATE UNIQUE INDEX idx_user_report_one_pending ON user_report USING btree (reporter_id, reported_id) WHERE (status = 'pending'::text);

CREATE INDEX idx_user_report_reported ON user_report USING btree (reported_id);

CREATE INDEX idx_user_report_reporter_created ON user_report USING btree (reporter_id, created_at, id);

CREATE INDEX idx_user_report_resolved ON user_report USING btree (resolved_at, id) WHERE (status = ANY (ARRAY['reviewed'::text, 'dismissed'::text]));

CREATE INDEX idx_user_report_status_created_desc ON user_report USING btree (status, created_at DESC, id DESC);

-- Notifications, outbox et maintenance

CREATE TABLE notification (
    id uuid DEFAULT uuidv7() NOT NULL,
    user_id uuid NOT NULL,
    type text NOT NULL,
    payload jsonb,
    read_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone DEFAULT (now() + '90 days'::interval) NOT NULL,
    deduplication_key text,
    CONSTRAINT notification_type_check CHECK (type IN (
        'new_match', 'new_message', 'profile_liked', 'match_expiring',
        'continuation_requested', 'conversation_continued', 'photos_revealed',
        'first_period_ending', 'data_request_replied', 'new_session', 'support_case_updated'
    )),
    CONSTRAINT notification_deduplication_key_check CHECK (((deduplication_key IS NULL) OR (deduplication_key ~ '^[0-9a-f]{64}$'::text))),
    CONSTRAINT notification_deduplication_key_key UNIQUE (deduplication_key),
    CONSTRAINT notification_pkey PRIMARY KEY (id),
    CONSTRAINT notification_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_notification_expire ON notification USING btree (expires_at, id);

CREATE INDEX idx_notification_unread ON notification USING btree (user_id, read_at) WHERE (read_at IS NULL);

CREATE INDEX idx_notification_user ON notification USING btree (user_id, created_at DESC);

-- BEGIN notification indexes
CREATE INDEX IF NOT EXISTS idx_notification_match_kind ON notification (user_id, type, (payload->>'match_id'), expires_at);
-- END notification indexes

CREATE TABLE outbox_event (
    id uuid DEFAULT uuidv7() NOT NULL,
    event_type text NOT NULL,
    aggregate_id uuid NOT NULL,
    payload jsonb DEFAULT '{}'::jsonb NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    attempts smallint DEFAULT 0 NOT NULL,
    available_at timestamp with time zone DEFAULT now() NOT NULL,
    locked_at timestamp with time zone,
    locked_by uuid,
    last_error_code text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    processed_at timestamp with time zone,
    dead_lettered_at timestamp with time zone,
    resolved_at timestamp with time zone,
    resolved_by uuid,
    resolution_reason text,
    CONSTRAINT chk_outbox_event_completion CHECK ((((status = 'completed'::text) AND (processed_at IS NOT NULL)) OR ((status <> 'completed'::text) AND (processed_at IS NULL)))),
    CONSTRAINT chk_outbox_event_dead_letter CHECK ((((status = ANY (ARRAY['dead_letter'::text, 'discarded'::text])) AND (dead_lettered_at IS NOT NULL)) OR ((status <> ALL (ARRAY['dead_letter'::text, 'discarded'::text])) AND (dead_lettered_at IS NULL)))),
    CONSTRAINT chk_outbox_event_lock CHECK ((((status = 'processing'::text) AND (locked_at IS NOT NULL) AND (locked_by IS NOT NULL)) OR ((status <> 'processing'::text) AND (locked_at IS NULL) AND (locked_by IS NULL)))),
    CONSTRAINT chk_outbox_event_resolution CHECK ((status = 'discarded' AND resolved_at IS NOT NULL AND resolution_reason IS NOT NULL
      AND char_length(resolution_reason) BETWEEN 3 AND 1000)
      OR (status <> 'discarded' AND resolved_at IS NULL AND resolved_by IS NULL AND resolution_reason IS NULL)),
    CONSTRAINT outbox_event_attempts_check CHECK (((attempts >= 0) AND (attempts <= 100))),
    CONSTRAINT outbox_event_event_type_check CHECK ((event_type ~ '^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$'::text)),
    CONSTRAINT outbox_event_last_error_code_check CHECK (((last_error_code IS NULL) OR (last_error_code ~ '^[a-z][a-z0-9_]{0,63}$'::text))),
    CONSTRAINT outbox_event_payload_check CHECK ((jsonb_typeof(payload) = 'object'::text)),
    CONSTRAINT outbox_event_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'processing'::text, 'completed'::text, 'dead_letter'::text, 'discarded'::text]))),
    CONSTRAINT outbox_event_event_type_aggregate_id_key UNIQUE (event_type, aggregate_id),
    CONSTRAINT outbox_event_pkey PRIMARY KEY (id),
    CONSTRAINT outbox_event_resolved_by_fkey FOREIGN KEY (resolved_by) REFERENCES user_account(user_id) ON DELETE SET NULL
);

COMMENT ON TABLE outbox_event IS 'Durable transactional events claimed by bounded workers with retry and dead-letter handling.';

COMMENT ON COLUMN outbox_event.payload IS 'Non-sensitive versioned event data; handlers should prefer aggregate identifiers over copied personal data.';

CREATE INDEX idx_outbox_event_completed ON outbox_event USING btree (processed_at, id) WHERE (status = 'completed'::text);

CREATE INDEX idx_outbox_event_dead_letter ON outbox_event USING btree (dead_lettered_at, id) WHERE (status = 'dead_letter'::text);

CREATE INDEX idx_outbox_event_discarded ON outbox_event USING btree (resolved_at, id) WHERE (status = 'discarded'::text);

CREATE INDEX idx_outbox_event_due ON outbox_event USING btree (available_at, created_at, id) WHERE (status = 'pending'::text);

CREATE INDEX idx_outbox_event_stale_lock ON outbox_event USING btree (locked_at, id) WHERE (status = 'processing'::text);

CREATE TABLE notification_push_delivery (
    id uuid NOT NULL,
    notification_id uuid NOT NULL,
    device_id uuid NOT NULL,
    session_id uuid,
    CONSTRAINT notification_push_delivery_notification_id_device_id_key UNIQUE (notification_id, device_id),
    CONSTRAINT notification_push_delivery_pkey PRIMARY KEY (id),
    CONSTRAINT notification_push_delivery_device_id_fkey FOREIGN KEY (device_id) REFERENCES device_token(id) ON DELETE CASCADE,
    CONSTRAINT notification_push_delivery_id_fkey FOREIGN KEY (id) REFERENCES outbox_event(id) ON DELETE CASCADE,
    CONSTRAINT notification_push_delivery_notification_id_fkey FOREIGN KEY (notification_id) REFERENCES notification(id) ON DELETE CASCADE
);

COMMENT ON TABLE notification_push_delivery IS 'Pending or completed per-device delivery references; expires with the notification, device, or resolved outbox event. No provider token is copied.';

CREATE INDEX idx_notification_push_device ON notification_push_delivery USING btree (device_id);

CREATE TABLE outbox_operator_action (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    outbox_event_id uuid,
    administrator_id uuid,
    administrator_role text NOT NULL,
    event_type text NOT NULL,
    action text NOT NULL,
    reason text NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT outbox_operator_action_action_check CHECK ((action = ANY (ARRAY['retry'::text, 'discard'::text]))),
    CONSTRAINT outbox_operator_action_administrator_role_check CHECK ((administrator_role = ANY (ARRAY['admin'::text, 'superadmin'::text]))),
    CONSTRAINT outbox_operator_action_reason_check CHECK (char_length(reason) BETWEEN 3 AND 1000),
    CONSTRAINT outbox_operator_action_pkey PRIMARY KEY (id),
    CONSTRAINT outbox_operator_action_administrator_id_fkey FOREIGN KEY (administrator_id) REFERENCES user_account(user_id) ON DELETE SET NULL,
    CONSTRAINT outbox_operator_action_outbox_event_id_fkey FOREIGN KEY (outbox_event_id) REFERENCES outbox_event(id) ON DELETE SET NULL
);

COMMENT ON TABLE outbox_operator_action IS 'Audited administrator decisions for dead-letter retries and safe discards.';

CREATE INDEX idx_outbox_operator_action_admin ON outbox_operator_action USING btree (administrator_id, created_at DESC);

CREATE INDEX idx_outbox_operator_action_created ON outbox_operator_action USING btree (created_at, id);

CREATE INDEX idx_outbox_operator_action_event ON outbox_operator_action USING btree (outbox_event_id, created_at DESC);

CREATE TABLE maintenance_job_status (
    job_name text NOT NULL,
    run_id uuid NOT NULL,
    status text NOT NULL,
    started_at timestamp with time zone NOT NULL,
    finished_at timestamp with time zone,
    last_succeeded_at timestamp with time zone,
    duration_ms integer,
    processed_count bigint DEFAULT 0 NOT NULL,
    batch_count integer DEFAULT 0 NOT NULL,
    work_remaining boolean DEFAULT false NOT NULL,
    last_error_code text,
    updated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    failed_count bigint NOT NULL DEFAULT 0 CHECK (failed_count >= 0),
    CONSTRAINT chk_maintenance_job_error CHECK ((((status = 'failed'::text) AND (last_error_code IS NOT NULL)) OR ((status <> 'failed'::text) AND (last_error_code IS NULL)))),
    CONSTRAINT chk_maintenance_job_finished CHECK ((((status = 'running'::text) AND (finished_at IS NULL) AND (duration_ms IS NULL)) OR ((status <> 'running'::text) AND (finished_at IS NOT NULL) AND (duration_ms IS NOT NULL)))),
    CONSTRAINT maintenance_job_status_duration_ms_check CHECK (((duration_ms IS NULL) OR ((duration_ms >= 0) AND (duration_ms <= 86400000)))),
    CONSTRAINT maintenance_job_status_batch_count_check CHECK ((batch_count >= 0)),
    CONSTRAINT maintenance_job_status_job_name_check CHECK ((job_name = ANY (ARRAY['matches'::text, 'photos'::text, 'privacy'::text, 'outbox'::text]))),
    CONSTRAINT maintenance_job_status_last_error_code_check CHECK (((last_error_code IS NULL) OR (last_error_code ~ '^[a-z][a-z0-9_]{0,63}$'::text))),
    CONSTRAINT maintenance_job_status_processed_count_check CHECK ((processed_count >= 0)),
    CONSTRAINT maintenance_job_status_status_check CHECK ((status = ANY (ARRAY['running'::text, 'succeeded'::text, 'failed'::text, 'skipped'::text]))),
    CONSTRAINT maintenance_job_status_pkey PRIMARY KEY (job_name)
);

COMMENT ON TABLE maintenance_job_status IS 'Last bounded execution outcome for each in-process maintenance job.';

COMMENT ON COLUMN maintenance_job_status.batch_count IS 'Number of bounded batches committed by the latest run.';

COMMENT ON COLUMN maintenance_job_status.work_remaining IS 'True when the latest bounded run exhausted its work budget and should be resumed.';

-- Droits des personnes et audit

CREATE TABLE data_subject_request (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    type text NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    requested_at timestamp with time zone DEFAULT now() NOT NULL,
    completed_at timestamp with time zone,
    handled_by uuid,
    notes text,
    details text,
    response text,
    CONSTRAINT data_subject_request_response_check CHECK (response IS NULL OR char_length(response) BETWEEN 1 AND 2000),
    CONSTRAINT data_subject_request_details_check CHECK (details IS NULL OR char_length(details) BETWEEN 1 AND 2000),
    CONSTRAINT data_subject_request_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'in_progress'::text, 'completed'::text, 'rejected'::text]))),
    CONSTRAINT data_subject_request_type_check CHECK ((type = ANY (ARRAY['access'::text, 'erasure'::text, 'portability'::text, 'rectification'::text]))),
    CONSTRAINT data_subject_request_pkey PRIMARY KEY (id),
    CONSTRAINT data_subject_request_handled_by_fkey FOREIGN KEY (handled_by) REFERENCES user_account(user_id) ON DELETE SET NULL,
    CONSTRAINT data_subject_request_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_dsr_completed ON data_subject_request USING btree (completed_at, id) WHERE ((status = ANY (ARRAY['completed'::text, 'rejected'::text])) AND (completed_at IS NOT NULL));

CREATE UNIQUE INDEX idx_dsr_one_open_per_type ON data_subject_request USING btree (user_id, type) WHERE (status = ANY (ARRAY['pending'::text, 'in_progress'::text]));

CREATE INDEX idx_dsr_requested ON data_subject_request USING btree (requested_at, id);

CREATE INDEX idx_dsr_status ON data_subject_request USING btree (status, requested_at, id);

CREATE INDEX idx_dsr_user ON data_subject_request USING btree (user_id, requested_at DESC, id DESC);

CREATE TABLE account_erasure (
    request_id uuid NOT NULL,
    user_id uuid NOT NULL,
    step text DEFAULT 'photos'::text NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    updated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    completed_at timestamp with time zone,
    CONSTRAINT account_erasure_check CHECK (((step = 'completed'::text) = (completed_at IS NOT NULL))),
    CONSTRAINT account_erasure_step_check CHECK ((step = ANY (ARRAY['photos'::text, 'swipes'::text, 'postgres'::text, 'completed'::text]))),
    CONSTRAINT account_erasure_pkey PRIMARY KEY (request_id),
    CONSTRAINT account_erasure_user_id_key UNIQUE (user_id),
    CONSTRAINT account_erasure_request_id_fkey FOREIGN KEY (request_id) REFERENCES data_subject_request(id) ON DELETE CASCADE,
    CONSTRAINT account_erasure_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE account_erasure IS 'Resumable erasure checkpoints, retained with the parent DSR (existing retention). No provider payload or secret.';

CREATE TABLE account_deletion_token (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    token_hash text NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT account_deletion_token_pkey PRIMARY KEY (id),
    CONSTRAINT account_deletion_token_user_id_key UNIQUE (user_id),
    CONSTRAINT account_deletion_token_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_account_deletion_token_expires ON account_deletion_token USING btree (expires_at, id);

CREATE TABLE data_access_log (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    accessed_user_id uuid NOT NULL,
    accessor_id uuid,
    accessor_role text,
    action text NOT NULL,
    reason text,
    accessed_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT data_access_log_action_check CHECK ((action = ANY (ARRAY['view_profile'::text, 'view_messages'::text, 'view_matches'::text, 'export_data'::text, 'admin_ban'::text, 'admin_unban'::text, 'admin_promote'::text, 'admin_demote'::text, 'admin_grant_premium'::text, 'admin_revoke_premium'::text, 'admin_correct_profile_identity'::text, 'admin_block_phone'::text, 'admin_allow_phone'::text, 'admin_reset_phone_policy'::text, 'admin_suspend_sms'::text, 'admin_resume_sms'::text, 'admin_import_store_finance'::text, 'admin_review_report'::text, 'admin_review_dsr'::text, 'view_dsr_thread'::text, 'view_dsr_export'::text, 'view_support_case'::text, 'admin_review_support'::text, 'admin_reconcile_photo'::text, 'view_moderation_content'::text, 'admin_review_content'::text, 'system_anonymize'::text, 'system_export_portability'::text]))),
    CONSTRAINT data_access_log_pkey PRIMARY KEY (id),
    CONSTRAINT data_access_log_accessor_id_fkey FOREIGN KEY (accessor_id) REFERENCES user_account(user_id) ON DELETE SET NULL
);

CREATE INDEX idx_dal_accessed_user ON data_access_log USING btree (accessed_user_id, accessed_at DESC, id DESC);

CREATE INDEX idx_dal_accessor ON data_access_log USING btree (accessor_id);

CREATE INDEX idx_dal_date ON data_access_log USING btree (accessed_at, id);

-- Authentification administrateur

CREATE TABLE admin_webauthn_credential (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    credential_id text NOT NULL,
    public_key bytea NOT NULL,
    counter bigint DEFAULT 0 NOT NULL,
    device_type text NOT NULL,
    backed_up boolean NOT NULL,
    transports text[] DEFAULT ARRAY[]::text[] NOT NULL,
    aaguid uuid,
    name text NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    last_used_at timestamp with time zone,
    revoked_at timestamp with time zone,
    CONSTRAINT admin_webauthn_credential_counter_check CHECK (((counter >= 0) AND (counter <= '4294967295'::bigint))),
    CONSTRAINT admin_webauthn_credential_device_type_check CHECK ((device_type = ANY (ARRAY['singleDevice'::text, 'multiDevice'::text]))),
    CONSTRAINT chk_admin_webauthn_credential_id CHECK (char_length(credential_id) BETWEEN 1 AND 2048 AND credential_id ~ '^[A-Za-z0-9_-]+$'),
    CONSTRAINT chk_admin_webauthn_name CHECK (((name = btrim(name)) AND ((char_length(name) >= 1) AND (char_length(name) <= 100)) AND (octet_length(name) <= 200))),
    CONSTRAINT chk_admin_webauthn_public_key CHECK (((octet_length(public_key) >= 1) AND (octet_length(public_key) <= 8192))),
    CONSTRAINT chk_admin_webauthn_transports CHECK ((transports <@ ARRAY['ble'::text, 'cable'::text, 'hybrid'::text, 'internal'::text, 'nfc'::text, 'smart-card'::text, 'usb'::text])),
    CONSTRAINT admin_webauthn_credential_credential_id_key UNIQUE (credential_id),
    CONSTRAINT admin_webauthn_credential_pkey PRIMARY KEY (id),
    CONSTRAINT admin_webauthn_credential_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE admin_webauthn_credential IS 'Public WebAuthn credentials for administrators; private keys never leave authenticators.';

CREATE INDEX idx_admin_webauthn_credential_user ON admin_webauthn_credential USING btree (user_id, created_at DESC) WHERE (revoked_at IS NULL);

CREATE TABLE admin_session (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    credential_id uuid NOT NULL,
    token_hash bytea NOT NULL,
    authenticated_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    idle_expires_at timestamp with time zone NOT NULL,
    absolute_expires_at timestamp with time zone NOT NULL,
    revoked_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT admin_session_check CHECK ((idle_expires_at > created_at)),
    CONSTRAINT admin_session_check1 CHECK ((absolute_expires_at >= idle_expires_at)),
    CONSTRAINT admin_session_token_hash_check CHECK ((octet_length(token_hash) = 32)),
    CONSTRAINT admin_session_pkey PRIMARY KEY (id),
    CONSTRAINT admin_session_token_hash_key UNIQUE (token_hash),
    CONSTRAINT admin_session_credential_id_fkey FOREIGN KEY (credential_id) REFERENCES admin_webauthn_credential(id) ON DELETE CASCADE,
    CONSTRAINT admin_session_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

COMMENT ON TABLE admin_session IS 'Short, revocable administrator sessions. Only SHA-256 token hashes are persisted.';

CREATE INDEX idx_admin_session_expiry ON admin_session USING btree (absolute_expires_at, id);

CREATE INDEX idx_admin_session_revoked ON admin_session USING btree (revoked_at, id) WHERE (revoked_at IS NOT NULL);

CREATE INDEX idx_admin_session_user ON admin_session USING btree (user_id, created_at DESC) WHERE (revoked_at IS NULL);

CREATE TABLE admin_webauthn_bootstrap (
    id uuid NOT NULL,
    user_id uuid NOT NULL,
    secret_hash bytea NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    consumed_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT admin_webauthn_bootstrap_check CHECK ((expires_at > created_at)),
    CONSTRAINT admin_webauthn_bootstrap_secret_hash_check CHECK ((octet_length(secret_hash) = 32)),
    CONSTRAINT admin_webauthn_bootstrap_pkey PRIMARY KEY (id),
    CONSTRAINT admin_webauthn_bootstrap_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_admin_webauthn_bootstrap_consumed ON admin_webauthn_bootstrap USING btree (expires_at, id) WHERE (consumed_at IS NOT NULL);

CREATE INDEX idx_admin_webauthn_bootstrap_expiry ON admin_webauthn_bootstrap USING btree (expires_at) WHERE (consumed_at IS NULL);

CREATE UNIQUE INDEX uq_admin_webauthn_bootstrap_active_user ON admin_webauthn_bootstrap USING btree (user_id) WHERE (consumed_at IS NULL);

CREATE TABLE admin_webauthn_challenge (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    purpose text NOT NULL,
    challenge_hash bytea NOT NULL,
    user_id uuid,
    bootstrap_id uuid,
    expires_at timestamp with time zone NOT NULL,
    consumed_at timestamp with time zone,
    ceremony_state bytea,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    initiating_session_id uuid REFERENCES admin_session(id) ON DELETE CASCADE,
    CONSTRAINT admin_webauthn_challenge_challenge_hash_check CHECK ((octet_length(challenge_hash) = 32)),
    CONSTRAINT admin_webauthn_challenge_check CHECK ((expires_at > created_at)),
    CONSTRAINT admin_webauthn_challenge_purpose_check CHECK ((purpose = ANY (ARRAY['bootstrap_registration'::text, 'additional_registration'::text, 'authentication'::text]))),
    CONSTRAINT chk_admin_webauthn_challenge_state CHECK (ceremony_state IS NULL OR octet_length(ceremony_state) BETWEEN 1 AND 65536),
    CONSTRAINT chk_admin_webauthn_challenge_owner CHECK ((((purpose = 'authentication'::text) AND (user_id IS NULL) AND (bootstrap_id IS NULL)) OR ((purpose = 'additional_registration'::text) AND (user_id IS NOT NULL) AND (bootstrap_id IS NULL)) OR ((purpose = 'bootstrap_registration'::text) AND (user_id IS NOT NULL) AND (bootstrap_id IS NOT NULL)))),
    CONSTRAINT admin_webauthn_challenge_pkey PRIMARY KEY (id),
    CONSTRAINT admin_webauthn_challenge_bootstrap_id_fkey FOREIGN KEY (bootstrap_id) REFERENCES admin_webauthn_bootstrap(id) ON DELETE CASCADE,
    CONSTRAINT admin_webauthn_challenge_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_admin_webauthn_challenge_consumed ON admin_webauthn_challenge USING btree (expires_at, id) WHERE (consumed_at IS NOT NULL);

CREATE INDEX idx_admin_webauthn_challenge_expiry ON admin_webauthn_challenge USING btree (expires_at) WHERE (consumed_at IS NULL);

CREATE INDEX admin_challenge_initiator ON public.admin_webauthn_challenge(initiating_session_id)
  WHERE initiating_session_id IS NOT NULL;

CREATE TABLE admin_auth_event (
    id uuid DEFAULT uuid_generate_v4() NOT NULL,
    user_id uuid NOT NULL,
    credential_id uuid,
    session_id uuid,
    event_type text NOT NULL,
    created_at timestamp with time zone DEFAULT clock_timestamp() NOT NULL,
    CONSTRAINT admin_auth_event_event_type_check CHECK ((event_type = ANY (ARRAY['bootstrap_issued'::text, 'bootstrap_registered'::text, 'login_succeeded'::text, 'credential_added'::text, 'credential_renamed'::text, 'credential_revoked'::text, 'session_revoked'::text, 'other_sessions_revoked'::text, 'logout'::text]))),
    CONSTRAINT admin_auth_event_pkey PRIMARY KEY (id),
    CONSTRAINT admin_auth_event_credential_id_fkey FOREIGN KEY (credential_id) REFERENCES admin_webauthn_credential(id) ON DELETE SET NULL,
    CONSTRAINT admin_auth_event_session_id_fkey FOREIGN KEY (session_id) REFERENCES admin_session(id) ON DELETE SET NULL,
    CONSTRAINT admin_auth_event_user_id_fkey FOREIGN KEY (user_id) REFERENCES user_account(user_id) ON DELETE CASCADE
);

CREATE INDEX idx_admin_auth_event_created ON admin_auth_event USING btree (created_at, id);

CREATE INDEX idx_admin_auth_event_user ON admin_auth_event USING btree (user_id, created_at DESC, id DESC);

CREATE INDEX idx_outbox_event_claim ON outbox_event (available_at, created_at, id) WHERE status IN ('pending', 'processing');

CREATE INDEX idx_user_account_role_created ON user_account (role, created_at DESC, user_id DESC) WHERE deleted_at IS NULL;

CREATE INDEX idx_user_account_banned_by ON user_account (banned_by) WHERE banned_by IS NOT NULL;

CREATE INDEX idx_user_trait_trait_id ON user_trait (trait_id, user_id);

CREATE INDEX idx_user_photo_user_id ON user_photo (user_id, id);

CREATE INDEX idx_photo_upload_request_photo_id ON photo_upload_request (photo_id) WHERE photo_id IS NOT NULL;

CREATE INDEX idx_content_moderation_reviewed_by ON content_moderation_case (reviewed_by) WHERE reviewed_by IS NOT NULL;

CREATE INDEX idx_match_init_continuation_initiator ON match_init (continuation_initiator_id) WHERE continuation_initiator_id IS NOT NULL;

CREATE INDEX idx_outbox_event_resolved_by ON outbox_event (resolved_by) WHERE resolved_by IS NOT NULL;

CREATE INDEX idx_dsr_handled_by ON data_subject_request (handled_by) WHERE handled_by IS NOT NULL;

CREATE INDEX idx_admin_credential_owner ON admin_webauthn_credential (user_id);

CREATE INDEX idx_admin_session_owner ON admin_session (user_id);

CREATE INDEX idx_admin_session_credential ON admin_session (credential_id);

CREATE INDEX idx_admin_bootstrap_owner ON admin_webauthn_bootstrap (user_id);

CREATE INDEX idx_admin_challenge_owner ON admin_webauthn_challenge (user_id) WHERE user_id IS NOT NULL;

CREATE INDEX idx_admin_challenge_bootstrap ON admin_webauthn_challenge (bootstrap_id) WHERE bootstrap_id IS NOT NULL;

CREATE INDEX idx_admin_auth_event_credential ON admin_auth_event (credential_id) WHERE credential_id IS NOT NULL;

CREATE INDEX idx_admin_auth_event_session ON admin_auth_event (session_id) WHERE session_id IS NOT NULL;

-- Fonctions métier et guards transactionnels

-- BEGIN localization
CREATE TABLE IF NOT EXISTS trait_translation (
    trait_id uuid NOT NULL REFERENCES trait(id) ON DELETE CASCADE,
    language text NOT NULL CHECK (language IN ('fr','en','es','it')),
    name text NOT NULL CHECK (length(btrim(name)) > 0 AND octet_length(name) <= 100),
    PRIMARY KEY (trait_id, language)
);
CREATE TABLE IF NOT EXISTS profile_question_translation (
    question_id uuid NOT NULL REFERENCES profile_question(id) ON DELETE CASCADE,
    language text NOT NULL CHECK (language IN ('fr','en','es','it')),
    prompt text NOT NULL,
    CONSTRAINT profile_question_translation_prompt_check CHECK (char_length(prompt) BETWEEN 3 AND 1000),
    PRIMARY KEY (question_id, language)
);
CREATE TABLE IF NOT EXISTS subscription_plan_translation (
    plan_code text NOT NULL REFERENCES subscription_plan(code) ON DELETE CASCADE,
    language text NOT NULL CHECK (language IN ('fr','en','es','it')),
    display_name text NOT NULL,
    PRIMARY KEY (plan_code, language)
);
CREATE TABLE IF NOT EXISTS subscription_plan_feature_translation (
    plan_code text NOT NULL,
    feature_code text NOT NULL,
    language text NOT NULL CHECK (language IN ('fr','en','es','it')),
    display_name text NOT NULL,
    description text NOT NULL,
    PRIMARY KEY (plan_code, feature_code, language),
    FOREIGN KEY (plan_code, feature_code) REFERENCES subscription_plan_feature(plan_code, feature_code) ON DELETE CASCADE
);
-- END localization

-- BEGIN phone blocklist
-- Observations never overwrite operator decisions. Numbers are never stored in plaintext.
CREATE TABLE IF NOT EXISTS phone_blocklist_control (
    singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
    key_fingerprint text NOT NULL CHECK (key_fingerprint ~ '^[0-9a-f]{64}$')
);
CREATE TABLE IF NOT EXISTS phone_blocklist_entry (
    id uuid PRIMARY KEY,
    phone_hash text NOT NULL UNIQUE CHECK (phone_hash ~ '^[0-9a-f]{64}$'),
    phone_hint text NOT NULL CHECK (phone_hint ~ '^\+33……[0-9]{4}$'),
    decision text NOT NULL DEFAULT 'automatic' CHECK (decision IN ('automatic','block','allow')),
    decision_until timestamptz,
    version bigint NOT NULL DEFAULT 0 CHECK (version >= 0),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    CHECK ((decision='automatic' AND decision_until IS NULL) OR (decision<>'automatic' AND decision_until IS NOT NULL))
);
CREATE TABLE IF NOT EXISTS phone_blocklist_source (
    source text PRIMARY KEY CHECK (source IN ('castle','ip1')),
    last_attempt_at timestamptz,
    last_success_at timestamptz,
    last_error text CHECK (last_error ~ '^[a-z_]{1,64}$'),
    imported_count integer NOT NULL DEFAULT 0 CHECK (imported_count >= 0)
);
CREATE TABLE IF NOT EXISTS phone_blocklist_observation (
    entry_id uuid NOT NULL REFERENCES phone_blocklist_entry(id) ON DELETE CASCADE,
    source text NOT NULL REFERENCES phone_blocklist_source(source),
    last_seen_at timestamptz NOT NULL,
    imported_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (entry_id,source)
);
CREATE INDEX IF NOT EXISTS idx_phone_blocklist_observation_seen ON phone_blocklist_observation(last_seen_at);
CREATE INDEX IF NOT EXISTS idx_phone_blocklist_entry_created ON phone_blocklist_entry(created_at,id);

-- Dedicated sync credentials can only import observations, never change exceptions or read accounts.
DO $$ BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='histae_phone_sync') THEN
        GRANT SELECT ON phone_blocklist_control,phone_blocklist_entry,phone_blocklist_source,phone_blocklist_observation TO histae_phone_sync;
        GRANT INSERT (id,phone_hash,phone_hint) ON phone_blocklist_entry TO histae_phone_sync;
        GRANT INSERT,UPDATE ON phone_blocklist_observation TO histae_phone_sync;
        GRANT UPDATE ON phone_blocklist_source TO histae_phone_sync;
    END IF;
END $$;
-- END phone blocklist

-- BEGIN customer cases
CREATE TABLE IF NOT EXISTS data_request_message (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    request_id uuid NOT NULL REFERENCES data_subject_request(id) ON DELETE CASCADE,
    author text NOT NULL CHECK (author IN ('user', 'team')),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 2000),
    created_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX IF NOT EXISTS idx_data_request_message_page ON data_request_message(request_id, created_at DESC, id DESC);

CREATE TABLE IF NOT EXISTS assisted_data_export (
    request_id uuid PRIMARY KEY REFERENCES data_subject_request(id) ON DELETE CASCADE,
    id uuid NOT NULL UNIQUE DEFAULT gen_random_uuid(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_assisted_data_export_expiry ON assisted_data_export(expires_at);

CREATE TABLE IF NOT EXISTS erasure_receipt (
    user_id uuid PRIMARY KEY REFERENCES user_account(user_id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_erasure_receipt_expiry ON erasure_receipt(expires_at);

CREATE TABLE IF NOT EXISTS support_case (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid REFERENCES user_account(user_id) ON DELETE CASCADE,
    token_hash text UNIQUE,
    category text NOT NULL CHECK (category IN ('login', 'billing', 'appeal', 'privacy', 'other')),
    body text NOT NULL CHECK (char_length(body) BETWEEN 1 AND 2000),
    status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'in_progress', 'closed')),
    response text CHECK (response IS NULL OR char_length(response) BETWEEN 1 AND 2000),
    handled_by uuid REFERENCES user_account(user_id) ON DELETE SET NULL,
    created_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    updated_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    expires_at timestamptz NOT NULL DEFAULT (clock_timestamp() + interval '180 days'),
    CHECK ((user_id IS NULL) <> (token_hash IS NULL))
);
CREATE INDEX IF NOT EXISTS idx_support_case_user ON support_case(user_id, created_at DESC, id DESC);
CREATE INDEX IF NOT EXISTS idx_support_case_queue ON support_case(status, created_at, id);
CREATE INDEX IF NOT EXISTS idx_support_case_expiry ON support_case(expires_at);
CREATE INDEX IF NOT EXISTS idx_support_case_open_guest ON support_case(expires_at)
    WHERE user_id IS NULL AND status <> 'closed';
-- END customer cases

-- One opaque change token per affected account, independent of DLQ retention.
-- It is only compared for equality, never ordered or used for event replay.
CREATE TABLE public.realtime_loss (
  user_id uuid PRIMARY KEY REFERENCES public.user_account(user_id) ON DELETE CASCADE,
  revision uuid NOT NULL
);
REVOKE ALL ON public.realtime_loss FROM PUBLIC, histae_app, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT SELECT ON public.realtime_loss TO histae_app;

-- Publications et preuves de consentement
CREATE TABLE public.legal_publication (
    consent_type text PRIMARY KEY,
    document_version text NOT NULL CHECK (document_version <> ''),
    require_explicit boolean NOT NULL DEFAULT true,
    document_date date,
    review_reference text,
    CONSTRAINT legal_kind CHECK (
        consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                         'sensitive_data_consent','location_consent'))
);
REVOKE ALL ON public.legal_publication FROM PUBLIC, histae_app;
GRANT SELECT ON public.legal_publication TO histae_app;

-- A reserved legacy identifier is not a publication. Keep it even if the
-- last associated proof is later erased. Never infer an author or a date.
CREATE TABLE public.legal_publication_history (
  consent_type text NOT NULL,
  document_version text NOT NULL,
  previous_version text,
  document_date date,
  published_at timestamptz,
  published_by uuid REFERENCES public.user_account(user_id) ON DELETE SET NULL,
  review_reference text,
  PRIMARY KEY (consent_type, document_version),
  CONSTRAINT legal_history_shape CHECK (
    (published_at IS NULL AND previous_version IS NULL AND published_by IS NULL
        AND document_date IS NULL AND review_reference IS NULL)
    OR (published_at IS NOT NULL AND (previous_version IS NULL OR previous_version <> document_version)))
);
REVOKE ALL ON public.legal_publication_history FROM PUBLIC, histae_app, histae_outbox,
  histae_maintenance, histae_phone_sync;

-- A correction records an administrative event, never a new publication.
CREATE TABLE public.legal_review_reference_history (
  id uuid PRIMARY KEY DEFAULT uuidv7(),
  consent_type text NOT NULL REFERENCES public.legal_publication(consent_type),
  document_version text NOT NULL,
  previous_reference text,
  review_reference text NOT NULL,
  changed_by uuid REFERENCES public.user_account(user_id) ON DELETE SET NULL,
  changed_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  CHECK (review_reference IS DISTINCT FROM previous_reference)
);
REVOKE ALL ON public.legal_review_reference_history
  FROM PUBLIC, histae_app, histae_outbox, histae_maintenance, histae_phone_sync;

CREATE TABLE public.legal_mode_history (
  id uuid PRIMARY KEY DEFAULT uuidv7(),
  consent_type text NOT NULL REFERENCES public.legal_publication(consent_type),
  document_version text NOT NULL,
  previous_mode boolean NOT NULL,
  require_explicit boolean NOT NULL CHECK (require_explicit<>previous_mode),
  reason text NOT NULL CHECK (char_length(btrim(reason)) BETWEEN 3 AND 1000),
  changed_by uuid REFERENCES public.user_account(user_id) ON DELETE SET NULL,
  changed_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON public.legal_mode_history FROM PUBLIC,histae_app,histae_outbox,histae_maintenance,histae_phone_sync;

-- This is an allow-list of content, not a publication or a user confirmation.
CREATE TABLE public.legal_translation (
    consent_type text NOT NULL CHECK (consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement','sensitive_data_consent','location_consent')),
    document_version text NOT NULL CHECK (document_version COLLATE "C" ~ '^ed-[0-9a-f]{40}$'),
    document_language text NOT NULL CHECK (document_language IN ('fr','en','es','it')),
    document_url text NOT NULL UNIQUE CHECK (document_url = 'https://www.histae.com/' || document_language || '/legal/' || CASE consent_type WHEN 'terms_of_service_acceptance' THEN 'terms-of-use' WHEN 'privacy_notice_acknowledgement' THEN 'privacy-policy' WHEN 'sensitive_data_consent' THEN 'sensitive-data-consent' WHEN 'location_consent' THEN 'location-consent' END || '/' || document_version || '/'),
    document_sha256 text NOT NULL CHECK (document_sha256 COLLATE "C" ~ '^[0-9a-f]{64}$'),
    PRIMARY KEY (consent_type, document_version, document_language)
);
REVOKE ALL ON public.legal_translation FROM PUBLIC, histae_app, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT SELECT ON public.legal_translation TO histae_app;

CREATE TABLE public.legal_document (
  slug text PRIMARY KEY CHECK(slug ~ '^[a-z-]+$'),
  consent_type text UNIQUE,
  initial_version text NOT NULL,
  -- Only informational policies own this pointer. The existing consent catalogue
  -- remains authoritative, including its legacy version identifiers.
  policy_version text,
  CHECK ((consent_type IS NULL) = (policy_version IS NOT NULL))
);
CREATE TABLE public.legal_edition (
  slug text NOT NULL REFERENCES public.legal_document,
  version text NOT NULL,
  translations jsonb NOT NULL CHECK(public.legal_content_valid(translations,true)),
  published_by uuid,
  published_at timestamptz,
  review_reference text,
  document_date date,
  PRIMARY KEY(slug,version),
  CHECK (version=public.legal_content_version(slug,translations))
);

-- Références circulaires. Chaque édition appartient à un document qui
-- pointe lui-même vers ses éditions initiale et, le cas échéant, courante.
ALTER TABLE public.legal_document
  ADD FOREIGN KEY (slug, initial_version) REFERENCES public.legal_edition,
  ADD FOREIGN KEY (slug, policy_version) REFERENCES public.legal_edition;

CREATE TABLE public.legal_draft (
  slug text PRIMARY KEY REFERENCES public.legal_document,
  revision uuid NOT NULL DEFAULT gen_random_uuid(),
  base_version text,
  translations jsonb NOT NULL,
  in_review boolean NOT NULL,
  edited_by uuid NOT NULL,
  edited_at timestamptz NOT NULL DEFAULT clock_timestamp(),
  CHECK(public.legal_content_valid(translations,in_review))
);
REVOKE ALL ON public.legal_document,public.legal_edition,public.legal_draft
 FROM PUBLIC,histae_app,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT SELECT ON public.legal_document,public.legal_edition TO histae_app;

CREATE VIEW public.legal_current AS
 SELECT d.slug,d.consent_type,coalesce(d.policy_version,p.document_version) AS active_version,
   CASE WHEN left(p.document_version,3)='ed-' THEN p.document_version
        ELSE coalesce(d.policy_version,d.initial_version) END AS content_version
 FROM public.legal_document d LEFT JOIN public.legal_publication p USING(consent_type);
REVOKE ALL ON public.legal_current FROM PUBLIC,histae_app,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT SELECT ON public.legal_current TO histae_app;

CREATE TABLE public.histae_migration (
    version integer PRIMARY KEY,
    checksum text NOT NULL,
    applied_at timestamptz NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON public.histae_migration FROM PUBLIC, histae_app, histae_outbox,
    histae_maintenance, histae_phone_sync;

-- Workers have no default privileges. Keep these grants aligned with their
-- repository queries and leave account, credential and financial writes to the API.
GRANT SELECT (job_name, run_id, started_at, last_succeeded_at, status, finished_at),
  INSERT (job_name, run_id, status, started_at),
  UPDATE (run_id, status, started_at, finished_at, last_succeeded_at, duration_ms,
          processed_count, failed_count, batch_count, work_remaining, last_error_code, updated_at)
  ON maintenance_job_status TO histae_outbox, histae_maintenance;

GRANT SELECT (user_id, deleted_at, is_banned) ON user_account TO histae_outbox, histae_maintenance;
GRANT SELECT (blocker_id, blocked_id) ON user_block TO histae_outbox, histae_maintenance;
GRANT SELECT (id, user_id, type, payload, expires_at) ON notification TO histae_outbox, histae_maintenance;
GRANT SELECT (user_id, last_used_at, id, session_id) ON device_token TO histae_outbox, histae_maintenance;
GRANT SELECT (id, user_id, revoked_at, expires_at) ON refresh_token_family TO histae_outbox, histae_maintenance;
GRANT SELECT (id, user_id, status) ON data_subject_request TO histae_outbox, histae_maintenance;
GRANT SELECT (id, request_id, author) ON data_request_message TO histae_outbox, histae_maintenance;
GRANT SELECT ON user_notification_preference, match_notification_preference TO histae_outbox, histae_maintenance;
GRANT SELECT (id, user1_id, user2_id, status, expires_at) ON match_init TO histae_outbox, histae_maintenance;

GRANT SELECT (id, user_id, object_key, status, updated_at), UPDATE (status, updated_at), DELETE
  ON user_photo TO histae_outbox, histae_maintenance;
GRANT SELECT (photo_id), UPDATE (status, photo_id, updated_at)
  ON photo_upload_request TO histae_outbox, histae_maintenance;
GRANT INSERT (id, event_type, aggregate_id, payload) ON outbox_event TO histae_outbox, histae_maintenance;

-- Durable delivery, leases, retries and cleanup.
GRANT SELECT (id, event_type, aggregate_id, payload, status, attempts, available_at,
              locked_at, locked_by, created_at, processed_at, resolved_at),
  UPDATE (status, attempts, available_at, locked_at, locked_by, processed_at, last_error_code,
          dead_lettered_at, resolved_at, resolved_by, resolution_reason), DELETE
  ON outbox_event TO histae_outbox;
GRANT SELECT (request_id, user_id, step), UPDATE (step, updated_at) ON account_erasure TO histae_outbox;
GRANT SELECT (actor_id, target_id), DELETE ON swipe_decision TO histae_outbox;

-- SMS delivery can write an OTP digest, while reading it is reserved for verification.
GRANT SELECT (id, phone_hash, encrypted_phone, registration, language, challenge_id, expires_at, created_at),
  UPDATE (encrypted_phone) ON mobile_otp_request TO histae_outbox;
GRANT SELECT (id, phone_number_hash, idempotency_key, expires_at, settlement_deadline, language, channel,
              delivery_status, delivery_error_code, provider_transaction_id, provider_message_id,
              attempt_number, used, sent_at, failed_at),
  INSERT (id, phone_number_hash, otp_hash, idempotency_key, expires_at, settlement_deadline, language, channel),
  UPDATE (delivery_status, delivery_error_code, provider_transaction_id, provider_message_id, sent_at, failed_at, used)
  ON otp_verification TO histae_outbox;
GRANT SELECT (delivery_id, phone_hash, reserved_at), INSERT (delivery_id, phone_hash, reserved_at),
  UPDATE (reserved_at), DELETE ON sms_send_attempt TO histae_outbox;
GRANT SELECT (singleton, key_fingerprint) ON phone_blocklist_control TO histae_outbox;
GRANT SELECT (id, phone_hash, decision, decision_until) ON phone_blocklist_entry TO histae_outbox;
GRANT SELECT (entry_id, last_seen_at) ON phone_blocklist_observation TO histae_outbox;
GRANT SELECT (last_success_at) ON phone_blocklist_source TO histae_outbox;

-- Push requires device registrations and notification context.
GRANT SELECT (preferred_language, is_review_account, phone_number_hash) ON user_account TO histae_outbox;
GRANT SELECT (user_id, firstname) ON user_profile TO histae_outbox;
GRANT SELECT (token, language), DELETE ON device_token TO histae_outbox;
GRANT SELECT (read_at) ON notification TO histae_outbox;
GRANT SELECT (id, notification_id, device_id, session_id) ON notification_push_delivery TO histae_outbox;
GRANT SELECT (photo_reveal_version) ON match_init TO histae_outbox;
GRANT SELECT (match_id, user_id, continued, revealed) ON match_state TO histae_outbox;
GRANT SELECT (match_id, user_id, source, week_start) ON continuation_reservation TO histae_outbox;
GRANT SELECT (id, match_id, sender_id, read_at) ON chat_message TO histae_outbox;
GRANT SELECT (photo_id, status) ON content_moderation_case TO histae_outbox;

-- The outbox processes existing store notifications and verified subscriptions.
GRANT SELECT (id, user_id, google_account_id) ON billing_store_account TO histae_outbox;
GRANT SELECT (id, user_id, account_id, provider, environment, original_id, reference_encrypted,
              product_id, base_plan_id, transaction_id, billing_period, status, starts_at,
              expires_at, auto_renew, acknowledged, verified_at, next_check_at, superseded),
  INSERT (user_id, account_id, provider, original_id, reference_encrypted, environment, product_id,
          base_plan_id, transaction_id, billing_period, status, starts_at, expires_at, auto_renew,
          acknowledged, verified_at, next_check_at),
  UPDATE (reference_encrypted, product_id, base_plan_id, transaction_id, billing_period, status,
          starts_at, expires_at, auto_renew, acknowledged, verified_at, next_check_at, superseded)
  ON billing_store_subscription TO histae_outbox;
GRANT SELECT (id, provider, reference_encrypted, processed_at),
  UPDATE (processed_at, reference_encrypted) ON billing_store_notification TO histae_outbox;

-- Maintenance advances match deadlines, creates reminders and schedules reconciliation.
GRANT SELECT (purge_after), UPDATE (status, expires_at, purge_after), DELETE ON match_init TO histae_maintenance;
GRANT SELECT (match_id) ON chat_message TO histae_maintenance;
GRANT SELECT (id, match_id, created_at), UPDATE (match_id) ON user_report TO histae_maintenance;
GRANT SELECT (deduplication_key), INSERT (id, user_id, type, payload, deduplication_key, expires_at)
  ON notification TO histae_maintenance;
-- PostgreSQL row locks also require UPDATE on at least one column.
GRANT UPDATE (last_used_at) ON device_token TO histae_maintenance;
GRANT INSERT (id, notification_id, device_id, session_id) ON notification_push_delivery TO histae_maintenance;
GRANT SELECT (id) ON outbox_event TO histae_maintenance;
GRANT SELECT (user_id, idempotency_key, expires_at), DELETE ON photo_upload_request TO histae_maintenance;

-- @views

CREATE VIEW effective_user_subscription AS
SELECT * FROM effective_subscription_at(NULL, statement_timestamp());

-- Consent filtering stays inside the lateral candidate scan, before LIMIT.
CREATE VIEW public.discovery_mandatory_consent WITH (security_invoker=true) AS
  SELECT terms.user_id FROM public.user_consent terms
  JOIN public.user_consent notice USING(user_id)
  WHERE terms.consent_type='terms_of_service_acceptance' AND terms.granted AND terms.withdrawn_at IS NULL
    AND terms.document_version=(SELECT public.fct_legal_version('terms_of_service_acceptance'))
    AND notice.consent_type='privacy_notice_acknowledgement' AND notice.granted AND notice.withdrawn_at IS NULL
    AND notice.document_version=(SELECT public.fct_legal_version('privacy_notice_acknowledgement'));
REVOKE ALL ON public.discovery_mandatory_consent FROM PUBLIC,histae_app,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT SELECT ON public.discovery_mandatory_consent TO histae_app;
