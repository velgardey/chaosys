# Does a rejected checkout still charge the customer?

Run `./shop-demo.sh` from a trusted checkout on Linux with Rust 1.91.1, local Docker Engine with BuildKit and isolated bridge gateways, and Compose v2. The first build needs registry access. The script builds the CLI and a Node 24 image, and caches PostgreSQL 17 and Redis 7.4 locally. Each mode gets a fresh four-container project. No credentials, AI endpoint or payment account are needed.

| Checkout | Trigger | Faulty result | Corrected result |
| --- | --- | --- | --- |
| lock | Inventory row held by a separate transaction | HTTP 503, one charge, no order | HTTP 503, no charge or order |
| recovery | Lock cleared | One normal sale | One normal sale |
| stale | Redis reports 7,500 cents | Receipt, order and charge all use the wrong price | All use the PostgreSQL price of 10,000 cents |
| retry | Provider records a charge and answers 504 once | Two attempts, two charges | Two attempts, one charge |
| final | Normal checkout | One normal sale | One normal sale |

The same status codes appear in both runs. Read the per-order facts to see what happened after the request. For example, the faulty retry returns HTTP 201 and commits a single order, yet the provider ledger records 20,000 cents. A status-only test would miss that defect.

## Choose a CI gate

```sh
./shop-demo.sh --json > comparison.json
target/debug/chaosys demo shop faulty --json  # expected exit 1
target/debug/chaosys demo shop fixed --json   # expected exit 0
target/debug/chaosys demo dependencies --json
```

The paired command passes when the expected defects appear and the corrected run passes. Use a single mode for its business verdict. Exit 2 indicates an execution, evidence or cleanup error. The dependency command probes four conditions without running checkouts. A PostgreSQL row lock blocks updates, while an ACCESS EXCLUSIVE table lock blocks an ordinary read. Redis serves either an incorrect cached price or a list where the client expects a string. The latter must produce a real WRONGTYPE reply. Each control checks the baseline, activation and recovery. Both database sessions and temporary Redis values have independent expiry. These controls run only inside the disposable lab. They do not test how your application handles those errors. Direct CLI commands require the local images prepared by the script.

## Verify your own observations offline

Export facts from an independent, read-only test observer. Use integer minor currency units and scope the query to the checkout being tested. This example supplies a duplicate charge.

```sh
printf '%s\n' '{"charge_count":2,"charged_cents":20000,"stock":9}' |
  target/debug/chaosys verify invariants examples/invariants/order.yaml --json
```

Expect exit 1. The [policy](../examples/invariants/order.yaml) uses version 1 with 1–64 uniquely named comparisons. Each rule compares one integer field against a constant using `eq`, `lte` or `gte`. Supply a flat JSON object with at most 128 signed 64-bit integer facts. Each input is limited to 64 KiB. All comparisons passing yields exit 0. A failed comparison takes precedence over missing facts. Missing facts alone give INCONCLUSIVE and invalid inputs give ERROR, both exit 2.

The verifier trusts the supplied facts. It cannot establish their origin, freshness or completeness. The shop uses [embedded policies](../crates/cli/src/lab/policies) and reads the ledger and SQL state separately from the checkout response.

## Limits

The provider keeps synthetic charges in memory and deliberately returns 504 for the retry order. This simulates an ambiguous acknowledgement at the application layer. It does not drop network packets. The corrected example holds a database lock across a provider call, which can reduce throughput. A crash between charging and committing still needs reconciliation. The examples cover sequential requests, one database instance and one cache instance. They give no assurance about failover, concurrent clients or other applications.

## Redis replication exercise

With the trusted `redis:7.4-alpine` image available locally, run `chaosys demo replication`. Chaosys creates an isolated primary and replica, confirms both read 100 cents, detaches the replica and updates the primary to 125. It verifies the stale 100-cent read, rejoins the replica, waits for the connected role and matching 125-cent reads, and removes the project. This exercises controlled divergence and convergence. It does not simulate a network partition, Redis Cluster quorum or automatic failover.

## Transaction failures and primary outage

Use a trusted disposable Docker engine with Compose v2 and preloaded `postgres:17-alpine` and `redis:7.4-alpine` images. These commands manage fresh projects and never target an existing database.

- `chaosys demo postgres` terminates an uncommitted writer, times out a statement after an update, and attempts a forbidden read-only write. It checks that stock remains at 10 after each failed transaction and drops to 9 after a valid commit.
- `chaosys demo outage` kills the disposable Redis primary, confirms a disconnected replica can read the last value and rejects writes, then restarts the original primary with its append-only log. The test checks automatic reconnection, preservation of the initial price and propagation of a new price. It does not promote a replica or verify quorum.

Use `--json` for machine-readable observations. The CI checks are `scripts/check-transactions.py` and `scripts/check-failover.py`. They verify the database symptoms and project cleanup. Application retry and consistency policies need their own workflows.
