# Architecture

## Project workflow

```text
Compose file ── init ── chaosys.yaml ── validation ── CLI engine
                                                        │
                      ┌─────────────────────────────────┤
                      │                                 │
                application GET                    Tonic control
                      │                                 │
                local backend ── dependency GET ── local agent
                      │                                 │
                 HTTP samples                         hits
                      └────────── core verification ────┘
                                        │
                                  latest report
```

The Rust workspace separates three responsibilities.

| Package | Responsibility |
| --- | --- |
| [chaosys-core](crates/core/src) | Strict plans, the fault catalogue, offline decisions about measured evidence |
| [chaosys](crates/cli/src) | Command routing, terminal output, agent sessions, HTTP workloads, experiment scheduling, saved reports and optional AI planning |
| [chaosys-agent](crates/agent/src) | Tonic client and server, authentication, single-lease lifecycle, recovery journal and simulated HTTP dependency |

The plan parser accepts a small, versioned schema. Unknown fields and unsupported effects fail validation. Discovery uses static YAML so it can operate before Docker starts, at the cost of incomplete support for composed files and interpolated ports. Plans and run selection remain developer-controlled. The optional planner operates on known fault identifiers and never enters the execution path.

### Readiness and evidence

`discover` inventories local Compose services and OpenAPI GET routes through static inspection. Discovery is incomplete and its warnings describe scope. `check` runs the reviewed plan, assesses configured route and fault coverage, and saves JSON and HTML under `.chaosys/runs/<uuid>/`. `report` reads a saved run or the latest run. `compare` compares experiment verdicts with the latest run only when plan hashes match.

The readiness gate requires correlated observations, a business assertion and confirmed cleanup for coverage. Correlation depends on the application propagating the request identifier to the simulated dependency. Retries, caching and background traffic can make observations incomplete. Simulator-only checks cannot establish application readiness. Imported k6 and JUnit files are summarized as independent evidence, with freshness and size checks and a SHA-256 digest. Their contents and provenance are not independently verified. A passing gate covers only the configured checks and discovered scope.

See [design references](docs/design-references.md) for product design context.

### Lifecycle and recovery

Each run uses a separate agent process or an explicitly selected external agent. [The protobuf contract](crates/agent/proto/agent.proto) provides capabilities, activation, status and clear methods. There is no arbitrary command or target field. All operations affect one loopback HTTP simulator. The private process uses a per-session token and an open pipe to detect controller death. An external process can continue serving while the controller is offline.

The engine checks capabilities, collects a baseline, acquires a lease, samples the application, records hits, clears its lease, checks idle state and repeats the baseline. It attempts cleanup even if collecting the status fails. Ctrl+C during the active request triggers a clear and a recovery check. A failed or expired control operation cannot qualify as successful reproduction. Elapsed timings are measured observations and vary across runs.

The agent serializes state transitions, persists intent before activation and uses a monotonic timer for expiry. Only the corresponding lease can clear an active fault. An independent expiry task and request-time expiry checks bound the effect on **new** requests. A delayed response already in flight can finish after the lease ends. On restart the process discards the old marker and starts healthy because the simulated effect existed only in process memory. This technique cannot undo persistent changes to a real resource.

### Adding a fault

1. Register the ID, explanation and effect in [faults.rs](crates/core/src/faults.rs). The same catalogue drives CLI discovery, plan defaults, validation, AI input and agent capabilities.
2. For a new behavior, add an explicit effect variant and handle it in the simulator and the default expectation. Keep effect parameters bounded and avoid generic execution hooks.
3. Add positive and negative controls in the agent and core tests. Verify activation, baseline mismatch, missing evidence, interrupted execution and cleanup. Use the [catalog example](examples/catalog) for application-level assertions.

The sample catalog keeps the same HTTP status while varying the JSON response. This separates evidence that the fault occurred from evidence that application behavior remained acceptable. The older payments and database examples below use dedicated fixture runners. Their operations are deliberately outside the HTTP agent's authority.

## Payment fixture

The `chaosys demo payments` command uses Tokio and reqwest to exercise fixed local targets. The TypeScript example runs a payment API and a synthetic provider with an in-memory charge ledger. Docker Compose connects the demo components on an internal network.

1. The CLI submits an order to the payment API with an idempotency key.
2. The provider commits the charge. The payment API simulates lost confirmation by returning HTTP 504 on the first successful attempt for that order.
3. The CLI retries with the same order key and queries the provider ledger to verify the outcome. The faulty API generates a new provider token on every attempt, creating two charges. The corrected API reuses the order key as the provider token, keeping a single charge.

## Design decisions

The demo separates the CLI, payment API and provider into processes. A provider lookup after the 504 establishes the precondition for the retry. An additional lookup verifies that the original charge remains, IDs are distinct, amounts are correct and the retry refers to a recorded charge. Invalid or missing evidence results in an execution error. Only duplicate charges with valid evidence produce the demo's failure verdict.

The Rust core evaluates records without network access. Tokio and reqwest handle bounded HTTP requests in the CLI. The example uses Node's built-in TypeScript support and HTTP server. A fixed response after provider commit makes the uncertain outcome repeatable without Linux network privileges. A genuine connection interruption would exercise different client behavior.

## Dependency incident lab

The lab is separate from the payments example. The host runs `incidents.sh`
using a unique Compose project. Only the host needs Docker access. Resource
fixtures in `examples/incidents/` use the services' bundled clients to observe
lock queues, replication progress, slot coverage and data. The network probe
uses Node's TCP library to control just one connection at a time.

The boundary between the fixtures and Rust is one line per observation,
such as `postgres-lock 0 2 0`. The three unsigned counts represent baseline,
incident and recovery. Fixture checks establish that a specific event occurred,
such as a unique constraint violation with SQLSTATE 23505. The offline Rust
verifier checks the measurements against the catalogue, rejects missing or
duplicate IDs and reports detection and recovery separately. An input file
is a trust boundary. The verifier cannot establish provenance from counts
alone. Run the full lab for new evidence.

To add a case, implement one fixed-target fixture, document its causal
checks and limits, and emit one record. Register the metric and its three
expected values in `crates/core/src/incidents.rs`. Update the complete-run
fixtures in the core and CLI tests and test that failed recovery cannot pass.
Run the whole lab to check interactions and teardown. This keeps Docker and
service-specific tools out of the Rust verifier.

## Module boundaries for contributors

- [Agent client](crates/agent/src/client.rs) owns authenticated RPC requests. [Agent service](crates/agent/src/lib.rs) owns lease state, expiry and the HTTP effect. A new effect needs explicit execution semantics and independent recovery.
- [Experiment engine](crates/cli/src/engine.rs) coordinates the three phases. [Verification](crates/core/src/verification.rs) judges individual observations. [Gate](crates/core/src/gate.rs) evaluates plan coverage and the overall decision.
- [Readiness archives](crates/cli/src/archive.rs) define the versioned JSON schema consumed by [history](crates/cli/src/history.rs). Keep the compact [run report](crates/cli/src/run_report.rs) separate because an exploratory run can omit application evidence.
- [Payment verification](crates/core/src/payments.rs) checks provider records independently of the demo transport. Keep application-specific invariants out of general fault definitions.

See the [initial engineering review](docs/code-review.md) for remaining risks and suggested expansion tests.

## Isolated Compose execution

The [application map](crates/core/src/application.rs) records static hints and their provenance. The independent, stricter Compose parser decides which HTTP links are eligible. A service can appear in the map without being safe to launch. Keeping these parsers separate lets discovery describe files with mounts, build instructions or interpolation while execution rejects them.

The [onboarding CLI](crates/cli/src/onboarding.rs) pins the caller, environment key, upstream service and port in a version 1 plan. The host resolves this binding again before each run and rejects destination drift. An optional numeric seed is passed to the caller. A single selected link keeps the fault attributable while other services can serve control requests.

The interactive entry point in `start.rs` requests per-session scan scope before reading the project. `inventory.rs` budgets optional lexical source inspection after manifest and schema reads. `contract.rs` extracts selected synthetic example values locally. Project hints and indexed choices go through the advisor only with separate consent. The local and assisted paths share plan validation and the same Compose executor. An unsupported graph can receive advisory analysis without producing an executable draft.

The CLI inventory separates local file and schema evidence from its summary of counts and fixed labels. The advisor can choose local indexes and rank known faults. Analysis advice has no executor. The generated Node recipe builds snapshots of two selected files in separate contexts, without running repository build scripts.

A Compose write experiment uses one traced mutation per phase and a separate untraced GET to verify the captured resource. Its readback occupies the sample's single verification step. The engine requires both the write assertion and that step. A failed capture cannot pass. Reports retain the method and check outcomes. Write paths do not count toward static GET coverage.

For read workflows, ordered GET steps are evaluated before every final request. Only the final request carries its correlation ID. A successful control step cannot substitute for a missing fault hit. Hosts retain status, timing and assertion results without saving response bodies. The plan hash includes steps and binding, but does not establish image identity.

The static [planner](crates/core/src/compose.rs) constructs a fresh document from an allowlist. The original file is never submitted to Docker. The [host runner](crates/cli/src/compose/docker.rs) validates the generated document, checks local images, creates a unique project and starts a worker in the application's network namespace. The worker reads the plan from stdin and revalidates it before starting the private agent. Only the host can invoke Docker, read external evidence or archive reports.

The agent proxies GETs to one fixed service origin. It records the last 64 distinct successful unfaulted request IDs separately from the active lease's fault hits. For correlated plans the engine requires each healthy sample to have reached the upstream. A late response from the delay experiment cannot satisfy recovery. An application without trace forwarding can still use exploratory runs with aggregate evidence.

[Shopify Toxiproxy](https://github.com/Shopify/toxiproxy#toxics) offers TCP latency, timeouts and resets through a separate control API. It is a candidate for future protocol-independent connection tests. The initial HTTP path uses the existing agent because it needs HTTP status injection, per-request correlation and the existing expiry mechanism. No Toxiproxy service is required.

## Checkout lab and business rules

The [Docker runner](crates/cli/src/docker.rs) owns process timeouts, local socket selection, signals and teardown for both the HTTP Compose workflow and the [dependency lab](crates/cli/src/lab). Each workflow generates its own project document. The lab runs fixed commands inside disposable services. This avoids distributing database credentials and limits the supported topology to the bundled fixture.

The lab brackets each workload with dependency probes. The PostgreSQL adapter distinguishes row contention from table contention with a NOWAIT probe and a plain read with a short lock timeout. It verifies recovery with a rolled-back write. The Redis adapter uses a temporary cache entry, checks its TTL and falls back to the authoritative SQL price on a miss. A separate Redis control validates the exact list marker, type error and TTL before cleanup. Both adapters attempt cleanup even when the workload fails. A missing fault or incomplete recovery invalidates the experiment.

The [shop scenario](crates/cli/src/lab/shop.rs) selects checkouts and controls. Its [observer](crates/cli/src/lab/shop/evidence.rs) compares receipts with SQL and provider records, accounts for cumulative totals and measures inventory changes across orders. The [core evaluator](crates/core/src/invariants.rs) only compares integer facts with declared rules. The same evaluator accepts external facts through the offline CLI. Keeping acquisition separate lets applications own their read permissions while making decisions reproducible from the same facts and policy.

A single-mode verdict describes business outcomes. The paired verdict tests whether the fixture reproduced specific failures and verified their repairs. Neither contributes automatically to an application's readiness report.

## Guided planning boundary

The [advisor](crates/cli/src/advisor.rs) maps local candidates to bounded categories, validates the proposed indexes and passes defaults to the wizard. The [model client](crates/cli/src/suggest.rs) handles only bounded Chat Completions requests. User-level [configuration](crates/cli/src/ai_config.rs) separates the endpoint from plan files and resolves credentials only for live requests. Deterministic plan validation, local scope checks, confirmation and the existing execution engine remain authoritative.

## Cluster evidence

The [cluster controls](docs/clusters.md) separate collection from verification. Disposable lab scripts own Docker or Kubernetes operations, stabilization and teardown. The Rust CLI accepts bounded evidence on stdin and the core evaluates fixed four-phase protocols. No kubeconfig or Docker socket is required for replay. A lab result is distinct from the readiness of an application connected through Compose.

## Dependency suites

`cli/src/suite` loads bounded plan files, resolves every Compose binding before execution and queues separate isolated projects. Both single-plan and suite execution use the same Compose preparation, worker observation checks and readiness assessment. A suite publishes the combined evidence only. A child result cannot become the latest standalone report. The separate control registry maps recognized Compose hints to fixed lab collectors. It cannot pass user hosts, credentials or SQL to a control. See [suite scope and verdicts](docs/suites.md).
