-- Used by the read-only deployment check and again under lock by db-migrate.
-- Only ordered version:checksum pairs are stable across installations.
WITH history AS (
    SELECT encode(sha256(convert_to(string_agg(version::text || ':' || checksum,
                  ',' ORDER BY version),'UTF8')),'hex') AS digest
    FROM public.histae_migration
    HAVING (SELECT array_agg(attname::text ORDER BY attnum) FROM pg_attribute
                   WHERE attrelid='public.histae_migration'::regclass
                     AND attnum>0 AND NOT attisdropped) = ARRAY['version','checksum','applied_at']
           AND NOT EXISTS (SELECT FROM pg_inherits WHERE inhparent='public.histae_migration'::regclass
                            OR inhrelid='public.histae_migration'::regclass)
           AND count(*)=count(checksum) AND count(*)=count(version)
           AND bool_and(checksum ~ '^[0-9a-f]{64}$')

)
SELECT CASE
    -- Historical 001,003..016 or consolidated 016.
    WHEN digest IN (
        'e0c68193711210241dac39c2738f47b253a9605dd82c8d2747eac2e7b8aa6898',
        '50ae934d1247487580dbea2f88656576f568f914cbb24358c453215d496b63e0'
    ) THEN 16
    -- Fresh 017 or either of the above upgraded to 017.
    WHEN digest IN (
        '91ac18100f9edc918ea2c4ac65211a4eb2c9644eb0e4e7ebabbb5b70be656356',
        '8d0a958cd8a34e6b9571e5d6b256caf224be744f92b962a17c4a16b74bd9d570',
        '3e6b42d9f292a7ff28c8a72386e7932997e655684787c9a842fe4ea9663bbbb5'
    ) THEN 17
    ELSE 0
END FROM history;
