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
CREATE FUNCTION public.fct_protect_translation() RETURNS trigger
LANGUAGE plpgsql SET search_path = pg_catalog AS $$
BEGIN
    RAISE EXCEPTION 'immutable legal translation';
END;
$$;
REVOKE ALL ON FUNCTION public.fct_protect_translation() FROM PUBLIC;
CREATE TRIGGER trg_immutable_translation BEFORE UPDATE OR DELETE OR TRUNCATE
ON public.legal_translation FOR EACH STATEMENT EXECUTE FUNCTION public.fct_protect_translation();

INSERT INTO public.legal_translation VALUES
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'fr', 'https://www.histae.com/fr/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', 'a61a9bfff4bada763f74799c12624c15d21e241343d91e70bf722fda6651bb1a'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'en', 'https://www.histae.com/en/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', '88b54cc982e6118c63987eb64dd75b8097f21acbb83e1251a82704346d428379'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'es', 'https://www.histae.com/es/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', 'f0c1be2a17faffc68f36a786bda33f22d61ed6bf06f254b676a0579cb670c4a8'),
    ('terms_of_service_acceptance', 'ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876', 'it', 'https://www.histae.com/it/legal/terms-of-use/ed-932e2fc8f914219d92ff19e3b3d37ad93a16b876/', '92adb5d810cefe4e0ed71a0eedf13c263976ceb9c249f195ff4362c4a1724117'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'fr', 'https://www.histae.com/fr/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '833dde3aadb4e79ed99aadbc01c2bfd619cbfb39bdf39fd2f18ad957a0136121'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'en', 'https://www.histae.com/en/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '0370279ff8f6048130a122ff01113a026f42430fcf75e41d549fbbc41002408d'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'es', 'https://www.histae.com/es/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '77a5a2b9fa1b421d01cbe901ff220a921033a8d18b13d373f5bb2383541c27aa'),
    ('privacy_notice_acknowledgement', 'ed-884966109fd0a33d732842622a37d189c094a28f', 'it', 'https://www.histae.com/it/legal/privacy-policy/ed-884966109fd0a33d732842622a37d189c094a28f/', '608866a1e22a3ef2023aac4e259a33465bb027269a63495e04e7b854649e0d4e'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'fr', 'https://www.histae.com/fr/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', '34aee4f88a103eb6424921b8421c9aa446c121244e220bc9ace7115e0fd9b087'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'en', 'https://www.histae.com/en/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', '8399d79ef5beca1e4ffdc53949c02a31138c020f6ca099526ca555264d1dd867'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'es', 'https://www.histae.com/es/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', 'a272b1942224d1955a3cf9d321e8daf1b42f0cd973e9ac14c56c76ef3f15c028'),
    ('sensitive_data_consent', 'ed-3da27a6240285fbd76f5dacad136aab4f8bd1535', 'it', 'https://www.histae.com/it/legal/sensitive-data-consent/ed-3da27a6240285fbd76f5dacad136aab4f8bd1535/', 'c774bf1c2c7916d3f298745afdb2f9f7f2ab5a2b0c3d35f3adb407d70dac6526'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'fr', 'https://www.histae.com/fr/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', '8b3ff67183c033f848cc94667f836edcaa42644960f29417af0fefaf46d50307'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'en', 'https://www.histae.com/en/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', 'fa780c2d1384937939bb530152613104164842d5f056e80844c26e79f64866b6'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'es', 'https://www.histae.com/es/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', 'f4552af5cdff5c9d65c120d2750e1fef3a303d2edec458f6fbb8aa6af57253d0'),
    ('location_consent', 'ed-6224d2733919d46d984f8eeecab06f7f7736b2ac', 'it', 'https://www.histae.com/it/legal/location-consent/ed-6224d2733919d46d984f8eeecab06f7f7736b2ac/', '554f3c5a3d255778a93d1957c821ef1f1ff700640c346cdd0448e1fe47e771e9');

-- Reject a collision rather than attaching a new digest to a historical edition.
DO $$
BEGIN
    IF EXISTS (SELECT FROM public.legal_translation t
        JOIN public.legal_publication_history h USING(consent_type,document_version)) THEN
        RAISE EXCEPTION 'archive version already in use';
    END IF;
END;
$$;

CREATE OR REPLACE FUNCTION public.fct_publish_legal_document(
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
  IF (SELECT count(*) FROM public.legal_translation t
      WHERE t.consent_type=kind AND t.document_version=edition) <> 4 THEN
    RETURN 'unknown_edition';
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
