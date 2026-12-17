-- 005 publications remain configuration-bound until the first dashboard change.
ALTER TABLE public.legal_publication
  ADD COLUMN managed boolean NOT NULL DEFAULT false,
  ADD COLUMN document_date date;

-- A reserved legacy identifier is not a publication. Keep it even if the
-- last associated proof is later erased. Never infer an author or a date.
CREATE TABLE public.legal_publication_history (
  consent_type text NOT NULL,
  document_version text NOT NULL,
  previous_version text,
  document_date date,
  published_at timestamptz,
  published_by uuid REFERENCES public.user_account(user_id) ON DELETE SET NULL,
  PRIMARY KEY (consent_type, document_version),
  CHECK ((previous_version IS NULL AND published_at IS NULL AND published_by IS NULL AND document_date IS NULL)
      OR (previous_version IS NOT NULL AND published_at IS NOT NULL AND previous_version <> document_version))
);
REVOKE ALL ON public.legal_publication_history FROM PUBLIC, histae_app, histae_outbox,
  histae_maintenance, histae_phone_sync;
INSERT INTO public.legal_publication_history(consent_type, document_version)
SELECT consent_type, document_version FROM public.user_consent
UNION SELECT consent_type, document_version FROM public.legal_publication;

-- In hot queries use an uncorrelated scalar subquery (one evaluation per
-- statement, not per candidate). An explicitly null managed date stays null.
CREATE FUNCTION public.fct_legal_version(kind text, configured text) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT COALESCE((SELECT document_version FROM public.legal_publication
    WHERE consent_type = kind AND managed), configured)
$$;

-- The request guard already checked the initial configured versions. A
-- long-lived stream or an in-flight command must also see later publications.
CREATE FUNCTION public.fct_published_onboarding_current(actor uuid) RETURNS boolean
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT NOT EXISTS (
    SELECT FROM public.legal_publication p
    WHERE p.managed AND p.consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement')
      AND NOT EXISTS (SELECT FROM public.user_consent c WHERE c.user_id=actor
        AND c.consent_type=p.consent_type AND c.document_version=p.document_version
        AND c.granted AND c.withdrawn_at IS NULL)
  ) OR EXISTS (SELECT FROM public.user_account WHERE user_id=actor AND role <> 'user')
$$;

-- Writers read the effective version in the next READ COMMITTED statement.
CREATE FUNCTION public.fct_lock_publications() RETURNS void
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
  LOCK TABLE public.legal_publication IN SHARE MODE;
END
$$;

CREATE FUNCTION public.fct_publish_legal_document(
  actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
  kind text, configured text, expected text, edition text, dated date
) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  session_row public.admin_session%ROWTYPE;
  current_edition text;
  taken_over boolean;
  checked_at timestamptz;
  legacy text[];
BEGIN
  IF kind IS NULL OR kind NOT IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                                  'sensitive_data_consent','location_consent')
     OR edition IS NULL OR edition COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
     OR expected IS NULL OR expected COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
     OR configured IS NULL OR expected = edition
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
  SELECT document_version,managed INTO current_edition,taken_over
    FROM public.legal_publication WHERE consent_type=kind;
  IF (NOT coalesce(taken_over,false) AND configured <> expected)
     OR (current_edition IS NOT NULL AND current_edition <> expected) THEN
    RETURN 'conflict';
  END IF;
  IF EXISTS (SELECT FROM public.legal_publication_history
             WHERE consent_type=kind AND edition IN (previous_version, document_version)) THEN
    RETURN 'reused';
  END IF;
  -- Include legacy editions used between migration and first takeover.
  IF NOT coalesce(taken_over,false) THEN
    SELECT array_agg(DISTINCT c.document_version) INTO legacy
      FROM public.user_consent c WHERE c.consent_type=kind;
    IF edition = ANY(legacy) THEN RETURN 'reused'; END IF;
  END IF;
  checked_at := clock_timestamp();
  IF LEAST(session_row.idle_expires_at,session_row.absolute_expires_at) <= checked_at THEN
    RETURN 'session_invalid';
  END IF;
  IF recent_ms IS NULL OR recent_ms <= 0 OR session_row.authenticated_at > checked_at
     OR extract(epoch FROM checked_at - session_row.authenticated_at)*1000 > recent_ms THEN
    RETURN 'reauthenticate';
  END IF;
  IF legacy IS NOT NULL THEN
    INSERT INTO public.legal_publication_history(consent_type,document_version)
      SELECT kind,unnest(legacy) ON CONFLICT DO NOTHING;
  END IF;
  INSERT INTO public.legal_publication_history
    (consent_type, previous_version, document_version, document_date, published_by, published_at)
    VALUES (kind, expected, edition, dated, actor, checked_at);
  INSERT INTO public.legal_publication (consent_type, document_version, document_date, managed)
    VALUES (kind, edition, dated, true)
    ON CONFLICT (consent_type) DO UPDATE SET
      document_version=excluded.document_version, document_date=excluded.document_date, managed=true;
  RETURN 'published';
END
$$;
REVOKE ALL ON FUNCTION public.fct_legal_version(text,text),
  public.fct_lock_publications(), public.fct_published_onboarding_current(uuid),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,text,date)
  FROM PUBLIC, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_legal_version(text,text),
  public.fct_lock_publications(), public.fct_published_onboarding_current(uuid),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,text,date)
  TO histae_app;
