# Live HTTP proxy benchmark

Run this optional integration test from the repository root with the [Compose prerequisites](compose.md), Docker BuildKit and access to Docker Hub.

```sh
cargo build --locked
sh scripts/build-cli.sh
python3 scripts/benchmark-http.py > benchmark.jsonl
```

The [runner](../scripts/benchmark-http.py) pins official base images by digest. It builds local `chaosys-bench-*:local` images, which Docker retains. Five independently developed HTTP servers run as reverse proxies under [minimal configurations](../examples/benchmark/start.sh). Each gets a fresh two-service Compose project with the same synthetic Node pricing service. There are no host mounts or published ports.

For each server, the script discovers the services and initializes a plan using `chaosys init --compose SERVER PRICING_URL --path /price --trace`. The server forwards the trace header without application instrumentation. The script runs the plan through `chaosys run` and checks that `chaosys inspect` reproduces the report. Standard output contains one JSON line per server including the image digest and report.

## Interpretation

The draft expects HTTP 200 throughout. Each injected 429, 500 and 503 should reach the client unchanged and produce a FAIL. A delayed response should take at least 750 ms and pass the status check. Every experiment must record one fault hit, a cleared lease and HTTP 200 before and after injection. The script expects each Chaosys run to exit 1 and exits zero only if all five servers meet those expectations.

These are controlled tests of one GET route and transparent error propagation. The failures demonstrate detection of a deliberate contract violation. Proxy behavior is intentional. The benchmark does not assess business logic, production readiness, throughput or typical latency.

## Observed results

In one Linux Docker run, all five proxies forwarded the injected errors, returned 200 for each healthy baseline and recovery, and recorded a cleared lease for every experiment. The table reports the single delayed request per proxy. These timings include the configured 750 ms injection and should not be used to rank proxies.

| Proxy | During the three status faults | Delayed GET | Recovered |
| --- | --- | --- | --- |
| NGINX | 429, 500, 503 | 763 ms | 4/4 |
| Caddy | 429, 500, 503 | 759 ms | 4/4 |
| HAProxy | 429, 500, 503 | 765 ms | 4/4 |
| Apache HTTP Server | 429, 500, 503 | 753 ms | 4/4 |
| Traefik | 429, 500, 503 | 758 ms | 4/4 |

The [static discovery benchmark](discovery-benchmark.md) uses a separate set of five application manifests. Those projects were inspected offline only.

## Extended contract

Run `python3 scripts/benchmark-http.py --extended` to also require a price of 10000 cents. In one Linux run, all five proxies completed all 12 experiments with one correlated hit per experiment and successful recovery. Each forwarded the eight HTTP errors. Three HTTP 200 replies per proxy violated the price contract through malformed JSON, an empty body or a missing field. The delayed response passed because this plan has no latency budget. The [monitoring exercise](monitoring.md) demonstrates a stricter deadline.

The two-service catalog check in `scripts/check-extended.py` runs after `scripts/check-compose.sh`. Its guided plan detected 12 missing prices behind HTTP 200 with the fallback off. The same 12 cases passed after the fallback was enabled. This fixed-price example does not justify using stale prices in production.
