#!/usr/bin/env bash
# The live PostgreSQL suite against several major versions, one Docker container per version.
#
#   pg-matrix.sh [--keep] [--no-base] [--cmd 'COMMAND']... [VERSION]...
#
# VERSION    a major version. Default: 13 14 15 16 17 18.
# --cmd      a shell command to run against each server, after the base's tests, in the current
#            directory. Repeatable.
# --no-base  skip the base's own tests (kubiq-db and kubiq-host), run only the --cmd commands.
# --keep     leave each container running after its tests, and print its URL.
#
# Each version gets the image _devops/docker/pg-test builds: the official postgres image with
# hypopg and pg_cron where the PGDG repository has them, pg_cron and pg_stat_statements preloaded,
# max_prepared_transactions = 10 and an empty tablespace directory. The container publishes 5432
# on a free loopback port. The commands see DBX_TEST_PG_URL and DBX_TEST_PG_TABLESPACE_DIR.
#
# PG_IMAGE overrides the base image name (default `postgres`), e.g. a registry mirror:
#   PG_IMAGE=mirror.gcr.io/library/postgres pg-matrix.sh 13 18
#
# Exits non-zero if any version fails.
set -euo pipefail

base_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
docker_dir="$base_root/_devops/docker/pg-test"
pg_image="${PG_IMAGE:-postgres}"

keep=0
run_base=1
cmds=()
versions=()
while [ $# -gt 0 ]; do
    case "$1" in
        --keep) keep=1 ;;
        --no-base) run_base=0 ;;
        --cmd) cmds+=("$2"); shift ;;
        --cmd=*) cmds+=("${1#--cmd=}") ;;
        -h|--help) sed -n '2,19p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'; exit 0 ;;
        -*) echo "pg-matrix: unknown option $1" >&2; exit 2 ;;
        *) versions+=("$1") ;;
    esac
    shift
done
[ ${#versions[@]} -gt 0 ] || versions=(13 14 15 16 17 18)

if [ "$run_base" = 1 ]; then
    manifest="$base_root/Cargo.toml"
    cmds=(
        "cargo test --manifest-path '$manifest' -p kubiq-db --features drivers --lib postgres -- --test-threads 4"
        "cargo test --manifest-path '$manifest' -p kubiq-host --lib postgres_advanced_mode_end_to_end"
        "${cmds[@]}"
    )
fi
[ ${#cmds[@]} -gt 0 ] || { echo "pg-matrix: nothing to run" >&2; exit 2; }

container=""
cleanup() {
    if [ -n "$container" ] && [ "$keep" = 0 ]; then
        docker rm -f "$container" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT INT TERM

declare -A result server extensions
for v in "${versions[@]}"; do
    echo "══ PostgreSQL $v"
    image="kubiq-pg-test:$v"
    if ! docker build -q --build-arg PG_IMAGE="$pg_image" --build-arg PG_MAJOR="$v" \
            -t "$image" "$docker_dir" >/dev/null; then
        result[$v]="fail (image build)"
        continue
    fi

    container="kubiq-pg-test-$v-$$"
    docker run -d --name "$container" -e POSTGRES_PASSWORD=pw -p 127.0.0.1::5432 "$image" >/dev/null
    ready=0
    for _ in $(seq 120); do
        if docker exec "$container" pg_isready -q -h 127.0.0.1 -U postgres; then ready=1; break; fi
        sleep 1
    done
    if [ "$ready" = 0 ]; then
        docker logs "$container" 2>&1 | tail -20
        result[$v]="fail (server did not start)"
        cleanup; container=""
        continue
    fi

    port="$(docker port "$container" 5432/tcp | head -n1 | sed 's/.*://')"
    export DBX_TEST_PG_URL="postgres://postgres:pw@127.0.0.1:$port/postgres?sslmode=disable"
    export DBX_TEST_PG_TABLESPACE_DIR=/kubiq_ts
    psql() { docker exec -u postgres "$container" psql -tAc "$1"; }
    server[$v]="$(psql 'SHOW server_version' | cut -d' ' -f1)"
    extensions[$v]="$(psql "SELECT string_agg(name, ',' ORDER BY name) FROM pg_available_extensions
        WHERE name IN ('hypopg', 'pg_cron', 'pg_stat_statements')")"
    echo "server ${server[$v]}, extensions: ${extensions[$v]:-none}"

    result[$v]=pass
    for cmd in "${cmds[@]}"; do
        echo "── $cmd"
        if ! bash -c "$cmd"; then
            result[$v]=fail
        fi
    done

    if [ "$keep" = 1 ]; then
        echo "kept: $container at $DBX_TEST_PG_URL"
    else
        cleanup
    fi
    container=""
done

status=0
echo
printf '%-8s %-10s %-40s %s\n' version server extensions result
for v in "${versions[@]}"; do
    printf '%-8s %-10s %-40s %s\n' "$v" "${server[$v]:--}" "${extensions[$v]:--}" "${result[$v]}"
    [ "${result[$v]}" = pass ] || status=1
done
exit "$status"
