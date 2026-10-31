# Scenarios

Every behaviour we promise has an ID here and a test named after it (P7).
`tools/scenarios_check.py` runs in CI and fails if an `active` scenario has no test,
or a test names a scenario that isn't listed.

## Test levels

| Level | Runs against | Needs |
|---|---|---|
| L0 | Pure code: unit, property, interop | Nothing |
| L1 | A real Postgres | Docker or a local Postgres |
| L2 | FakeRail: a scripted ledger with injected faults (`tests/testkit`) | L1 |
| L3 | A mock participant over HTTP | Nothing external |
| L4 | LocalNet: a local Canton network | Docker; C8's DAR for delegations |
| L5 | DevNet | C8's participant and Keycloak |

CI runs L0–L3 on every push; L4 and L5 on demand.

## Rules

- ID: three capital letters, a dash, two digits (`AMT-03`). The letters name the area.
- Test name: the ID in lower case with `_`, then words: `amt_03_over_precise_is_refused`.
- Status: `active` (a test with that prefix must exist in the Test path), `pending` (written down, not yet testable), `tool` (enforced by the tool in the Test path).

## Catalogue

| ID | Scenario | Level | Test | Status |
|---|---|---|---|---|
