# Interpreting resilience checks

These upstream examples inform how to read Chaosys results. None of the tools below is required to run the local checks.

## What did the caller receive?

[Schemathesis checks](https://github.com/schemathesis/schemathesis/blob/master/docs/reference/checks.md) separate status code conformance, response schema conformance and response time. In the [catalog fixture](../examples/catalog/chaosys.yaml), a 200 response can hide a missing price. Check the expected value of `/price_cents` during the outage and again after recovery. An exact value works with a fixed fixture but can reject a legitimate price change in a live catalog. It leaves other fields unchecked.

## How slow was each request?

[k6 thresholds](https://github.com/grafana/k6-docs/blob/main/docs/sources/k6/next/using-k6/thresholds.md) can fail a run on a percentile such as `p(95)<200`. With only a few requests per phase, use the Chaosys `max_ms` limit for each response. One slow sample can fail the experiment, so inspect the individual timings for scheduling noise. A pass provides too little evidence to estimate tail latency under load.

## Which failure reached the client?

[Toxiproxy toxics](https://github.com/Shopify/toxiproxy/blob/main/README.md#toxics) distinguish delayed traffic, a stalled stream and a peer reset. The [network fixtures](../examples/incidents/network.md) first observe a valid upstream reply, then require the client to observe the intended timeout or reset. This rules out an unavailable upstream as the explanation for the missing reply. Recovery on a fresh connection leaves existing connection pools untested.

## Which traffic was affected?

[Chaos Mesh NetworkChaos](https://github.com/chaos-mesh/website/blob/master/docs/simulate-network-chaos-on-kubernetes.md) can select workloads and traffic direction and emulate packet loss. The [local agent](../ARCHITECTURE.md) limits faults to requests routed to the simulator. This keeps host networking unchanged. A delayed HTTP response exercises the caller's deadline but says little about packet retransmission. Use an isolated caller because retries or unrelated traffic can inflate the simulator's hit count.
