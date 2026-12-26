# Chaosys

Test what a backend returns when a dependency fails. The Rust CLI records a baseline, applies a short fault, repeats the request, clears the fault and verifies recovery. Choose the standalone simulator or an isolated Compose project with a real HTTP upstream.

## Get the desktop CLI

[Download instructions for macOS, Windows x64 and Linux x64](docs/install-desktop.md) · [Package builds](https://github.com/velgardey/chaosys/actions/workflows/packages.yml)

Run `chaosys lab` for a local simulator with no Docker dependency. To test a deployment, use Docker Desktop in Linux container mode or a local Linux Engine with Compose v2. The package includes the worker and a three-service storefront. Its first check catches a missing price behind HTTP 200. Enable the fallback in the included fixture to verify the repair.

## Get a recommended plan

In a trusted project directory, run **`chaosys`** in an interactive terminal or use **`chaosys start`**. Choose your [privacy level](docs/onboarding.md#privacy-first-start) before the scan begins. Press Enter to exit without scanning.

With a supported Compose project and a usable OpenAPI example, review a proposed dependency, GET, expected value and fault order together. Choose **s** to save or **r** to save and run in an isolated lab. The optional [Luna integration](docs/foundry.md) uses at most one approved request. The offline path needs no model configuration.

## Test multiple dependencies

With a supported Compose project and OpenAPI examples, use `chaosys suite advise --review` to draft missing checks locally. For optional [model assistance](docs/suites.md#draft-missing-checks), preview with `chaosys suite advise --ai-preview` and then use `chaosys suite advise --ai --review`. One approved request can prioritize several dependencies. Review and save the drafts you want before running anything.

Run `chaosys suite` for an offline review of your plans and missing HTTP dependencies. Add a plan for each connection you want to exercise, then use `chaosys suite run` to check them in separate disposable projects. A missing eligible connection prevents PASS. Try the [storefront walkthrough](docs/suites.md) to see how a pricing check can pass while a stock outage still breaks the application. Independent PostgreSQL and Redis controls are opt-in.

## Start with the interactive menu

Run `chaosys home` to inspect a project, search faults, configure AI or start a guided setup. Try `chaosys faults timeout` to filter the catalog. If a Compose file is missing or incompatible, setup can guide you through a separate two-image test fixture.

For optional [Azure Foundry assistance](docs/foundry.md), run `chaosys config ai` once. Review `chaosys config show` and `chaosys setup --ai-preview`, then run `chaosys setup --ai` to approve a request for a dependency, GET and fault order. The normal wizard works offline.

Try [database recovery exercises](docs/shop.md#transaction-failures-and-primary-outage) with `chaosys demo postgres` and `chaosys demo outage`. They run against disposable containers.

Use the [cluster controls](docs/clusters.md) to measure Redis Sentinel quorum and Kubernetes service availability, or require specific route and fault pairs in your application readiness checks.

## Understand a new repository

Run `chaosys analyze` offline for framework, database and workflow hints. Use `chaosys analyze --json` to inspect the local evidence. Review `chaosys analyze --ai-preview` before running `chaosys analyze --ai` for suggested invariants and fault priorities. The CLI recognizes [OpenAI and Azure deployment settings](docs/foundry.md). Analysis never starts an experiment.

For a project without containers, try [building two standalone Node services](docs/onboarding.md#build-two-standalone-node-services). For stateful checks, try [the checkout example](docs/onboarding.md#verify-a-write-by-reading-it-back). It exposes a duplicate charge hidden behind HTTP 201 and checks that a repair survives regression testing.

## Bring your own Compose application

Run `chaosys discover` in a project directory to see services, ports, declared health checks and possible dependency links. It works offline and explains when an isolated test requires a smaller fixture. For a [supported application](docs/compose.md#compatibility-limits), use the desktop bundle or build the worker once with `sh scripts/build-cli.sh` from this checkout. Then run these commands in your private test directory.

```sh
chaosys setup
chaosys plan
chaosys doctor
chaosys test
chaosys report
```

The wizard asks before saving and before running. If your repository lacks a supported Compose file, use [two prebuilt images](docs/onboarding.md#start-from-two-images) to generate an isolated fixture. Pin a passing test with `chaosys regress --record` and rerun it after code changes with `chaosys regress`.

Use [extended checks](docs/onboarding.md#check-invalid-responses-and-deadlines) for gateway failures, invalid response bodies and explicit latency limits. Reports list HTTP faults outside the selected plan. Optional [AI ordering](docs/onboarding.md#preview-optional-ai-ordering) preserves all checks and leaves execution under developer control.

Review every generated path before starting Docker. Use `chaosys run` to explore an app without trace forwarding. For a readiness decision, `chaosys test` requires both per-request traces and a business assertion. See the [onboarding guide](docs/onboarding.md) for noninteractive setup and CI.

Try `./storefront-demo.sh` on Linux with Rust 1.91.1, Docker Compose v2, BuildKit and Python 3. It checks stock while disrupting pricing, catches a missing price behind HTTP 200, and verifies the repair in a fresh project.

Try the [Grafana and Prometheus test](docs/monitoring.md) to see how a valid response can miss a deadline. See what Chaosys [discovered in five public projects](docs/discovery-benchmark.md) and [tested live with five HTTP servers](docs/benchmark-http.md).

## See a checkout fail even when HTTP looks right

Run `./shop-demo.sh` on Linux with Rust 1.91.1, Docker Engine and Compose v2. The CLI runs a faulty checkout and a corrected checkout against real PostgreSQL and Redis with a synthetic payment provider. It catches orphan charges, stale prices and duplicate payments by comparing HTTP receipts with orders, inventory and the provider ledger.

A paired PASS means the demonstration detected all three defects and verified the corrected example. Use `./shop-demo.sh fixed --json` to gate only the corrected flow. See the [shop guide](docs/shop.md) for the expected evidence, limitations and offline verification of your own business rules.

## Try the Compose demo

On Linux with Rust, Docker Engine, Compose v2 and Python 3, run `./compose-demo.sh`. This builds a two-service catalog and pricing example. The CLI detects missing prices behind HTTP 200 responses, verifies a corrected fallback, and compares the two runs.

See the [Compose guide](docs/compose.md) for supported project files and the [Linux packaging guide](docs/install.md) for a standalone CLI archive.

## First run

On Linux with Rust 1.91.1 or newer, install from this checkout. The build includes a Protocol Buffers compiler.

```sh
cargo install --path crates/cli --locked
chaosys lab
chaosys inspect delay
```

The lab starts a private agent and runs four HTTP controls on loopback. It needs a writable working directory and free TCP ports 47111 and 47112. It requires neither Docker nor AI. A successful lab confirms that the simulator and verification path work. It says nothing about your application yet.

For a Docker-only introduction, run `./workflow.sh` from the repository root. The first build downloads images and dependencies. The [catalog service](examples/catalog/app.ts) returns HTTP 200 even when it loses the product price. The script checks both a dependency outage and a delay exceeding the caller's deadline. Expect two failures with fallback disabled and two passes with fallback enabled. The script exits successfully only if both controls behave as expected.

## Test your own local application

1. Use a disposable test environment with synthetic data. Point one HTTP dependency in your test application at `http://127.0.0.1:47112/`. It must issue GET requests to that path and accept the plain text `healthy` on success. The simulator replaces that dependency. It cannot transparently intercept an existing service.
2. Run the application and CLI in the same network namespace. On a developer machine use native processes. Containers have separate loopback addresses by default. See the [shared namespace example](examples/catalog/compose.yaml) and [runner](workflow.sh).
3. Run `chaosys init` from the application directory. Check the generated `chaosys.yaml` before sending requests. Initialization never overwrites a plan.
4. Select a safe, read-only endpoint that actually exercises the dependency. Define what the user should see during degradation.

For example, the catalog should still show a $100 price during a pricing service outage.

```yaml
version: 1
target: http://127.0.0.1:48080/catalog
experiments:
  - id: pricing-outage
    fault: http-503
    baseline: 200
    during: 200
    requests: 2
    correlate: true
    field: /price_cents
    value: 10000
    max_ms: 1500
```

```sh
chaosys faults
chaosys plan
chaosys doctor
chaosys run pricing-outage
chaosys inspect pricing-outage
chaosys run --json
```

For a local reproduction of this example with Node 24, start `FALLBACK=on node examples/catalog/app.ts` in one terminal. In a second terminal change into `examples/catalog` and use the checked-in plan starting with `chaosys doctor`. Restart the app with `FALLBACK=off` to see the JSON checks fail. Stop the application with Ctrl+C.

## Decide whether the tested behavior is ready

From the catalog directory, with the Node app running, use the same commands you would use in CI.

```sh
chaosys discover
chaosys check
chaosys report --json
```

`discover` reads Compose service declarations and inline GET operations from a local OpenAPI 3 document (`openapi.yaml`, `openapi.yml` or `openapi.json`). It sends no requests. Review the inventory before choosing routes. Each experiment can set an absolute `path` such as `/catalog` to override the target path on the same host and port.

`check` runs the whole plan. A pass requires a business assertion in each experiment, successful baseline and recovery, confirmed cleanup and distinct evidence for each request under fault. With `correlate: true`, forward the incoming `x-chaosys-trace` header unchanged to the simulator in your test application, as in [the catalog](examples/catalog/app.ts). Retries with the same ID count once. Missing traces, simulator-only exercises and status-only checks cannot earn an application pass.

Optionally add a top-level policy to the plan. This example requires two existing test outputs in the working directory.

```yaml
readiness:
  required_paths: [/catalog]
  required_faults: [http-503, delay]
  require_all_gets: true
  evidence:
    - {name: suite.xml, format: junit, max_age_minutes: 30}
    - {name: load.json, format: k6, max_age_minutes: 30}
```

Paths and faults are counted independently. To require a particular pairing, write that experiment. With `require_all_gets`, missing, partial or uncovered OpenAPI GET inventory blocks a pass. The default reports uncovered routes without requiring them. Use explicit paths for concrete requests. Parameter templates are not expanded.

Generate JUnit XML and k6 JSON summaries with thresholds separately in the same trusted CI job. Chaosys reads regular files up to 4 MiB each and records counts and SHA-256 hashes. Modification time checks freshness only. A failed test or threshold fails the check. Missing, stale, malformed or skipped evidence prevents a pass. See [security](SECURITY.md) before sharing reports.

Each completed check writes JSON and printable HTML under `.chaosys/runs/<UUID>/`. Use `chaosys report UUID` to revisit one run or `chaosys compare UUID` to see which experiment verdicts changed since that run under the same plan. Comparison is informational. Gate CI on `chaosys check --json` directly. A startup error can leave the previous report as the latest.

### How discovery and execution work

- `init` reads the first local Compose YAML it finds. It lists service names and uses a single unambiguous, static, explicitly loopback-bound TCP port as a candidate. It cannot infer the protocol, business path or dependency graph. It does not resolve Compose variables or start services. Without a unique binding it generates **simulator controls**. Replace the target and expected statuses to test your own application.
- `doctor` checks the token, advertised capabilities, idle state and one request against the first baseline. It cannot prove the application uses the simulator until an experiment observes dependency traffic.
- `run` executes 1–12 experiments sequentially. Each phase makes 1–3 GET requests with a two-second timeout, no redirects, no automatic retries and a 256 KiB response limit. The agent supports `http-429`, `http-500`, `http-503` and `delay` (750 ms). Every lease expires independently within ten seconds.
- `baseline` is also the recovery status. Optional `field` and `value` specify a JSON Pointer and exact JSON equality in all phases. Optional `max_ms` bounds each measured response to 1–2000 ms. Choose IDs of 1–48 ASCII letters, digits, underscores or hyphens starting with a letter or digit.
- Without correlation, `run` requires at least as many simulator calls during the fault as the number of test requests. Use an isolated instance without other traffic. Counts alone cannot correlate background calls, retries or cached responses to a particular request.
- `inspect` reads the most recent `run` or `lab` report in this directory. Each run replaces `.chaosys-last.json` atomically. Capture `--json` in CI to retain history. Responses are summarized without saving their bodies. Targets and experiment IDs are visible. Interactive runs animate progress on stderr. CI, redirected output, `TERM=dumb` and `NO_COLOR` disable styling.

| Exit | Interpretation |
| --- | --- |
| 0 | The requested checks passed |
| 1 | A required expectation failed |
| 2 | Error, inconclusive evidence or cancellation |

A bad baseline prevents activation. Failed recovery or uncertain cleanup stops subsequent experiments. A confirmed failure can still be followed by another experiment if recovery succeeded. Inspect each result's verdict, hit count, samples and `cleared` status, especially on partial runs.

### Optional external agent and AI

Private agents are automatic. To keep the dependency available between runs, set a shared random `CHAOSYS_TOKEN` of at least 16 visible ASCII characters through your environment in both terminals. Start `chaosys agent` in a dedicated writable directory, then use `doctor` and `run` from the application directory. Unset the token and stop the external agent before using the private lab. See [security](SECURITY.md).

`chaosys suggest --json` optionally requests an ordered subset of the plan's fault IDs from an OpenAI-compatible chat completions deployment. Configure `CHAOSYS_AI_URL` (full HTTPS endpoint), `CHAOSYS_AI_MODEL` (deployment identifier) and `CHAOSYS_AI_KEY` (bearer credential) securely outside the repo. Only a generic ranking prompt and supported fault IDs form the model context. The CLI maps accepted IDs to experiments locally. Suggestions never modify the plan or execute it. Live compatibility with your deployment has not been verified.

For a GPT-6 Luna deployment, first inspect the request from a directory containing a reviewed `chaosys.yaml`. Replace the example name with your deployment identifier.

```sh
export CHAOSYS_AI_MODEL='my-luna-deployment'
chaosys suggest --preview --json
```

Preview constructs the request body offline without reading a key. If your deployment supports HTTPS Chat Completions with bearer authentication, provide the endpoint and key through your secret manager, then run `chaosys suggest --json`. Review the suggested IDs with `chaosys plan` before choosing a run. Ranking covers supported plan faults only. It cannot launch the shop, generate SQL or change verification rules.

## Reproduce PostgreSQL and Redis incidents

On Linux with Docker Compose v2, BuildKit, Bash and GNU timeout, run either command from the repository root.

```sh
./incidents.sh
./incidents.sh --json > report.json
```

The lab creates a private Compose project with PostgreSQL 17, three Redis 7.4 primaries and a Node 24 protocol probe. No host ports or external database credentials are needed. It exercises each condition in sequence and removes the project's containers, network and anonymous volumes on exit.

| Incident | Measured baseline → impact → recovery |
| --- | --- |
| [Blocked PostgreSQL migration](examples/incidents/postgres.md) | 0 → 2 → 0 waiting readers |
| Unique violation and rollback | 1 → 2 → 1 rows |
| Stalled synchronous replication | 0 → 1 → 0 waiting commits |
| [Redis primary offline during rollout](examples/incidents/redis.md) | 2 → 0 → 2 readable keys on surviving primaries |
| Redis expiry and refill | 1 → 0 → 1 cached entry |
| Missed invalidation | 0 → 2500 → 0 cents of stale pricing |
| [Withheld TCP replies](examples/incidents/network.md) | 2 → 0 → 2 successful protocol checks |
| TCP connection reset | 2 → 0 → 2 successful protocol checks |

**PASS means the lab reproduced the expected symptom and verified recovery.** A different observation returns FAIL (exit 1). Missing evidence or a fixture error prevents a successful run. Check the command exit status even when using JSON, since infrastructure failures can interrupt collection before a report exists. Logs go to stderr.

The Redis scenario models a failed rollout by leaving a node offline. It makes no software upgrade. The network cases use local relays on real service responses. These are isolated experiments, not a production monitoring service or a comprehensive incident catalogue.

## Payment retry example

Chaosys tests how a backend behaves when an operation succeeds but the caller loses confirmation. The first runnable experiment checks whether retrying a synthetic $100 payment charges the customer twice.

### Try it

Install Docker with Compose v2 and BuildKit. From this directory run

```sh
./demo.sh
```

The first build needs internet access for images and locked Rust dependencies. The script builds the Rust CLI and TypeScript services, checks that the CLI detects missing services, then runs the same experiment against two versions of the payment API. It removes its containers and internal network on exit. Docker retains the built images. No ports are published and no real payment provider is involved.

| Case | Provider records | CLI verdict | CLI exit |
| --- | --- | --- | --- |
| Services offline | Unavailable | ERROR | 2 |
| Faulty retry | Two $100 charges | FAIL | 1 |
| Corrected retry | One $100 charge | PASS | 0 |

**The first payment failure is intentional.** The script exits successfully only when all three controls behave as expected. Each payment report includes the order key and provider charge IDs.

## Why check the provider?

Both versions return HTTP 504 on the first attempt and HTTP 200 on retry. The CLI reads the provider's in-memory ledger after the 504 to confirm the payment already happened. It retries with the same order key and reads the ledger again.

The faulty API creates a fresh provider token on each attempt. The corrected API forwards the original key, so the provider returns the original charge. The two APIs have identical HTTP status sequences. Only the ledger reveals the duplicate.

## Run one case locally

With Node 24 and Rust 1.91.1, start these commands in three terminals from the repository root. Keep loopback ports 8080 and 8081 free before starting.

```sh
node examples/payments/provider.ts
```

```sh
MODE=faulty node examples/payments/payments.ts
```

```sh
cargo run --locked -- demo payments
cargo run --locked -- demo payments --json
```

Restart the payment API with `MODE=corrected` to compare. Stop both services with Ctrl+C to discard their state. Each run uses a new order key. The CLI treats unexpected responses or inconsistent evidence as errors.

## Payment demo scope

This prototype simulates lost confirmation in a controlled service. It exercises a sequential retry with a fixed amount. It does not establish crash durability, concurrent payment safety or real provider behavior. The payment fixture is independent of the local HTTP simulator.

See [architecture](ARCHITECTURE.md), [roadmap](ROADMAP.md), [security](SECURITY.md) and [developer checks](AGENTS.md).
