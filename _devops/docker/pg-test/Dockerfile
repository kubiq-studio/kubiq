# A PostgreSQL server for the live suite: the official image of one major version, plus hypopg and
# pg_cron from the PGDG repository the image already names. Built by _devops/scripts/pg-matrix.sh.
#
# A package that the repository does not have for this version (or a repository that cannot be
# reached) is skipped. The server then starts without that extension, and the tests that need it
# take their "not available" path.
ARG PG_IMAGE=postgres
ARG PG_MAJOR=16
FROM ${PG_IMAGE}:${PG_MAJOR}

RUN set -eu; \
    apt-get update || echo "pg-test: the apt repositories cannot be reached"; \
    for pkg in "postgresql-${PG_MAJOR}-hypopg" "postgresql-${PG_MAJOR}-cron"; do \
        if apt-cache show "$pkg" >/dev/null 2>&1; then \
            apt-get install -y --no-install-recommends "$pkg"; \
        else \
            echo "pg-test: $pkg is not available: skipped"; \
        fi; \
    done; \
    rm -rf /var/lib/apt/lists/*; \
    libs=pg_stat_statements; \
    if [ -e "/usr/lib/postgresql/${PG_MAJOR}/lib/pg_cron.so" ]; then \
        libs="pg_cron,$libs"; \
        echo "cron.database_name = 'postgres'" >> /usr/share/postgresql/postgresql.conf.sample; \
    fi; \
    { echo "shared_preload_libraries = '$libs'"; echo "max_prepared_transactions = 10"; } \
        >> /usr/share/postgresql/postgresql.conf.sample; \
    mkdir -p /kubiq_ts; \
    chown postgres:postgres /kubiq_ts

# Runs once, at the first start: the preloaded extensions are created in the database `postgres`.
COPY init.sql /docker-entrypoint-initdb.d/kubiq-init.sql
