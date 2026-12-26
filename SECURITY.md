# Security

The payments demo uses synthetic orders and an in-memory provider ledger. Run it against its fixed local targets with the Docker Compose internal network. The HTTP 504 is simulated in the payment API after a successful provider call. The demo needs no privileged containers or host fault injection.

The Linux shell environment showed zero effective and bounding capability sets, with seccomp and `NoNewPrivs` enabled. Privileged Docker execution was untested. The shell observations apply to that environment.


## Disposable dependency lab

Run `incidents.sh` only on a trusted development Docker daemon. PostgreSQL
uses trust authentication and Redis uses unauthenticated local test traffic.
The dedicated internal network has no published ports. Keep it isolated,
never attach unrelated containers, and never reuse these settings for real data.
No Docker socket is mounted into the fixtures or verifier.

The runner stops one of its own Redis nodes, pauses replay in a disposable
PostgreSQL standby and removes its project volumes on exit. The shell exit
trap handles ordinary failures and catchable interrupts. A host crash or
SIGKILL can leave resources behind. Inspect `docker compose ls --all` and
confirm the exact project name from the run log before manual cleanup.

```sh
docker compose -p "REPLACE_WITH_EXACT_LAB_PROJECT" -f examples/incidents/compose.yaml -f examples/incidents/redis.yaml down -v
```

## Local HTTP engine

Use a dedicated, isolated test environment. Review the entire plan before running it. The target must be an explicit IPv4 loopback HTTP URL without credentials, query or fragment. The default workload sends GET requests without proxies, automatic retries or redirects. A GET can still mutate a poorly designed API. Do not use a target that can affect live data. A Compose port is only a candidate.

The control endpoint uses a shared bearer token over loopback gRPC. The token authorizes all four effects against the one local simulator. It does not provide remote transport security, user-level permissions or protection from hostile processes on the same host. Keep both ports private and avoid sharing the simulator across tests. The HTTP fixture is intentionally unauthenticated. A process that can reach it could affect aggregate hit counts.

Reserve `.chaosys-agent.json` and its pending file in the external agent working directory. Restart clears both files. Use a private writable directory. The CLI replaces `.chaosys-last.json` on each completed run. Protect identifiers, targets, plans and captured logs as project metadata. Do not store credentials in plans.

Write experiments require a reviewed Compose plan and explicit `--allow-writes`. Review the actual YAML body locally. The CLI redacts it in plan output. Use synthetic data only. Neither fault expiry nor an idempotency header can undo writes. Review the follow-up GET and protect application logs. Generated Node contexts and local images contain selected source files and remain after the run.

In `chaosys start`, the first choice governs local scanning for one session. Source inspection is opt-in and can read untracked or Git-ignored files. The scanner skips hidden files, common generated directories and sensitive filename patterns, and shares a bounded byte budget with manifest and schema inspection. Work in a trusted, stable directory. Filename filters cannot identify every secret or protect against concurrent filesystem changes. Model requests contain fixed labels, counts, indexes and fault IDs derived from this scan. These can disclose technologies and business context. Preview before approving. Only start has this session prompt. Explicit AI commands below retain their own behavior.

A suggested path or example may be incorrect. A GET can have side effects. Verify local images and fixture expectations before running. Test reports do not establish correctness beyond the selected dependency, route and assertions.

Live `analyze --ai` and assisted setup share repository counts and fixed framework, datastore and workflow labels. Local analysis JSON may contain filenames and schema identifiers. Protect it accordingly. Treat advice as untrusted. Only send summaries to an approved endpoint.

Live `suggest`, explicit Compose initialization with `--ai`, and confirmed `setup --ai` requests can contact the configured model service. Guided setup sends numbered categories derived from dependency variables and routes, which can reveal business context. The [Foundry profile](docs/foundry.md) supports optional plaintext owner-only key storage on Unix. Use a trusted home directory and a dedicated key. On Windows the key comes from the environment or a hidden interactive prompt. Legacy URL or model environment overrides never receive a saved profile key. The draft ranking request additionally includes service, edge and static route counts and two booleans for assertions and tracing. No paths, service names, response values or credentials from the application are included. Use `--ai-preview` to inspect that request offline. Configure an HTTPS endpoint you trust with a dedicated credential. The optional ranking request includes the model identifier, generic instructions and known fault IDs. Never commit environment secrets.

## Readiness reports and imported evidence

`check` writes reports and a latest pointer under `.chaosys/runs`. Reports contain plan-derived paths, inventory, results and evidence filenames and digests. Protect this directory as project metadata. Imported k6 and JUnit files are local inputs, limited in size and age, and are not proof of provenance or independent execution. Review their source before relying on a verdict. Correlation requires application propagation and does not eliminate ambiguity from retries or other traffic. Static discovery and configured checks do not establish complete coverage.

Treat the project directory and reports as trusted local inputs. Readiness history checks the report schema and rejects internally inconsistent passes. Anyone who can edit a report can still replace its evidence. Keep the original plan, build identity and reports together in access-controlled CI storage when provenance matters. Use the exit status of the live check for gating.

## Isolated Compose runner

Use trusted local images, a private project directory and a disposable Linux Docker daemon. The CLI uses `/var/run/docker.sock` on Linux, the user Docker Desktop socket with that fallback on macOS, or the local Docker engine named pipe on Windows. It ignores remote Docker contexts. Keep the installed executable, bundle directory and PATH trusted. An adjacent archive can supply Docker images automatically on a fresh installation. Verify the outer package before use. Explicit `chaosys bootstrap` can replace existing local Chaosys image tags. The generated project uses an internal bridge with an isolated IPv4 gateway, drops container capabilities, disallows privilege escalation and publishes no ports. The worker shares the app's loopback namespace. Docker isolation does not make untrusted images safe. Image defaults can still run code or declare anonymous volumes.

Inspect all services before execution. Every service in the accepted graph starts, even when only one dependency receives a fault. Use a private directory with trusted local images. A plan pins a route. Image tags and other services can still change. A freshly initialized Compose plan also selects Docker execution for ordinary `doctor`, `run`, `test` and `check` commands. All workflow steps must be safe to repeat. An application can still mutate state on GET.

Discovery and plan previews include service names, selected variable names, paths and assertion constants. Never put secrets in those fields, seed values or CLI arguments. Connection names and route syntax are filtered, but this cannot reliably detect secrets.

Only use synthetic environment values. The planner rejects common credential and runtime variable names but cannot recognize every secret. Values enter the temporary configuration and Docker container metadata. Never pass production credentials, customer data or sensitive query strings. The GET proxy strips request headers before forwarding and does not support authentication.

On ordinary failure, Ctrl+C or SIGTERM, the host attempts project-scoped teardown including anonymous volumes. Cleanup failure returns exit 2. SIGKILL, host failure or a disconnected daemon can leave resources behind. Identify the exact `chaosys-test-<uuid>` project from terminal output or Docker labels, inspect the resources and remove only that project's containers, networks and volumes. Do not use a global prune operation.

## Checkout lab and offline policies

The shop script builds trusted local sources and may download dependencies. It uses the local Docker socket. The generated database lab uses an internal network without published ports. PostgreSQL trusts connections from the fixture network and Redis has no password. The database containers use their image defaults for startup permissions. Never attach other services or load sensitive data. The CLI accepts no database URL, user SQL or executable policy hooks.

A PostgreSQL session holds the lock for roughly 15 seconds and Redis expires the stale or wrong-type entry after 15 seconds even if the CLI disappears. Expiry does not remove the project or reverse application writes. Follow the project-specific cleanup instructions above after a hard interruption.

Offline invariant reports include rule names, field names and observed values. Use synthetic or sanitized facts from a trusted source. A policy PASS cannot authenticate a report or its producer.

## Cluster labs

Use the Redis Sentinel exercise only with its disposable Compose project and synthetic data. The script prints its unique project name to stderr. After a hard interruption verify that exact project before running `docker compose -p PROJECT -f examples/quorum/compose.yaml down -v`. No ports are published. The pod exercise is scoped to a fresh GitHub-hosted VM, a disposable kind cluster and a unique namespace. Creating kind requires a trusted Docker daemon. Never substitute a shared kubeconfig or a production cluster. Download measurements only from trusted runs.

## Dependency suites

Review all of `chaosys.yaml`, `chaosys.d/` and the Compose project before authorizing a suite run. Keep this directory stable and private. GET handlers may have side effects. Suite plans cannot enable writes. The preview and add commands are offline. Use only synthetic assertions on the command line because shell history and process listings can retain values. Keep suite JSON private because it contains project metadata, routes, outcomes and imported evidence summaries. Database controls target separate disposable services only.

`suite advise` and `suite advise --ai-preview` are offline. Interactive `--ai` asks before sending. In JSON mode `--ai` authorizes one request without a prompt. The provider receives repository counts, fixed labels, indexed categories and known fault IDs. These may reveal business context. Local draft output includes actual route names and example values. Treat both as private. The model cannot supply assertions, file names, commands or targets. Review each association before saving and check the underlying Compose project again before running.
