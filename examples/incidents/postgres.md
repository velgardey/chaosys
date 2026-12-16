# PostgreSQL incidents

The first two drills use a synthetic orders table in the disposable Compose PostgreSQL service.

## Blocked schema migration

A long transaction holds an access-share lock. An `ALTER TABLE` queues behind it for an access-exclusive lock, and two new app readers queue behind the migration. The runner queries `pg_locks` and `pg_blocking_pids` to verify both links in that chain. The long transaction commits after 15 seconds, and the runner requires the migration and both readers to finish successfully. The number of readers blocked by the migration goes from **0 → 2 → 0**.

## Failed transaction and rollback

An insert raises the row count from one to two inside a transaction. A second insert reuses the primary key of an existing order. The runner verifies PostgreSQL reports SQLSTATE `23505` and issues `ROLLBACK`. A fresh session then verifies the table has one row again. The row counts are **1 → 2 → 1**.

## Synchronous commit stalled by a standby

The runner takes a physical base backup and starts a second PostgreSQL process
on a different Unix socket port in the same disposable container. It waits for
a streaming synchronous standby. Only the test writer uses `remote_apply`.
The default local commit policy keeps administrative checks independent.

After confirming a baseline insert replicated, the fixture pauses WAL replay.
It starts another insert and checks `pg_stat_activity` for a writer waiting
on `SyncRep` while the standby still sees the old row count. It resumes replay,
waits for the writer, inserts a third row and checks that the standby contains
exactly IDs 1, 2 and 3. The waiting writer count is **0 → 1 → 0**.

This demonstrates why a healthy primary can have stalled commit acknowledgements.
It does not exercise physical host loss, failover or split brain. The secondary
server is stopped before the lab removes the disposable container.
