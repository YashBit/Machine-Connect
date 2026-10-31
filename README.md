# Liquid Gate

Lets an organisation's LLMs pay on a ledger without the organisation signing each
payment and without the LLM ever holding the organisation's key. Rust backend,
Python SDK. Canton first (v0.1), Arc next (v0.2).

| Read | For |
|---|---|
| [`PROGRESS.md`](PROGRESS.md) | Where we are, what's next, decisions in flight. **Start here.** |
| [`CONTRIBUTING.md`](CONTRIBUTING.md) | The eight principles, branches, versions, tests, docs. |
| [`docs/architecture.md`](docs/architecture.md) | The crates, how they depend on each other, how a payment flows. |
| [`docs/scenarios.md`](docs/scenarios.md) | Every scenario we test, its level, and its test. |
| [`docs/BUILD_README.md`](docs/BUILD_README.md) | The full design and build plan. |

## Run

```
cargo test --workspace --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
python3 tools/archcheck/archcheck.py      # dependency rules
python3 tools/scenarios_check.py          # every scenario has its test
```

rustup installs the pinned toolchain (`rust-toolchain.toml`) on first use.
