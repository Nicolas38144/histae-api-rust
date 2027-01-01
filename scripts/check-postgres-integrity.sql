-- Preflight for 016 -> 017. Read only, one snapshot, counts only.
BEGIN READ ONLY;
SET LOCAL search_path = pg_catalog, public;
SELECT 'match_init' AS relation, count(*) AS anomalies FROM match_init
WHERE continuation_initiator_id NOT IN (user1_id, user2_id)
UNION ALL
SELECT 'match_state', count(*) FROM match_state s JOIN match_init m ON m.id=s.match_id
WHERE s.user_id NOT IN (m.user1_id, m.user2_id)
UNION ALL
SELECT 'chat_message', count(*) FROM chat_message c JOIN match_init m ON m.id=c.match_id
WHERE c.sender_id NOT IN (m.user1_id, m.user2_id)
UNION ALL
SELECT 'continuation_reservation', count(*) FROM continuation_reservation r JOIN match_init m ON m.id=r.match_id
WHERE r.user_id NOT IN (m.user1_id, m.user2_id)
UNION ALL
SELECT 'content_moderation_case', count(*) FROM content_moderation_case c
LEFT JOIN user_photo p ON p.id=c.photo_id
LEFT JOIN user_profile_answer a ON a.id=c.profile_answer_id
WHERE c.bio_user_id <> c.user_id OR p.user_id <> c.user_id OR a.user_id <> c.user_id
UNION ALL
SELECT 'photo_upload_request', count(*) FROM photo_upload_request r JOIN user_photo p ON p.id=r.photo_id
WHERE r.user_id <> p.user_id
UNION ALL
SELECT 'billing_store_subscription', count(*) FROM billing_store_subscription s JOIN billing_store_account a ON a.id=s.account_id
WHERE s.user_id IS NOT NULL AND s.user_id IS DISTINCT FROM a.user_id
UNION ALL
SELECT 'user_presence', count(*) FROM user_presence
WHERE (latitude IS NULL) <> (longitude IS NULL)
   OR latitude NOT BETWEEN -90 AND 90 OR longitude NOT BETWEEN -180 AND 180
   OR (is_location_fresh AND latitude IS NULL)
ORDER BY relation;
COMMIT;
