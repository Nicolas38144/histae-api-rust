SELECT provider, count(*) AS subscriptions, count(DISTINCT user_id) FILTER(WHERE
starts_at<=clock_timestamp() AND expires_at>clock_timestamp() AND (status IN ('active',
'grace_period') OR (provider='google_play' AND status='canceled'))) AS active_accounts,
count(*) FILTER(WHERE NOT acknowledged AND user_id IS NOT NULL AND NOT superseded) AS unacknowledged,
max(verified_at) AS last_verified_at FROM billing_store_subscription GROUP BY provider
ORDER BY provider
