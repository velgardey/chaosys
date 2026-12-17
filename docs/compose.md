# Test a Compose application with a real HTTP dependency

Chaosys can run a disposable copy of a supported project of 2–12 services. It reaches the application over its own loopback and changes one dependency base URL inside the copy. The real upstream serves baseline and recovery requests. Default faults return 429, 500 or 503, or delay forwarding by 750 ms. The [extended checks](onboarding.md#check-invalid-responses-and-deadlines) add 502, 504, malformed JSON and empty bodies.

## Try the example

Use Linux with a local Docker Engine supporting isolated bridge gateways, the Compose v2 plugin, Rust 1.91.1, Python 3 and Bash. The runner targets `/var/run/docker.sock`. Use a trusted development daemon. The initial builds download images and Rust dependencies.

From the repository root, run the demonstration with one command.

```sh
./compose-demo.sh
```

The demo works in a temporary directory. It builds the worker and two example images, verifies discovery and the generated plan, then exercises the faulty catalog and the corrected fallback. Both versions return HTTP 200. The price drops to null only in the faulty version. The script also tests missing trace forwarding and a dependency that never listens. Its own exit code is zero when all controls produce their expected outcomes. Docker retains the built images.

To keep the reports, run these commands from the root after the demo. Use a disposable copy for edits.

```sh
export PATH="$PWD/target/debug:$PATH"
project=$(mktemp -d)
cp examples/compose/*.yaml "$project/"
cd "$project"
chaosys discover
chaosys compose plan
chaosys compose doctor
chaosys compose check
```

Expect exit 1 for this first check. Set `FALLBACK` to `'on'` in the copy of `compose.yaml`, then run the following commands.

```sh
previous=$(cat .chaosys/runs/latest)
chaosys compose check
chaosys compare "$previous"
chaosys report
```

Both experiment verdicts should change from FAIL to PASS. Reports stay in the copy under `.chaosys/runs/`. The plan hash includes the proxy origin. It does not identify the application build or its environment.

## Connect your own services

The [onboarding guide](onboarding.md) walks through a three-service project. For more than one HTTP link, use `chaosys compose init APP VARIABLE` with a candidate from `chaosys discover`. The worker starts the selected caller alongside the other services. Only one edge is routed through the proxy.

1. Build the worker from this checkout using `sh scripts/build-cli.sh`. Keep the host CLI and `chaosys-cli:local` image on the same revision. Build your own trusted images separately and use synthetic data.
2. In a private test directory, place exactly one supported Compose file and optionally an OpenAPI 3 document. See [the fixture](../examples/compose/compose.yaml). Use `chaosys discover` to inspect declared dependencies and inferred connections. Inferred edges show service names, protocol and environment variable name. They do not prove live traffic.
3. Run `chaosys compose init` to create a new plan. An existing plan is never overwritten. It uses the single known app container port and a sole concrete GET route if available. Otherwise the starting path is `/`. Review every generated request, especially its path and expected statuses. These defaults assume HTTP 200 and make no business assertions.
4. Run `chaosys compose plan` to preview routing offline. No Docker resources are created. Use `chaosys compose doctor` to start a fresh project, test the first baseline and check for healthy upstream traffic. Each command tears down its own project.
5. Use `chaosys compose run` for exploratory tests. Aggregate call counts work without instrumentation when the app already reads its dependency URL from configuration. Retries and unrelated traffic can distort those counts. Inspect the last run with `chaosys inspect`.
6. For a release decision, set `field`, `value` and `correlate: true` on every experiment. Forward the incoming `x-chaosys-trace` header unchanged to the dependency in the test app. Use `chaosys compose check --json` in CI. It applies the same [evidence rules](../README.md#decide-whether-the-tested-behavior-is-ready) as native checks. A pass requires distinct traces in all three phases. Exit 0 means pass, 1 means a failed expectation, and 2 means an error or incomplete evidence.

## Compatibility limits

| Supported | Details |
| --- | --- |
| Compose input | One regular file of at most 256 KiB called compose.yaml, compose.yml, docker-compose.yaml or docker-compose.yml. The services map can be accompanied by a static project name and numeric Compose version. Neither is forwarded. |
| Services | 2–12 lowercase DNS labels with literal local images. Internal HTTP links and depends_on entries must form a connected graph without cycles. Lists and mappings with service_started or service_healthy are supported. A healthy condition requires an image-defined probe. An explicit restart: "no" is accepted. |
| Routing | Select a literal uppercase `*_URL` such as `http://pricing:48081`. The service must accept unauthenticated HTTP GET and listen on the container network. The application must tolerate its dependency being unavailable until the worker starts. |
| Ports | Static expose or ports declarations. Only the container TCP port is used. App ports 47111 and 47112 are reserved. No host ports are published. |
| Environment | Static string or numeric map values or literal KEY=value list entries. No variable expansion or .env loading. Use only non-sensitive fixture values. |
| Proxy | GET paths and queries, three-second upstream timeout and 1 MiB body limit. Request headers are stripped before forwarding. Response status, content type and body are retained. Redirects are not followed. |

Build directives, custom commands, mounts, authentication, HTTPS forwarding, persistent volumes in the source definition, simultaneous faulted edges and arbitrary Compose merges are outside this implementation. The static inventory recognizes more connection types than the runner supports. PostgreSQL and Redis labs remain separate. See [security and cleanup](../SECURITY.md#isolated-compose-runner).
