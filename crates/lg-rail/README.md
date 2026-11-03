# lg-rail

**Job:** what every ledger looks like from above. `LedgerError` with exactly two
outcomes, *definitely rejected* and *outcome unknown* (BUILD_README rule 3); the retry
policy and retry loop (rule 1), ported from wallet-backend; the `Rail` trait every
ledger adapter implements, and the `Batch` and `Delegation` it works with.

**Must never:** know a chain's transport (HTTP, JSON, error text), or do network or
database I/O. Checked by `tools/archcheck`.

**Built in:** milestone 2. **Tested at:** L0; every rail also passes the conformance
suite in `lg-testkit` (L2 with `FakeRail`, L4 on LocalNet later).
**Scenarios:** LER, RTY, BAT, CNF in `docs/scenarios.md`.

| Module | Gives you | Ported from |
|---|---|---|
| `error` | `LedgerError::{DefinitelyRejected, OutcomeUnknown}`, each with a kind saying what to do next; `nothing_happened()` | `ledger/error.py`, `signed_batch/drain.py` (`definitive_rejection`) |
| `retry` | `Call` (read, prepare, deduplicated write, undeduplicated write, optional 409 retry), `RetryPolicy::decide`, `with_retries` | `ledger/error.py` (`can_retry`), `ledger_api_base_client.py`, `util/retry.py` |
| `rail` | `Rail` (`delegation`, `submit`), `Batch` (checked: one org, ≤ 50 legs, nonces in order), `Delegation`, `Committed` | `signed_batch/ledger.py`, `signed_batch/drain.py` |