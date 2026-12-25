SELECT n.nspname AS "schema!", c.relname AS "name!",
       array_agg(a.attname::text ORDER BY a.attnum) AS "columns!: Vec<String>"
FROM pg_class c
JOIN pg_namespace n ON n.oid = c.relnamespace
JOIN pg_attribute a
    ON a.attrelid = c.oid AND a.attnum > 0
    AND NOT a.attisdropped AND a.attgenerated = ''
WHERE n.nspname = 'ferrex' AND c.relkind = 'r'
  AND c.relpersistence = 'p' AND c.relname <> '_sqlx_migrations'
GROUP BY 1, 2
ORDER BY 1, 2
