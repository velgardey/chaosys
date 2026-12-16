# Initial engineering review

## Assessment

The three-crate workspace is a good foundation for a local, sequential resilience test runner. The strongest boundary is between observations and decisions. The core can evaluate recorded evidence without Docker, an agent or a model endpoint. A contributor can add an HTTP status effect by editing the catalog and testing its behavior. A database fault requires more design because its effects can survive the agent.

## Correctness findings addressed

| Finding | Change | Regression coverage |
| --- | --- | --- |
| A reported pass could contradict its own samples | The gate validates phase expectations again and treats empty plans as inconclusive | [Gate tests](../crates/core/src/gate.rs) |
| Saved history trusted a verdict even when results were missing | A typed archive checks plan size, unique experiment IDs, verdict consistency, correlated samples, cleanup and imported counts | [Readiness integration tests](../crates/cli/tests/check.rs) |
| An experiment could override the path while diagnostics displayed the plan default | The first baseline and single-experiment summaries use the effective target | [Route override test](../crates/cli/tests/check.rs) |
| A failed journal removal left a stale marker after clearing the in-memory fault | An idle clear retries removal. Mismatched active leases remain protected | [Agent tests](../crates/agent/src/tests.rs) |
| An interrupt during control RPCs could fall between signal subscriptions | One interrupt listener spans the run. Cleanup completes before the controller acts on cancellation | [Active-fault cancellation test](../scripts/check-terminal.py) |

The terminal test exercises cancellation during an active delay. It does not exhaustively schedule interrupts at every RPC boundary.

## Expansion priorities

1. **Persistent resource recovery.** The simulator's lease timer and restart behavior are sufficient for an in-memory response change. A database adapter needs an independently runnable compensating action, a durable record of the original state, explicit target authority and tests that kill the controller and agent at each transition. Keep the disposable Redis and PostgreSQL labs separate until those tests pass.
2. **Evidence identity.** Plan hashes make comparisons reproducible at the configuration level. The same plan can run against different binaries, datasets or external suites. Record the application revision and fixture identity before using comparisons to attribute regressions. A local report is editable and cannot authenticate its producer.
3. **Broader workloads.** The current HTTP contract uses bounded GETs, exact field equality and a single simulated upstream. Start with a second application-owned, read-only observation such as checking an order ledger after a retry. Add a shared interface only after both use cases establish which operations they need.
4. **Parallelism.** Fixed loopback ports and a single active lease deliberately serialize experiments. Before adding concurrency, isolate each run's endpoints and journal, then verify that one run cannot consume another run's traces or clear its fault.
5. **Maintenance.** The agent performs synchronous journal I/O while holding its state lock. Measure slow-storage behavior before supporting remote agents. Review the deprecated serde_yaml dependency and test any replacement against duplicate keys, aliases and existing plans. Keep dependency review separate from functional testing.

## What a passing run establishes

A pass applies to the configured routes, faults, assertions and observations. Required routes and required faults are checked independently. Explicitly enumerate each required pairing. The Redis rollout fixture stops a primary and observes loss of coverage. It does not perform a binary upgrade. A successful recovery in these isolated fixtures cannot establish behavior for a customer's topology or operating load.
