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
| [chaosys](crates/cli/src) | Command routing, terminal output, agent sessions, HTTP workloads, experiment scheduling, saved reports and optional AI ranking |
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
