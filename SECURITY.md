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

Use a dedicated, isolated test environment. Review the entire plan before running it. The target must be an explicit IPv4 loopback HTTP URL without credentials, query or fragment. The workload sends GET requests without proxies, automatic retries or redirects. A GET can still mutate a poorly designed API. Do not use a target that can affect live data. A Compose port is only a candidate.

The control endpoint uses a shared bearer token over loopback gRPC. The token authorizes all four effects against the one local simulator. It does not provide remote transport security, user-level permissions or protection from hostile processes on the same host. Keep both ports private and avoid sharing the simulator across tests. The HTTP fixture is intentionally unauthenticated. A process that can reach it could affect aggregate hit counts.

Reserve `.chaosys-agent.json` and its pending file in the external agent working directory. Restart clears both files. Use a private writable directory. The CLI replaces `.chaosys-last.json` on each completed run. Protect identifiers, targets, plans and captured logs as project metadata. Do not store credentials in plans.

Only `suggest` sends data to the configured model service. Configure an HTTPS endpoint you trust with a dedicated credential. The optional ranking request includes the model identifier, generic instructions and known fault IDs. Never commit environment secrets.

## Readiness reports and imported evidence

`check` writes reports and a latest pointer under `.chaosys/runs`. Reports contain plan-derived paths, inventory, results and evidence filenames and digests. Protect this directory as project metadata. Imported k6 and JUnit files are local inputs, limited in size and age, and are not proof of provenance or independent execution. Review their source before relying on a verdict. Correlation requires application propagation and does not eliminate ambiguity from retries or other traffic. Static discovery and configured checks do not establish complete coverage.

Treat the project directory and reports as trusted local inputs. Readiness history checks the report schema and rejects internally inconsistent passes. Anyone who can edit a report can still replace its evidence. Keep the original plan, build identity and reports together in access-controlled CI storage when provenance matters. Use the exit status of the live check for gating.
