-- Compare the application catalogue, independently of OIDs, physical column
-- positions, row counts, owners and extension-owned objects. PostgreSQL 18.
WITH relations AS (
 SELECT c.oid,c.relname,c.relkind FROM pg_class c
 WHERE c.relnamespace='public'::regnamespace AND c.relkind IN ('r','v','p','m')
   AND c.relname <> 'histae_migration'
   AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.classid='pg_class'::regclass
                   AND d.objid=c.oid AND d.deptype='e')
), objects(kind,definition) AS (
 SELECT 'columns', concat_ws('|',r.relname,a.attname,format_type(a.atttypid,a.atttypmod),
          a.attnotnull,a.attidentity,a.attgenerated,CASE pg_get_expr(d.adbin,d.adrelid)
            WHEN 'pg_catalog.gen_random_uuid()' THEN 'gen_random_uuid()'
            ELSE pg_get_expr(d.adbin,d.adrelid) END)
 FROM relations r JOIN pg_attribute a ON r.oid=a.attrelid
 LEFT JOIN pg_attrdef d ON d.adrelid=r.oid AND d.adnum=a.attnum
 WHERE a.attnum>0 AND NOT a.attisdropped
 UNION ALL SELECT 'constraints', concat_ws('|',r.relname,c.convalidated,pg_get_constraintdef(c.oid))
 FROM relations r JOIN pg_constraint c ON c.conrelid=r.oid
 UNION ALL SELECT 'indexes',concat_ws('|',i.indisvalid,pg_get_indexdef(i.indexrelid))
 FROM relations r JOIN pg_index i ON i.indrelid=r.oid
 UNION ALL SELECT 'functions',pg_get_functiondef(p.oid)
 FROM pg_proc p WHERE p.pronamespace='public'::regnamespace AND p.prokind = 'f'
   AND NOT EXISTS (SELECT FROM pg_depend d WHERE d.classid='pg_proc'::regclass
                   AND d.objid=p.oid AND d.deptype='e')
 UNION ALL SELECT 'triggers',concat_ws('|',t.tgenabled,pg_get_triggerdef(t.oid))
 FROM relations r JOIN pg_trigger t ON t.tgrelid=r.oid WHERE NOT t.tgisinternal
 UNION ALL SELECT 'views',pg_get_viewdef(oid) FROM relations WHERE relkind='v'
)
SELECT kind,encode(sha256(convert_to(string_agg(definition, E'\n' ORDER BY definition COLLATE "C"),'UTF8')),'hex')
FROM objects GROUP BY kind ORDER BY kind
