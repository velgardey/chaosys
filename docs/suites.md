# Check more than one dependency

A GET may exercise only one of several services. Use a suite to collect evidence from separate fault runs and see which eligible HTTP dependencies still have no plan.

## Try the storefront

Use a fresh copy of [examples/storefront](../examples/storefront) with the matching worker and three example images loaded. The [desktop bundle](install-desktop.md) includes these images. From a source checkout you can also build the images by running `sh scripts/build-cli.sh` and `python3 scripts/check-storefront.py` with a local Linux Docker engine and the debug CLI built.

From the directory containing the storefront Compose file, run

```sh
chaosys suite
```

The primary plan checks that a product retains its price when pricing returns 503. It also reads stock while stock is healthy. The preview lists `STOCK_URL` as missing because this plan never interrupts the stock service.

Set `FALLBACK: 'on'` in the disposable copy of `compose.yaml` to enable the price fallback. Run `chaosys suite run`. Pricing should pass and the suite should report INCONCLUSIVE because no plan targets stock. Add a second plan and inspect it.

```sh
chaosys suite add stock storefront STOCK_URL --path /stock --assert /units 8 --seed 17 --fault http-503
chaosys suite
chaosys suite run
```

Expect FAIL. The stock response still returns HTTP 200 but loses the expected quantity when its upstream fails. Check the result for each binding before changing any assertions. A fixed quantity is appropriate for this synthetic fixture. A real application might require a clear unavailable response instead of a cached quantity.

## Connect your application

1. Start with [a supported Compose fixture](compose.md#compatibility-limits) and a matching worker. Run `chaosys start` for a first plan or `chaosys suite` to list eligible dependencies offline.
2. For each unplanned dependency choose a safe GET on the caller that reaches that dependency, then use `chaosys suite add NAME APP VARIABLE --path /route --assert /field VALUE`. Use synthetic JSON values only. Without `--assert`, the CLI tries a supported inline OpenAPI example. Check it against your fixture. The application must forward `x-chaosys-trace`.
3. The default set covers 429, 500, 503 and delay. Use `--fault ID` for one fault or `--extended` for all twelve. Set `--max-ms N` when latency matters. A delay alone does not establish a response deadline. Use `--seed N` if your application consumes `CHAOSYS_SEED`.
4. Review all files and run `chaosys suite run --json` in CI. The root `chaosys.yaml` is optional. It runs first, followed by `chaosys.d/*.yaml` in filename order. Up to eight plans are allowed in total. All plans share the project root, Compose file, OpenAPI discovery and relative evidence paths. Every plan must have an explicit Compose binding and use GET requests. Run write experiments separately with the existing explicit permission.
5. Each plan starts a fresh isolated Compose project. Every approved service starts, one HTTP dependency is faulted at a time, and cleanup precedes the next plan. Failures of application expectations allow remaining checks to continue. Startup, transport and cleanup errors stop the queue. Run only on a trusted local Docker daemon.

Only eligible HTTP connections discovered by the strict importer count toward suite coverage. The suite checks whether a plan targets each such connection. It does not require every possible fault on every route. Set [required GET checks](clusters.md#require-a-specific-get-under-a-specific-fault) **within each plan** for mandatory combinations. A passing suite cannot establish coverage of dynamically constructed connections, authenticated upstreams, background workers or simultaneous outages.

## Optional database controls

`chaosys suite` recognizes PostgreSQL and Redis hints from Compose service images or declared connections. With local `postgres:17-alpine` and `redis:7.4-alpine` images available, choose either command.

| Command | Scope |
| --- | --- |
| `chaosys suite controls` | Run detected disposable fixtures alone. The application verdict is null. |
| `chaosys suite run --include-controls` | Run the application plans followed by detected disposable fixtures. |

The PostgreSQL fixture verifies transaction rollback and subsequent writes. Its lab requires both images. The Redis fixture requires only Redis and verifies primary restart, read-only replica behavior and convergence. These tests never connect to the application's database. If no controls are detected, requesting them fails before execution. Neither command runs the Kubernetes or Sentinel collectors.

## Read the evidence

Each executed suite writes one JSON document to `.chaosys/suites/<uuid>.json`. It includes the planned files, binding and full check report for each completed application plan, uncovered dependencies, requested controls, measurements and execution errors. Compare `planned` with `applications` to identify skipped work. The CLI does not change the standalone latest report or regression baseline.

| Exit | Meaning |
| --- | --- |
| 0 | PASS for the requested scope. A controls-only PASS says nothing about the application. |
| 1 | FAIL for at least one application expectation. |
| 2 | INCONCLUSIVE for missing coverage or evidence, or ERROR for invalid inputs, execution or cleanup. |

Use `application_verdict` to distinguish application outcomes from control failures. A control error makes the overall suite ERROR. Preflight errors return before creating a report.
