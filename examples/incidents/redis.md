# Redis Cluster incidents

## A node fails to return during a rollout

Three Redis 7.4 primaries each own part of the keyspace. There are no replicas.
With full coverage required, losing one primary prevents even the surviving
primaries from serving keys in their own slots. This is a specific deployment
choice. A replicated cluster that can promote a standby may behave differently.

The lab writes keys tagged `{bar}`, `{test}` and `{foo}` in different slot
ranges. It stops redis3, waits for both remaining nodes to report
`cluster_state:fail` and checks for the actual `CLUSTERDOWN` reply on both
local reads. A missing key or unrelated transport error is insufficient.
It restarts redis3 with its original append-only data, waits for convergence
on all three nodes and checks the original values. The metric counts readable
keys on the two survivors. Expect **2 → 0 → 2**.

This reproduces the availability consequence of a node staying offline during
a rollout. It does not install a broken release or diagnose why a node failed.

## Cache expiry

An entry with a five-second TTL expires. The lab checks both GET and EXISTS,
then simulates a cache refill and reads the new value. Expect **1 → 0 → 1**
for key presence. Expiration itself is normal Redis behavior.

## Missed invalidation

A test price is initially $100 in both PostgreSQL and Redis. A committed
PostgreSQL update changes it to $125 without invalidating the cached value.
Both services still answer requests. The measured price discrepancy goes
from **0 → 2500 → 0 cents** after the fixture reloads the authoritative price.
This verifies the mismatch and explicit repair, with no background cache
repair or automatic application fallback assumed.
