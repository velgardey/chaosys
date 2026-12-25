# Measure quorum and service availability

The [Cluster controls workflow](https://github.com/velgardey/chaosys/actions/workflows/clusters.yml) runs two disposable labs. Download the `cluster-measurements` artifact to inspect the raw observations. Re-evaluate each file with a matching CLI.

```sh
chaosys verify quorum --json < quorum.json
chaosys verify pods --json < pods.json
```

A PASS means the lab reproduced an expected disruption and recovery, including control checks and cleanup. A FAIL means an observation differed. Malformed, missing or oversized input returns ERROR. Exit codes are 0, 1 and 2 respectively. These commands trust their input and cannot authenticate the source of a file.

## When can Sentinel authorize a failover?

From the repository root on Linux with Python 3, local Docker Compose v2 and the CLI installed, run

```sh
docker pull redis:7.4-alpine
python3 scripts/check-quorum.py > quorum.json && chaosys verify quorum < quorum.json
```

The fixture uses a Redis primary, a replica and three Sentinels on a private Docker network. Two Sentinels must agree. One observer queries CKQUORUM and checks the membership and threshold. At every stage a unique synthetic value must reach the replica.

| Phase | Usable Sentinels | Quorum | New value replicated |
| --- | ---: | --- | --- |
| Baseline | 3 | Yes | Yes |
| One peer stopped | 2 | Yes | Yes |
| Both peers stopped | 1 | No | Yes |
| Recovery | 3 | Yes | Yes |

This isolates loss of failover authorization from availability of the current primary. The primary stays online. Promotion, durability under primary loss and split-brain safety remain untested.

## What happens when service endpoints disappear?

Use **Run workflow** in Cluster controls. The collector requires a GitHub-hosted runner, a private kubeconfig and the disposable single-node kind context. It creates a unique namespace with a target Nginx Deployment, a separate healthy Nginx control and a Python client pod. Services use ClusterIP. The client uses fresh TCP connections, no automatic retries and up to 12 threads.

| Phase | Ready target endpoints | Required HTTP 200 responses | Distinct target pods |
| --- | ---: | ---: | ---: |
| Baseline | 3 | 120/120 | 3 |
| Reduced capacity | 2 | 120/120 | 2 |
| Full outage | 0 | 0/120 | 0 |
| Recovery | 3 | 120/120 | 3 |

The client checks the control before and after each batch. Unexpected HTTP statuses, unknown responders and endpoint changes during sampling invalidate the run. The outage requires connection failures. Samples start after endpoint convergence, so the lab measures steady windows. It cannot establish continuity during transitions, a maximum throughput, or tolerance of node and zone loss.

## Require a specific GET under a specific fault

In a normal application plan, set an explicit pair when the route and the fault must be exercised together.

```yaml
readiness:
  required_get_checks:
    - path: /catalog
      fault: http-503
    - path: /catalog
      fault: delay
```

The readiness gate checks correlated primary GET evidence with a business assertion and cleanup for each pair on the plan's selected dependency. A different route receiving the same fault cannot fill the gap. Missing coverage prevents PASS. Existing independent `required_paths` and `required_faults` lists retain their original meaning. A changed plan requires a reviewed regression baseline.
