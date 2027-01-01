-- Run twice across a representative workload. No reset, DDL or user data.
BEGIN READ ONLY;
SET LOCAL search_path = pg_catalog;
SELECT statement_timestamp() AS captured_at, stats_reset, pg_postmaster_start_time() AS started_at
FROM pg_stat_database WHERE datname = current_database();

SELECT i.relname AS table_name, i.indexrelname AS index_name,
       pg_relation_size(i.indexrelid) AS bytes,
       x.indisunique AS unique_key, x.indisvalid AS valid,
       i.idx_scan, i.last_idx_scan, i.idx_tup_read, i.idx_tup_fetch,
       t.n_tup_ins, t.n_tup_upd, t.n_tup_del,
       pg_get_indexdef(i.indexrelid) AS definition
FROM pg_stat_user_indexes i
JOIN pg_index x ON x.indexrelid = i.indexrelid
JOIN pg_stat_user_tables t ON t.relid = i.relid
WHERE i.schemaname = 'public'
  AND i.relname IN ('match_init','photo_upload_request','user_presence','user_photo',
                    'user_profile_answer','billing_store_account','billing_store_subscription')
ORDER BY i.relname, i.indexrelname;
COMMIT;
