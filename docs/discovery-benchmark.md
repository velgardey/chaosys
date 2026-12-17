# Static discovery on five upstream Compose files

Run from the repository root with Python 3.9+ and HTTPS access to raw.githubusercontent.com.

```sh
cargo build --locked -p chaosys
python3 scripts/benchmark-discovery.py
```

The [benchmark script](../scripts/benchmark-discovery.py) pins the repository, commit, path and SHA-256 of each manifest. It verifies the downloaded bytes before writing a single `compose.yaml` in a fresh temporary directory. Only the local Chaosys binary runs. The benchmark needs no Docker daemon, repository checkout of an upstream application, image pull or application credentials.

For each file, five separate `chaosys discover --json` invocations must reproduce the exact hand-counted service names and directed `depends_on` pairs. Both list and mapping declarations count. Profile-gated services count even when the profile would be inactive. Inferred edges have separate provenance and do not affect the declaration score. Each JSON output line includes the final run's warnings, fixture preparation hints and candidate count. A fetch error, hash mismatch, CLI failure or inventory mismatch fails the benchmark.

## Measurements

The median covers process startup through receipt of stdout and process exit on Linux x86-64 with a debug build. It excludes downloads, temporary file setup and Python JSON parsing. These short local samples are sensitive to host load.

| Application | Services | `depends_on` pairs | Inferred edges | Isolated candidates | Warnings | Median ms |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Paperless-ngx | 3 | 2 | 2 | 0 | 2 | 11.24 |
| Immich | 4 | 2 | 0 | 0 | 3 | 22.95 |
| Plausible CE | 3 | 2 | 0 | 0 | 2 | 7.68 |
| Mattermost | 2 | 1 | 0 | 0 | 3 | 7.14 |
| Apache Superset | 10 | 7 | 1 | 0 | 3 | 55.03 |

All 25 invocations matched the expected inventory across 22 services and 14 declared pairs. Superset's `REDIS_HOST` provided a second source for the existing `superset-websocket` → `redis` pair. **None of these files yielded an isolated HTTP candidate.** This sample measures inventory coverage only. It does not exercise successful plan generation.

## Reading the results

- Paperless-ngx uses the PostgreSQL variant. Its broker and database declarations establish startup ordering. Discovery identified `PAPERLESS_REDIS` and `PAPERLESS_DBHOST` as additional evidence of those connections, and recognized Valkey. The fixture hints identify mounts and an environment file that require review.
- Immich declares four healthcheck blocks. Three specify only `disable: false`, so the image determines whether a probe exists.
- Plausible declares health conditions on two dependencies. The graph records the directed pairs without evaluating the conditions.
- Mattermost references external settings by name. Its database connection string is unavailable in the base file.
- Superset uses interpolated port bindings and includes an optional test worker. Static discovery cannot determine the effective host ports or active services.

Only the pinned files are in scope. No overrides, environment files or OpenAPI specifications were supplied. These results cannot establish the runtime call graph, readiness, or whether an isolated experiment would succeed.
