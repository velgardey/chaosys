# Test an application you already own

Use a private test directory and local images that contain only synthetic data. You can inspect a project before installing Docker. Execution requires Linux, a local Docker Engine supporting isolated bridge gateways, Compose v2 and a matching worker image. Build the CLI and worker once from the same Chaosys checkout.

```sh
cargo install --path crates/cli --locked
sh scripts/build-cli.sh
```

## 1. Find a testable dependency

From the directory containing the application Compose file, run `chaosys discover`. To integrate discovery with another tool use `chaosys discover --json`.

- The version 1 graph lists services, container TCP ports, declared health checks, GET routes and dependency edges. `depends_on` records startup ordering. A variable name records a possible connection. Neither proves runtime traffic.
- `candidates` lists caller, variable, dependency and upstream port for supported HTTP tests. The list describes configuration eligibility only. Docker access and local image availability are checked later.
- If there are no candidates, read `isolation_blocker`. Prepare a separate minimal test Compose file with prebuilt local images and literal internal URLs. Leave the deployment file unchanged. Keep every service required by the selected workflow. Never copy credentials, production mounts or external endpoints.

See the [supported Compose subset](compose.md#compatibility-limits). The [discovery benchmark](discovery-benchmark.md) shows why a readable project can still require a test configuration.

## 2. Create a reviewed plan

Run `chaosys init --compose --guided` to select a connection, enter a safe GET path, and optionally add a JSON assertion and trace forwarding. Confirmation creates a new `chaosys.yaml`. Declining or cancelling leaves it unwritten. Existing plans are never overwritten.

For a repeatable alternative, use the names from your own graph. This example assumes the [storefront](../examples/storefront/compose.yaml) in a directory without a plan.

```sh
chaosys init --compose storefront PRICING_URL \
  --path /product --assert /price_cents 10000 --trace --seed 17
chaosys plan
```

The second assertion argument is JSON. Use `'"book"'` for a string. The draft checks HTTP 200 and applies the same expectation to every generated fault. Review the statuses, requests, paths and expected values before starting the lab. Use `--trace` only if the service forwards the incoming `x-chaosys-trace` header. Without that capability, omit the flag and use `chaosys run` for exploratory checks.

The optional unsigned 32-bit seed becomes `CHAOSYS_SEED` in the selected caller only. Your application must interpret it. In the storefront it selects SKU 17, which has eight units. Chaosys rejects collisions with an existing Compose setting. A fresh project resets container state between commands. Experiments within one command share that project. No database dumps or arbitrary setup commands are imported.

## 3. Verify more than one response

The [storefront plan](../examples/storefront/chaosys.yaml) checks stock before each product lookup. The stock dependency stays on its normal route while the pricing link receives the fault.

```yaml
steps:
  - {path: /stock, status: 200, field: /units, value: 8}
```

Put `steps` on an experiment. Every request group runs the same ordered GETs on the application origin before the final request during baseline, fault and recovery. Each step must meet its own HTTP status and JSON pointer equality. An optional experiment deadline applies to each GET individually. Only the final request carries the trace and earns route coverage. Steps require correlation and a final assertion. A phase can contain at most four total GETs including repetitions.

## 4. Run and inspect

```sh
chaosys doctor
chaosys test --json
chaosys report
```

Doctor checks the first baseline and upstream traffic. Test runs the full readiness gate and archives JSON and HTML. Exit 0 means the configured checks passed, 1 indicates a failure and 2 means incomplete evidence, an error or interruption. Use the live exit status in CI. If startup fails, an older run can remain the latest report.

The saved Compose binding selects the isolated runtime for `plan`, `doctor`, `run`, `test` and `check`. The caller, variable, upstream service and port must still match. For older plans without this binding, keep using `chaosys compose check` explicitly. Plain `chaosys init` retains its original native workflow.

## Reproduce the demonstration

Run `./storefront-demo.sh` from the Chaosys checkout with Python 3. It builds the worker and fixtures, checks the product price with fallback disabled and enabled, compares the reports and checks that removing a step invalidates a saved PASS. Temporary files and reports are discarded. Docker retains the images.
