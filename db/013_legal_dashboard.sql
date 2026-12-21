-- Administrative metadata only. Never return the body of a private draft.
CREATE FUNCTION public.fct_legal_overview(actor uuid, session_key uuid, credential_key uuid)
RETURNS TABLE(item jsonb, kind text, active text, dated date, review text, explicit_mode boolean)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
  IF public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL) IS DISTINCT FROM 'ok'
    THEN RAISE EXCEPTION 'Administrative authorization required' USING ERRCODE='42501'; END IF;
  RETURN QUERY
  SELECT jsonb_build_object(
    'slug',c.slug,'consent_type',c.consent_type,'active_version',c.active_version,
    'content_version',c.content_version,
    'document_date',CASE WHEN c.consent_type IS NULL THEN e.document_date ELSE p.document_date END,
    'published_at',CASE WHEN c.consent_type IS NULL THEN e.published_at ELSE h.published_at END,
    'verified',coalesce(c.active_version=e.version AND
      e.version=public.legal_content_version(c.slug,e.translations) AND
      (c.consent_type IS NULL OR e.version=ANY(a.versions)),false),
    'draft_status',CASE WHEN d.revision IS NULL THEN 'none'
      WHEN d.base_version IS DISTINCT FROM c.active_version THEN 'stale'
      WHEN d.in_review THEN 'review' ELSE 'saved' END,
    'publishable_versions',ARRAY(
      SELECT v FROM unnest(a.versions) AS x(v)
      WHERE v IS DISTINCT FROM c.active_version AND NOT EXISTS (
        SELECT FROM public.legal_publication_history old
        WHERE old.consent_type=c.consent_type AND v IN (old.previous_version,old.document_version))
      AND (c.active_version IS NOT NULL OR NOT EXISTS (
        SELECT FROM public.user_consent u WHERE u.consent_type=c.consent_type AND u.document_version=v))
      ORDER BY v)),
    p.consent_type,p.document_version,p.document_date,p.review_reference,p.require_explicit
  FROM public.legal_current c
  LEFT JOIN public.legal_edition e ON e.slug=c.slug AND e.version=c.content_version
  LEFT JOIN public.legal_publication p ON p.consent_type=c.consent_type
  LEFT JOIN public.legal_publication_history h
    ON h.consent_type=c.consent_type AND h.document_version=c.active_version
  LEFT JOIN public.legal_draft d ON d.slug=c.slug
  CROSS JOIN LATERAL (
    SELECT ARRAY(
      SELECT t.document_version FROM public.legal_translation t
      JOIN public.legal_edition b ON b.slug=c.slug AND b.version=t.document_version
      WHERE t.consent_type=c.consent_type AND
        (t.document_version=c.active_version OR b.published_at IS NULL)
      GROUP BY t.document_version
      HAVING count(*)=4 AND bool_and(t.document_sha256=
        encode(sha256(convert_to(b.translations->>t.document_language,'UTF8')),'hex'))
    ) AS versions
  ) a ORDER BY c.slug;
END
$$;

-- Apply the document scope before pagination. Imported editions have no inferred date or author.
CREATE FUNCTION public.fct_legal_document_history(actor uuid, session_key uuid, credential_key uuid,
  doc text, section text, after_key text, page_size integer)
RETURNS TABLE(entry jsonb, sort_key text)
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE kind text;
BEGIN
  IF page_size IS NULL OR page_size NOT BETWEEN 1 AND 101 OR
    public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL) IS DISTINCT FROM 'ok'
    THEN RAISE EXCEPTION 'Administrative authorization required' USING ERRCODE='42501'; END IF;
  SELECT consent_type INTO STRICT kind FROM public.legal_document WHERE slug=doc;
  IF section='references' THEN
    RETURN QUERY SELECT to_jsonb(h),h.id::text FROM public.legal_review_reference_history h
      WHERE h.consent_type=kind AND (after_key IS NULL OR h.id<after_key::uuid)
      ORDER BY h.id DESC LIMIT page_size;
  ELSIF section='modes' THEN
    RETURN QUERY SELECT to_jsonb(h),h.id::text FROM public.legal_mode_history h
      WHERE h.consent_type=kind AND (after_key IS NULL OR h.id<after_key::uuid)
      ORDER BY h.id DESC LIMIT page_size;
  ELSIF section='publications' THEN
    RETURN QUERY SELECT to_jsonb(h),k.marker FROM public.legal_publication_history h
      CROSS JOIN LATERAL (SELECT to_char(h.published_at AT TIME ZONE 'UTC','YYYYMMDDHH24MISSUS')||':'||
        h.document_version AS marker) k
      WHERE h.consent_type=kind AND h.published_at IS NOT NULL
        AND (after_key IS NULL OR k.marker COLLATE "C"<after_key)
      ORDER BY k.marker COLLATE "C" DESC LIMIT page_size;
  ELSIF section='editions' THEN
    RETURN QUERY SELECT jsonb_build_object('slug',e.slug,'document_version',e.version,
      'published_at',coalesce(h.published_at,e.published_at),'published_by',coalesce(h.published_by,e.published_by),
      'review_reference',coalesce(h.review_reference,e.review_reference),
      'document_date',coalesce(h.document_date,e.document_date)),k.marker
      FROM public.legal_edition e LEFT JOIN public.legal_publication_history h
        ON h.consent_type=kind AND h.document_version=e.version
      CROSS JOIN LATERAL (SELECT coalesce(to_char(coalesce(h.published_at,e.published_at)
        AT TIME ZONE 'UTC','YYYYMMDDHH24MISSUS'),'00000000000000000000')||':'||e.version AS marker) k
      WHERE e.slug=doc AND (after_key IS NULL OR k.marker COLLATE "C"<after_key)
      ORDER BY k.marker COLLATE "C" DESC LIMIT page_size;
  ELSE
    RAISE EXCEPTION 'Invalid history section' USING ERRCODE='22023';
  END IF;
END
$$;
REVOKE ALL ON FUNCTION public.fct_legal_overview(uuid,uuid,uuid),
  public.fct_legal_document_history(uuid,uuid,uuid,text,text,text,integer)
  FROM PUBLIC,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_legal_overview(uuid,uuid,uuid),
  public.fct_legal_document_history(uuid,uuid,uuid,text,text,text,integer) TO histae_app;
