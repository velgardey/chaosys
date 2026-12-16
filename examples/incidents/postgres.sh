# Sourced by the incident runner.
incident_psql() {
    compose exec -T pg psql -X -qAt -v ON_ERROR_STOP=1 -U chaosys -d chaosys "$@"
}

postgres_wait_for() {
    local expected=$1 query=$2 result attempt
    for ((attempt = 0; attempt < 40; attempt++)); do
        result=$(incident_psql -c "$query") || return 1
        if [[ $result == "$expected" ]]; then
            return 0
        fi
        sleep 0.1
    done
    printf 'PostgreSQL expected %s, got %s\n' "$expected" "$result" >&2
    return 1
}

postgres_incidents() {
    local holder migration reader_one reader_two baseline during recovered transaction
    local blocked_readers="
        SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid
        WHERE a.application_name IN ('chaosys-reader-one', 'chaosys-reader-two')
          AND l.relation = 'incident_orders'::regclass
          AND l.mode = 'AccessShareLock' AND NOT l.granted
          AND EXISTS (
              SELECT 1 FROM pg_stat_activity m
              WHERE m.application_name = 'chaosys-migration'
                AND m.pid = ANY(pg_blocking_pids(a.pid))
          )"

    incident_psql <<'SQL' || return 1
CREATE TABLE IF NOT EXISTS incident_orders (id integer PRIMARY KEY);
TRUNCATE incident_orders;
ALTER TABLE incident_orders DROP COLUMN IF EXISTS note;
INSERT INTO incident_orders VALUES (1);
SQL

    baseline=$(incident_psql -c "$blocked_readers") || return 1
    [[ $baseline == 0 ]] || return 1
    incident_psql >/dev/null <<'SQL' &
SET application_name = 'chaosys-long-read';
BEGIN;
LOCK TABLE incident_orders IN ACCESS SHARE MODE;
SELECT pg_sleep(15);
COMMIT;
SQL
    holder=$!
    postgres_wait_for 1 "
        SELECT count(*) FROM pg_stat_activity
        WHERE application_name = 'chaosys-long-read' AND wait_event = 'PgSleep'" || return 1

    incident_psql >/dev/null <<'SQL' &
SET application_name = 'chaosys-migration';
SET statement_timeout = '20s';
ALTER TABLE incident_orders ADD COLUMN note text;
SQL
    migration=$!
    postgres_wait_for 1 "
        SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid
        WHERE a.application_name = 'chaosys-migration'
          AND l.relation = 'incident_orders'::regclass
          AND l.mode = 'AccessExclusiveLock' AND NOT l.granted
          AND EXISTS (
              SELECT 1 FROM pg_stat_activity h
              WHERE h.application_name = 'chaosys-long-read'
                AND h.pid = ANY(pg_blocking_pids(a.pid))
          )" || return 1

    incident_psql >/dev/null <<'SQL' &
SET application_name = 'chaosys-reader-one';
SET statement_timeout = '20s';
SELECT count(*) FROM incident_orders;
SQL
    reader_one=$!
    incident_psql >/dev/null <<'SQL' &
SET application_name = 'chaosys-reader-two';
SET statement_timeout = '20s';
SELECT count(*) FROM incident_orders;
SQL
    reader_two=$!
    postgres_wait_for 2 "$blocked_readers" || return 1
    during=$(incident_psql -c "$blocked_readers") || return 1
    [[ $during == 2 ]] || return 1

    wait "$holder" || return 1
    wait "$migration" || return 1
    wait "$reader_one" || return 1
    wait "$reader_two" || return 1
    recovered=$(incident_psql -c "$blocked_readers") || return 1
    [[ $recovered == 0 ]] || return 1
    emit postgres-lock "$baseline" "$during" "$recovered" || return 1

    baseline=$(incident_psql -c 'SELECT count(*) FROM incident_orders') || return 1
    transaction=$(incident_psql 2>/dev/null <<'SQL'
BEGIN;
INSERT INTO incident_orders (id) VALUES (2);
SELECT count(*) FROM incident_orders;
\set ON_ERROR_STOP off
INSERT INTO incident_orders (id) VALUES (1);
\echo :SQLSTATE
\set ON_ERROR_STOP on
ROLLBACK;
SQL
    ) || return 1
    [[ $transaction == $'2\n23505' ]] || return 1
    during=2
    recovered=$(incident_psql -c 'SELECT count(*) FROM incident_orders') || return 1
    [[ $baseline == 1 && $recovered == 1 ]] || return 1
    emit postgres-rollback "$baseline" "$during" "$recovered"
}
