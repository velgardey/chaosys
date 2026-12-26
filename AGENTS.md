# Working on Chaosys

Chaosys is a Rust workspace with an HTTP simulator, CLI, verification core and isolated fixtures. Keep changes focused on the requested workflow and use [ARCHITECTURE.md](ARCHITECTURE.md) and [ROADMAP.md](ROADMAP.md) to distinguish current behavior from planned capabilities.

- Consult [design references](docs/design-references.md) when changing product workflows.
- Preserve readiness gate limits, correlation requirements and the trust boundary around imported evidence.
- Keep the demo self-contained with synthetic data and fixed local targets.
- Preserve the payment invariant check against the provider ledger when changing the demo.
- Keep experimental features and privilege requirements explicit. See [SECURITY.md](SECURITY.md).

Run the relevant checks from the repository root.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
python3 scripts/check-terminal.py
./workflow.sh
./scripts/check-compose.sh
python3 scripts/check-compose-interrupt.py
python3 scripts/check-storefront.py
npm ci --prefix examples --ignore-scripts --no-audit --no-fund
npm ci --prefix examples/shop --ignore-scripts --no-audit --no-fund
npm run --prefix examples typecheck
node --test examples/payments/demo.test.ts
./demo.sh
./incidents.sh --json
python3 scripts/check-shop.py
```

The shell runners exercise disposable Compose projects. Keep lab fixtures scoped to their own project and preserve offline verification.

For changes to application onboarding, see the optional [discovery](docs/discovery-benchmark.md), [proxy](docs/benchmark-http.md) and [monitoring](docs/monitoring.md) benchmarks. They require external downloads. Keep static inventory results separate from live verification.
