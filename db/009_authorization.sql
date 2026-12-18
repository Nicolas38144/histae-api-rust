-- No update of existing publications or proofs. 007's ON CONFLICT deliberately
-- omits require_explicit, so republication preserves the selected mode.
ALTER TABLE public.legal_publication ALTER COLUMN require_explicit SET DEFAULT true;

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

-- Discoverable login challenges have no account until the assertion is verified.
ALTER TABLE public.user_account ADD COLUMN admin_login_not_before timestamptz;
-- An additional registration cannot be transferred to another login.
ALTER TABLE public.admin_webauthn_challenge ADD COLUMN initiating_session_id uuid
  REFERENCES public.admin_session(id) ON DELETE CASCADE;
CREATE INDEX admin_challenge_initiator ON public.admin_webauthn_challenge(initiating_session_id)
  WHERE initiating_session_id IS NOT NULL;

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
