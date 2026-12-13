-- Creates each preloaded extension that the image has. Run once by the image's entrypoint.
DO $$
DECLARE
    ext text;
BEGIN
    FOREACH ext IN ARRAY ARRAY['pg_stat_statements', 'pg_cron'] LOOP
        IF EXISTS (SELECT 1 FROM pg_available_extensions WHERE name = ext) THEN
            EXECUTE format('CREATE EXTENSION IF NOT EXISTS %I', ext);
        END IF;
    END LOOP;
END
$$;
