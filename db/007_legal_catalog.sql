-- Import the last effective catalogue inside the same transaction as the ledger.
-- Never infer an approved edition from an individual user's consent.
LOCK TABLE public.legal_publication IN ACCESS EXCLUSIVE MODE;
ALTER TABLE public.legal_publication ADD COLUMN review_reference text;
ALTER TABLE public.legal_publication_history ADD COLUMN review_reference text;
DO $$
DECLARE
  snapshot jsonb := nullif(current_setting('histae.legal_import', true), '')::jsonb;
  item record;
  existing public.legal_publication%ROWTYPE;
  kinds constant text[] := ARRAY['terms_of_service_acceptance','privacy_notice_acknowledgement',
                                   'sensitive_data_consent','location_consent'];
  seen text[] := '{}';
BEGIN
  IF snapshot IS NULL THEN
    IF EXISTS (SELECT FROM public.legal_publication WHERE NOT managed)
       OR (EXISTS (SELECT FROM public.user_consent) AND (SELECT count(*) FROM public.legal_publication) <> 4) THEN
      RAISE EXCEPTION 'Missing legal snapshot. Run db-migrate --legal-import with the previous catalogue';
    END IF;
  ELSE
    IF jsonb_typeof(snapshot->'documents') IS DISTINCT FROM 'array' OR EXISTS (
        SELECT FROM jsonb_array_elements(snapshot->'documents') d
        WHERE NOT d ? 'document_date' OR jsonb_typeof(d->'required_document_version') IS DISTINCT FROM 'string'
          OR jsonb_typeof(d->'document_date') NOT IN ('null','string')) THEN
      RAISE EXCEPTION 'Invalid legal document metadata';
    END IF;
    FOR item IN SELECT * FROM jsonb_to_recordset(snapshot->'documents')
        AS d(consent_type text,required_document_version text,document_date text)
    LOOP
      IF item.consent_type IS NULL OR NOT item.consent_type=ANY(kinds)
          OR item.consent_type=ANY(seen) OR item.required_document_version IS NULL
          OR item.required_document_version COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
          OR (item.document_date IS NOT NULL AND (item.document_date !~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}$'
              OR item.document_date::date::text <> item.document_date)) THEN
        RAISE EXCEPTION 'Invalid legal snapshot';
      END IF;
      seen := array_append(seen,item.consent_type);
      SELECT * INTO existing FROM public.legal_publication WHERE consent_type=item.consent_type;
      IF FOUND AND (existing.document_version <> item.required_document_version
            OR (existing.managed AND existing.document_date IS DISTINCT FROM item.document_date::date)) THEN
        RAISE EXCEPTION 'Catalogue conflicts with existing publication';
      END IF;
      -- A global legacy review cannot attest a later dashboard publication.
      IF NOT coalesce(existing.managed,false) THEN
        INSERT INTO public.legal_publication(consent_type,document_version,document_date,review_reference)
        VALUES (item.consent_type,item.required_document_version,item.document_date::date,
                nullif(btrim(snapshot->>'review_reference'),''))
        ON CONFLICT (consent_type) DO UPDATE SET document_date=excluded.document_date,
                                               review_reference=excluded.review_reference;
      END IF;
    END LOOP;
    IF cardinality(seen) <> 4 THEN RAISE EXCEPTION 'Incomplete legal snapshot'; END IF;
  END IF;
END
$$;
ALTER TABLE public.legal_publication DROP COLUMN managed;
ALTER TABLE public.legal_publication ADD CONSTRAINT legal_kind CHECK (
  consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                   'sensitive_data_consent','location_consent'));
-- Reserve every identifier observed since 006, even after subsequent erasure.
INSERT INTO public.legal_publication_history(consent_type,document_version)
SELECT consent_type,document_version FROM public.user_consent
UNION SELECT consent_type,document_version FROM public.legal_publication
ON CONFLICT DO NOTHING;
-- Distinguish reservations from the first actual publication (no previous edition).
ALTER TABLE public.legal_publication_history DROP CONSTRAINT legal_publication_history_check;
ALTER TABLE public.legal_publication_history ADD CONSTRAINT legal_history_shape CHECK (
  (published_at IS NULL AND previous_version IS NULL AND published_by IS NULL
      AND document_date IS NULL AND review_reference IS NULL)
  OR (published_at IS NOT NULL AND (previous_version IS NULL OR previous_version <> document_version)));

DROP FUNCTION public.fct_legal_version(text,text);
DROP FUNCTION public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,text,date);
CREATE FUNCTION public.fct_legal_version(kind text) RETURNS text
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT document_version FROM public.legal_publication WHERE consent_type=kind
$$;
CREATE OR REPLACE FUNCTION public.fct_published_onboarding_current(actor uuid) RETURNS boolean
LANGUAGE sql STABLE SET search_path = pg_catalog, public, pg_temp AS $$
  SELECT (SELECT count(*)=2 FROM public.legal_publication p JOIN public.user_consent c
    USING (consent_type,document_version)
    WHERE c.user_id=actor AND c.granted AND c.withdrawn_at IS NULL
      AND p.consent_type IN ('terms_of_service_acceptance','privacy_notice_acknowledgement'))
    OR EXISTS (SELECT FROM public.user_account WHERE user_id=actor AND role <> 'user')
$$;
CREATE OR REPLACE FUNCTION public.fct_confirm_publication(kind text, edition text, confirmed boolean)
RETURNS boolean LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
BEGIN
  LOCK TABLE public.legal_publication IN SHARE MODE;
  RETURN confirmed IS NOT NULL AND EXISTS (SELECT FROM public.legal_publication
    WHERE consent_type=kind AND document_version=edition AND (confirmed OR NOT require_explicit));
END
$$;
CREATE FUNCTION public.fct_publish_legal_document(
  actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
  kind text, expected text, edition text, dated date, review text
) RETURNS text
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE
  session_row public.admin_session%ROWTYPE;
  current_edition text;
  checked_at timestamptz;
BEGIN
  IF kind IS NULL OR kind NOT IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                                  'sensitive_data_consent','location_consent')
     OR edition IS NULL OR edition COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$'
     OR (expected IS NOT NULL AND expected COLLATE "C" !~ '^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$')
     OR expected = edition OR review IS NULL OR char_length(review) NOT BETWEEN 1 AND 128
     OR review <> btrim(review) OR review ~ '[[:cntrl:]]'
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
  SELECT document_version INTO current_edition
    FROM public.legal_publication WHERE consent_type=kind;
  checked_at := clock_timestamp();
  IF LEAST(session_row.idle_expires_at,session_row.absolute_expires_at) <= checked_at THEN
    RETURN 'session_invalid';
  END IF;
  IF recent_ms IS NULL OR recent_ms <= 0 OR session_row.authenticated_at > checked_at
     OR extract(epoch FROM checked_at - session_row.authenticated_at)*1000 > recent_ms THEN
    RETURN 'reauthenticate';
  END IF;
  IF current_edition IS DISTINCT FROM expected THEN RETURN 'conflict'; END IF;
  IF EXISTS (SELECT FROM public.legal_publication_history
             WHERE consent_type=kind AND edition IN (previous_version,document_version))
     OR (current_edition IS NULL AND EXISTS (SELECT FROM public.user_consent
             WHERE consent_type=kind AND document_version=edition)) THEN
    RETURN 'reused';
  END IF;
  IF current_edition IS NULL THEN
    INSERT INTO public.legal_publication_history(consent_type,document_version)
      SELECT DISTINCT kind,c.document_version FROM public.user_consent c WHERE c.consent_type=kind
      ON CONFLICT DO NOTHING;
  END IF;
  INSERT INTO public.legal_publication_history
    (consent_type, previous_version, document_version, document_date, published_by, published_at, review_reference)
    VALUES (kind, expected, edition, dated, actor, checked_at, review);
  INSERT INTO public.legal_publication (consent_type, document_version, document_date, review_reference)
    VALUES (kind, edition, dated, review)
    ON CONFLICT (consent_type) DO UPDATE SET
      document_version=excluded.document_version, document_date=excluded.document_date, review_reference=excluded.review_reference;
  RETURN 'published';
END
$$;
REVOKE ALL ON FUNCTION public.fct_legal_version(text),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,date,text)
  FROM PUBLIC, histae_outbox, histae_maintenance, histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_legal_version(text),
  public.fct_publish_legal_document(uuid,uuid,uuid,bigint,text,text,text,date,text)
  TO histae_app;
