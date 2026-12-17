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
