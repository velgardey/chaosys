# Test an application you already own

Use a private test directory and local images that contain only synthetic data. You can inspect a project before installing Docker. Execution requires a local Docker Engine running Linux containers with isolated bridge gateway support, Compose v2 and a matching worker image. Use the [desktop bundle](install-desktop.md) or build the CLI and worker once from the same Chaosys checkout.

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

## Check invalid responses and deadlines

Run from a directory with a reviewed test Compose file and no existing plan. Replace the example caller, variable, route, price and deadline with your own contract.

```sh
chaosys init --compose storefront PRICING_URL --path /product \
  --extended --assert /price_cents 10000 --trace --max-ms 600
chaosys plan
chaosys test --json
```

The four default experiments remain available without `--extended`. The expanded set also exercises these cases.

| Fault | What the caller receives | Question to verify |
| --- | --- | --- |
| `http-404` | Not Found | Is an unavailable resource handled safely? |
| `http-408` | Request Timeout | Does the caller distinguish this response from a lost connection? |
| `http-409` | Conflict | Does the client handle a conflicting state? |
| `missing-fields` | HTTP 200 with `{}` | Does the caller detect a missing business field? |
| `http-502` | Bad Gateway | Can a failed upstream be handled safely? |
| `http-504` | Gateway Timeout | Does the caller handle a timeout response? |
| `malformed-json` | HTTP 200 and truncated JSON | Does a parser failure lose the expected value? |
| `empty-body` | HTTP 200 without a body | Does missing data become an incorrect success? |

A 504 is an immediate HTTP response. The delay experiment separately adds 750 ms before forwarding. Neither simulates a dropped TCP connection. All three response-body faults require JSON assertions even in manually edited plans. The CLI checks the application's final response. Only use `--trace` when the application forwards the trace header.

`--max-ms` accepts 1–2000 and sets a per-GET deadline on every generated experiment. Review that limit against your actual service objective. Reports warn about omitted HTTP faults and missing delay budgets. Use `readiness.required_faults` to make specific omissions block a release. An HTTP pass does not certify database recovery.

## Preview optional AI ordering

See [Foundry setup](foundry.md) for the interactive profile, reasoning controls and `chaosys setup --ai`. The following environment-only method is also available for compatible providers.

For a GPT-6 Luna deployment with a compatible HTTPS Chat Completions endpoint, set `CHAOSYS_AI_MODEL` to your deployment identifier. Append `--ai-preview --json` to a noninteractive Compose initialization command to inspect the request. Preview works without a credential, network access or plan creation.

Replace `--ai-preview` with `--ai` only after configuring `CHAOSYS_AI_URL` and `CHAOSYS_AI_KEY` securely. The model sees catalog IDs, graph counts, and whether tracing and assertions are enabled. It can prioritize a subset of existing fault IDs. The CLI retains the remaining experiments in their original relative order. Invalid rankings stop initialization. No model-generated shell commands, SQL, routes or expectations are accepted. Review the saved plan before running it.

## Start from two images

For a repository with no supported Compose file, choose a trusted local application image, its internal port, the name of its HTTP dependency variable ending in `_URL`, and a trusted upstream image and internal port. For example, if these images are present locally:

```sh
chaosys prepare catalog:local 48080 PRICING_URL pricing:local 48081
cd chaosys-lab
chaosys setup
chaosys plan
chaosys doctor
chaosys test
```

This creates a new directory and refuses to replace one. It ignores repository build scripts and credentials. Both images must listen on the specified ports and work with synthetic data on a private network. Review the generated configuration for missing runtime settings. The wizard offers an exploratory run. For readiness, supply a meaningful expected JSON value and confirm your app actually forwards `x-chaosys-trace` on the selected requests.

## Protect a repair

Run `chaosys regress --record` to execute the reviewed plan and pin its first passing result. Rebuild the local application image after changes. Use `chaosys regress --json` in subsequent runs. Exit 0 means the configured checks passed without detected coverage changes. Exit 1 indicates a failed contract and 2 indicates missing evidence, coverage drift or an execution error. The comparison covers experiment verdicts, discovered GET routes, discovery completeness and passing counts in imported suites. It cannot identify renamed tests with unchanged counts or generate application source tests.

Keep both `.chaosys/baseline.json` and `.chaosys/runs/<baseline_run_id>/report.json` in trusted private storage when moving between CI workspaces. The checksum catches accidental edits. Anyone with write access can replace both files. A changed plan requires review. To intentionally replace the baseline, move the old pin to a safe location and record a new passing run.

## Build two standalone Node services

From a fresh directory containing copies of `examples/compose/catalog.ts` and `pricing.ts`, with a local `node:24-alpine` image and matching Chaosys worker available, run

```sh
chaosys prepare --node catalog.ts 48080 PRICING_URL pricing.ts 48081 --build
cd chaosys-lab
chaosys init --compose --path /catalog --trace --assert /price_cents 10000
chaosys test
```

The sample loses the price during faults. Expect FAIL. Omit `--build` to review generated contexts and build instructions first. Use trusted standalone .js, .mjs or .ts files in the current directory, up to 4 MiB each. The app must listen on loopback and call the upstream through the specified environment variable. The dependency must listen on the container network. No package installation or external source files are included. Generated contexts and image tags persist locally.

## Verify a write by reading it back

From the repository root with the matching worker and local Node image available, run `python3 scripts/check-orders.py`. It builds the two example images, runs the defective and repaired checkouts, records a passing baseline and reintroduces the defect. All transactions use a disposable SQLite ledger.

To inspect the defective version after building the images, run

```sh
cd examples/orders
chaosys plan
chaosys test --allow-writes
chaosys report
```

Expect FAIL. The pricing outage triggers a retry. Checkout still returns 201 but the follow-up GET counts two charges. Change `DEDUPLICATE_RETRIES` to `'on'` in the example Compose file and rerun. Record the passing result with `chaosys regress --record --allow-writes`. Compare later with `chaosys regress --allow-writes`.

Adapt the [reviewed YAML](../examples/orders/chaosys.yaml) manually. Guided setup creates GET plans. Use one traced POST, PUT, PATCH or DELETE per phase with a synthetic JSON object up to 4096 bytes, a response assertion and a capture pointer. Each phase gets a fresh Idempotency-Key. The captured ID must be an unsigned integer or a short safe segment. The verification path ends in `/{id}` and is read immediately on the same application. There is no polling for eventual consistency. Choose a read that independently exposes persisted state. A receipt that repeats the original response cannot prove ledger correctness. Doctor and exploratory runs refuse write plans.
