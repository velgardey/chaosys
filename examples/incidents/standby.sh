# Run a second real PostgreSQL server in the disposable pg container. Local
# sockets keep replication access out of the network authentication rules.
standby_incident() {
    compose exec -T -u postgres pg sh -eu <<'STANDBY'
export PGUSER=chaosys PGDATABASE=chaosys PGCONNECT_TIMEOUT=2
dir=$(mktemp -d)
primary() { psql -XAtq -v ON_ERROR_STOP=1 -c "$1"; }
replica() { psql -XAtq -p 5433 -v ON_ERROR_STOP=1 -c "$1"; }

# Check a state transition, rather than sleeping for an assumed replication delay.
await_value() {
    for i in $(seq 1 60); do
        value=$("$1" "$2")
        if [ "$value" = "$3" ]; then return 0; fi
        sleep 0.1
    done
    echo "Expected $3, last observed '$value' for $2" >&2
    return 1
}

pg_basebackup -D "$dir" -R -X stream -c fast
pg_ctl -s -D "$dir" -l "$dir/server.log" -o "-p 5433 -c listen_addresses='' -c hot_standby=on" -w -t 15 start
cleanup() {
    replica 'SELECT pg_wal_replay_resume()' >/dev/null || true
    pg_ctl -s -D "$dir" -m fast -w -t 10 stop || exit 2
}
trap cleanup EXIT

await_value primary "SELECT count(*) FROM pg_stat_replication WHERE sync_state='sync' AND state='streaming'" 1
primary 'CREATE TABLE receipts(id int primary key)'
write() {
    PGAPPNAME=receipt_writer PGOPTIONS='-c synchronous_commit=remote_apply' \
        primary "INSERT INTO receipts VALUES ($1)"
}
waiters="SELECT count(*) FROM pg_stat_activity WHERE application_name='receipt_writer' AND wait_event='SyncRep'"
write 1
[ "$(replica 'SELECT count(*) FROM receipts')" = 1 ]
before=$(primary "$waiters")
replica 'SELECT pg_wal_replay_pause()' >/dev/null
await_value replica 'SELECT pg_get_wal_replay_pause_state()' paused
write 2 &
writer=$!
await_value primary "$waiters" 1
during=$(primary "$waiters")
# The write is locally committed, but acknowledgement waits for the standby.
[ "$(replica 'SELECT count(*) FROM receipts')" = 1 ]
replica 'SELECT pg_wal_replay_resume()' >/dev/null
wait "$writer"
write 3
[ "$(replica 'SELECT array_agg(id ORDER BY id) FROM receipts')" = '{1,2,3}' ]
after=$(primary "$waiters")
echo "$before $during $after"
STANDBY
}
