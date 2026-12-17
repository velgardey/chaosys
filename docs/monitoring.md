# When a valid response still misses the deadline

This opt-in test runs Grafana 11.6.3 and Prometheus 3.5.0 in a fresh Docker project. The [fixture](../examples/monitoring) provisions a single data source. Grafana's data source proxy calls the real Prometheus build information endpoint. Neither product's source code is changed.

## Run locally

From a trusted checkout on Linux with Rust 1.91.1, Python 3, Docker Engine, BuildKit and Compose v2, run the following commands. Allow Docker registry access and several GiB of free space.

```sh
cargo build --locked -p chaosys
sh scripts/build-cli.sh
python3 scripts/check-monitoring.py
```

The test uses pinned image digests and the local Docker socket. Grafana allows anonymous viewers on the container's loopback interface. No port is published. Use these versions and settings only for the disposable fixture. The script never needs an existing Grafana server or credentials. Images remain cached after the temporary project is removed.

## Read the evidence

The [plan](../examples/monitoring/chaosys.yaml) requires HTTP 200 and a JSON `status` of `success`. It applies a separate 600 ms limit in the delay experiment. That limit is an example service objective chosen for this exercise.

| Experiment | What Grafana returned in a correlated local run | Decision |
| --- | --- | --- |
| Prometheus route receives 503 | HTTP 503 with no valid JSON assertion | Availability requirement failed |
| Prometheus route delayed by 750 ms | HTTP 200 with the expected JSON after 755 ms | Deadline missed despite a correct body |

Both experiments recorded one correlated hit. After lease cleanup, both requests returned HTTP 200 with the expected JSON. The CLI returned exit 1, which would block a CI job requiring these guarantees. The wrapper returns zero only after verifying both intended failures and recovery. A failed baseline or missing evidence fails the wrapper.

To inspect the complete evidence after running the script, copy `compose.yaml` and `chaosys.yaml` from `examples/monitoring` into a private test directory. Run `chaosys test` there and inspect the HTML report at the printed path. Substitute a service objective appropriate to your own system before adopting this as a gate.

## Exercise the full HTTP catalog

Run `python3 scripts/check-monitoring.py --extended` after the same build steps. This generates a fresh plan with `chaosys init --compose --extended` and applies the same JSON assertion and 600 ms budget to the route.

In a local run, Grafana forwarded all eight injected error codes (404, 408, 409, 429, 500, 502, 503 and 504). Four other responses returned HTTP 200. One arrived after 755 ms, one contained malformed JSON, one had an empty body and one had valid JSON without the expected status field. The wrapper verified that Chaosys detected each violation, recorded exactly one correlated hit per experiment, cleared the fault and observed a valid response again.

## What this proves

A status-only check would have missed the second violation. The test shows how one failed dependency affects a real integration. It does not establish a defect in Grafana or Prometheus. The build information route avoids private data and does not exercise dashboard rendering, expensive queries, persistence, alert delivery or high availability.
