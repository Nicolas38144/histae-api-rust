-- Introduce editorial storage without changing any publication or user decision.
CREATE FUNCTION public.legal_content_version(slug text, body jsonb)
RETURNS text LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog AS $$
  SELECT 'ed-' || left(encode(sha256(convert_to(
    '[' || to_json(slug)::text || ',["fr","en","es","it"],[' ||
    string_agg('"' || encode(sha256(convert_to(body->>lang,'UTF8')), 'hex') || '"', ',' ORDER BY n)
    || ']]', 'UTF8')), 'hex'),40)
  FROM unnest(ARRAY['fr','en','es','it']) WITH ORDINALITY AS l(lang,n)
$$;
CREATE FUNCTION public.legal_content_valid(body jsonb, complete boolean)
RETURNS boolean LANGUAGE sql IMMUTABLE STRICT SET search_path=pg_catalog AS $$
 SELECT jsonb_typeof(body)='object' AND body ?& ARRAY['fr','en','es','it']
   AND NOT EXISTS (SELECT FROM jsonb_each(body) AS t(lang,txt)
      WHERE lang NOT IN ('fr','en','es','it') OR jsonb_typeof(txt)<>'string'
        OR octet_length(body->>lang)>65536 OR strpos(body->>lang,chr(13))>0
        OR (complete AND (body->>lang) !~ '^# [^[:space:]]'))
$$;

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
CREATE TRIGGER trg_immutable_content BEFORE UPDATE OR DELETE OR TRUNCATE
ON public.legal_edition FOR EACH STATEMENT EXECUTE FUNCTION public.fct_protect_translation();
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

DO $import$
DECLARE item jsonb;
BEGIN
  FOR item IN SELECT * FROM jsonb_array_elements($seed$__LEGAL_SEED__$seed$::jsonb) LOOP
    INSERT INTO public.legal_document VALUES
      (item->>'slug',item->>'consent_type',item->>'version',
       CASE WHEN item->>'consent_type' IS NULL THEN item->>'version' END);
    INSERT INTO public.legal_edition(slug,version,translations)
      VALUES(item->>'slug',item->>'version',item->'translations');
  END LOOP;
  IF (SELECT count(*) FROM public.legal_edition)<>6 OR EXISTS (
    SELECT FROM public.legal_translation t
    LEFT JOIN public.legal_document d USING(consent_type)
    LEFT JOIN public.legal_edition e ON e.slug=d.slug AND e.version=t.document_version
    WHERE e.slug IS NULL OR t.document_sha256 IS DISTINCT FROM
      encode(sha256(convert_to(e.translations->>t.document_language,'UTF8')),'hex')
  ) OR (SELECT count(*) FROM public.legal_translation)<>16 OR EXISTS (
    SELECT FROM public.legal_publication p JOIN public.legal_document d USING(consent_type)
    WHERE left(p.document_version,3)='ed-' AND p.document_version<>d.initial_version
  ) THEN RAISE EXCEPTION 'Missing or mismatched historical legal content'; END IF;
END
$import$;
ALTER TABLE public.legal_document
  ADD FOREIGN KEY (slug, initial_version) REFERENCES public.legal_edition,
  ADD FOREIGN KEY (slug, policy_version) REFERENCES public.legal_edition;

CREATE VIEW public.legal_current AS
 SELECT d.slug,d.consent_type,coalesce(d.policy_version,p.document_version) AS active_version,
   CASE WHEN left(p.document_version,3)='ed-' THEN p.document_version
        ELSE coalesce(d.policy_version,d.initial_version) END AS content_version
 FROM public.legal_document d LEFT JOIN public.legal_publication p USING(consent_type);
REVOKE ALL ON public.legal_current FROM PUBLIC,histae_app,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT SELECT ON public.legal_current TO histae_app;

CREATE FUNCTION public.fct_read_legal_editor(actor uuid, session_key uuid, credential_key uuid, doc text)
RETURNS jsonb LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
BEGIN
 IF public.fct_admin_guard(actor,session_key,credential_key,'superadmin',NULL)<>'ok' THEN RETURN NULL; END IF;
 RETURN (SELECT jsonb_build_object(
   'slug',c.slug,'consent_type',c.consent_type,'active_version',c.active_version,
   'content_version',c.content_version,'translations',e.translations,
   'draft',to_jsonb(d),
   'history',(SELECT jsonb_agg(jsonb_build_object('version',h.version,
     'published_at',h.published_at,'published_by',h.published_by,
     'document_date',h.document_date) ORDER BY h.published_at DESC NULLS LAST)
     FROM public.legal_edition h WHERE h.slug=c.slug))
   FROM public.legal_current c JOIN public.legal_edition e ON e.slug=c.slug AND e.version=c.content_version
   LEFT JOIN public.legal_draft d ON d.slug=c.slug WHERE c.slug=doc);
END
$$;

CREATE FUNCTION public.fct_edit_legal_content(actor uuid, session_key uuid, credential_key uuid, recent_ms bigint,
 doc text, expected text, draft_revision uuid, action text, body jsonb, review text, dated date)
RETURNS text LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,public,pg_temp AS $$
DECLARE
 auth_result text;
 current_row public.legal_current%ROWTYPE;
 draft public.legal_draft%ROWTYPE;
 edition text;
 outcome text;
BEGIN
 IF recent_ms IS NULL OR recent_ms<=0 OR action IS NULL OR action NOT IN ('save','review','publish','discard') THEN RETURN 'invalid'; END IF;
 auth_result:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
 IF auth_result<>'ok' THEN RETURN auth_result; END IF;
 PERFORM FROM public.legal_document WHERE slug=doc FOR UPDATE;
 IF NOT FOUND THEN RETURN 'invalid'; END IF;
 -- Serialize with the existing catalogue publication path, including first publication.
 LOCK TABLE public.legal_publication IN SHARE ROW EXCLUSIVE MODE;
 SELECT * INTO current_row FROM public.legal_current WHERE slug=doc;
 SELECT * INTO draft FROM public.legal_draft WHERE slug=doc;
 auth_result:=public.fct_admin_guard(actor,session_key,credential_key,'superadmin',recent_ms);
 IF auth_result<>'ok' THEN RETURN auth_result; END IF;
 IF current_row.active_version IS DISTINCT FROM expected OR draft.revision IS DISTINCT FROM draft_revision
   OR (action<>'discard' AND draft.revision IS NOT NULL AND draft.base_version IS DISTINCT FROM expected)
 THEN RETURN 'conflict'; END IF;
 IF action='discard' THEN
   DELETE FROM public.legal_draft WHERE slug=doc;
   RETURN 'updated';
 END IF;
 IF action IN ('save','review') THEN
   IF body IS NULL OR NOT public.legal_content_valid(body,action='review') THEN RETURN 'invalid'; END IF;
   INSERT INTO public.legal_draft(slug,base_version,translations,in_review,edited_by)
     VALUES(doc,expected,body,action='review',actor)
   ON CONFLICT (slug) DO UPDATE SET translations=excluded.translations,in_review=excluded.in_review,
     revision=gen_random_uuid(),edited_at=clock_timestamp(),edited_by=actor;
   RETURN 'updated';
 END IF;
 IF draft.revision IS NULL OR NOT draft.in_review OR body IS NOT NULL OR review IS NULL
   OR review<>btrim(review) OR review ~ '[[:cntrl:]]' OR char_length(review) NOT BETWEEN 1 AND 128
   OR (dated IS NOT NULL AND dated NOT BETWEEN DATE '0001-01-01' AND DATE '9999-12-31')
 THEN RETURN 'invalid'; END IF;
 edition:=public.legal_content_version(doc,draft.translations);
 IF EXISTS(SELECT FROM public.legal_edition WHERE slug=doc AND version=edition) THEN RETURN 'reused'; END IF;
 -- A failed catalogue operation must roll back both the texts and the allow-list.
 BEGIN
   INSERT INTO public.legal_edition VALUES(doc,edition,draft.translations,actor,clock_timestamp(),review,dated);
   IF current_row.consent_type IS NULL THEN
     UPDATE public.legal_document SET policy_version=edition WHERE slug=doc;
   ELSE
     INSERT INTO public.legal_translation
       SELECT current_row.consent_type,edition,lang,
         'https://www.histae.com/'||lang||'/legal/'||doc||'/'||edition||'/',
         encode(sha256(convert_to(content,'UTF8')),'hex')
       FROM jsonb_each_text(draft.translations) AS t(lang,content);
     outcome:=public.fct_publish_legal_document(actor,session_key,credential_key,recent_ms,
        current_row.consent_type,expected,edition,dated,review);
     IF outcome<>'published' THEN RAISE EXCEPTION USING ERRCODE='HL001'; END IF;
   END IF;
   DELETE FROM public.legal_draft WHERE slug=doc;
 EXCEPTION WHEN SQLSTATE 'HL001' THEN RETURN outcome;
 END;
 RETURN 'published';
END
$$;
REVOKE ALL ON FUNCTION public.fct_read_legal_editor(uuid,uuid,uuid,text),
 public.fct_edit_legal_content(uuid,uuid,uuid,bigint,text,text,uuid,text,jsonb,text,date)
 FROM PUBLIC,histae_outbox,histae_maintenance,histae_phone_sync;
GRANT EXECUTE ON FUNCTION public.fct_read_legal_editor(uuid,uuid,uuid,text),
 public.fct_edit_legal_content(uuid,uuid,uuid,bigint,text,text,uuid,text,jsonb,text,date) TO histae_app;
