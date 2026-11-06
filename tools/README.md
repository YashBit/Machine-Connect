# Tools

| Tool | Does |
|---|---|
| `archcheck/archcheck.py` | Checks crate dependencies against `archcheck/rules.toml` (P6). `--table` prints the rules. |
| `scenarios_check.py` | Checks `docs/scenarios.md` against the tests (P7). |
| `spec_check.py` | Checks `spec/agent-tools.json` and `spec/reasons.json`: well formed, consistent, and in step with `lg-core`'s rules. |
| `interop/` | Independent implementations in Python: `python_reference.py` cross-checks Canton v3 keys and signatures (milestone 1); `request_v1_vectors.py` makes the `lg/request/v1` golden vectors (milestone 5). |
| `codegen/` | Regenerates `lg-canton-api` (milestone 2). |

All Python tools need Python 3.11+ and nothing outside the standard library.
