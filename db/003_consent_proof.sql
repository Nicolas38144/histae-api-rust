-- Legacy rows and legacy clients provide no attestation of what was displayed.
ALTER TABLE user_consent ADD COLUMN document_confirmed boolean NOT NULL DEFAULT false;
CREATE TABLE legal_publication (
    consent_type text PRIMARY KEY,
    document_version text NOT NULL CHECK (document_version <> '')
);
REVOKE ALL ON legal_publication FROM PUBLIC, histae_app;
GRANT SELECT ON legal_publication TO histae_app;

-- First explicit acceptance pins the edition. Only the migration owner can
-- subsequently change it. Lock the shared publication until the batch commits.
CREATE FUNCTION fct_confirm_publication(kind text, edition text, confirmed boolean) RETURNS boolean
LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, public, pg_temp AS $$
DECLARE current_edition text;
BEGIN
  IF kind NOT IN ('terms_of_service_acceptance','privacy_notice_acknowledgement',
                  'sensitive_data_consent','location_consent') THEN
    RETURN false;
  END IF;
  IF confirmed THEN
    INSERT INTO public.legal_publication VALUES(kind,edition) ON CONFLICT DO NOTHING;
  END IF;
  SELECT document_version INTO current_edition FROM public.legal_publication
    WHERE consent_type=kind FOR SHARE;
  RETURN CASE WHEN current_edition IS NULL THEN NOT confirmed ELSE current_edition=edition END;
END
$$;
REVOKE ALL ON FUNCTION fct_confirm_publication(text,text,boolean) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION fct_confirm_publication(text,text,boolean) TO histae_app;
