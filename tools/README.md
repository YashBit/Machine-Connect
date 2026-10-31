# Tools

| Tool | Does |
|---|---|
| `archcheck/archcheck.py` | Checks crate dependencies against `archcheck/rules.toml` (P6). `--table` prints the rules. |
| `scenarios_check.py` | Checks `docs/scenarios.md` against the tests (P7). |
| `interop/` | Cross-checks against independent implementations (milestone 1). |
| `codegen/` | Regenerates `lg-canton-api` (milestone 2). |

All Python tools need Python 3.11+ and nothing outside the standard library.
