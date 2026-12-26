# Liquid Gate

Liquid Gate lets an organisation's LLMs pay on a ledger without the organisation signing
each payment, and without the LLM ever holding the organisation's key. The organisation
signs once to let an agent spend; the agent signs each payment with its own key, inside
the SDK and out of the model's sight; Liquid Gate checks every payment against the agent's
budget, records it and submits it. Neither the agent nor Liquid Gate can move funds alone.

v0.1 runs on Canton. v0.2 adds Arc.

## Where to read

| File | For |
|---|---|
| `PROGRESS.md` | Where we are, what's next, what's blocked |
| `docs/BUILD_README.md` | The design, the port map from wallet-backend, the build order |
| `docs/architecture.md` | The crates, their layers, how a payment flows |
| `docs/scenarios.md` | Every scenario, and the test that proves it |
| `docs/adr/` | Each decision, and why |
| `spec/` | The contracts we own: the HTTP API, the model's two tools, the reason codes |
| `CONTRIBUTING.md` | The principles, branches, checks, dependencies, and how code from a chat lands |
| `dev/README.md` | The local environment: Postgres, and LocalNet later |

## Layout

```
crates/
  lg-core/         pure domain: amounts, signing schemes, payment ids and reasons; no I/O
  lg-rail/         the Rail trait, LedgerError (two outcomes), the retry policy
  lg-canton/       the Canton rail: participant client, error mapping, Keycloak tokens
  lg-canton-api/   placeholder (ADR 0003: Canton types are hand-written in lg-canton)
  lg-store/        Postgres: migrations, every invariant, the repositories
  lg-engine/       use cases; so far the AgentApi port
  lg-api/          HTTP only: the agent's routes
  lg-worker/       loops only (placeholder)
  lg-runtime/      config, tracing, wiring (placeholder)
apps/api, apps/worker   the two binaries: startup only
sdk/python/        the agent SDK (milestone 10)
spec/              api.openapi.json, agent-tools.json, reasons.json
tests/golden/      vectors shared by Rust and Python
tests/testkit/     FakeRail, the Rail conformance suite, database builders
tests/scenarios/   cross-crate scenario tests
tests/localnet/    the complete run on LocalNet, on demand
third_party/       upstream artifacts, pinned with a VERSION file (Canton's openapi, C8's DAR)
config/canton/     network configs
dev/               the local environment
tools/             archcheck, scenarios_check, spec_check, interop
docs/              BUILD_README, architecture, scenarios, ADRs
```

## Running it

The first time on a machine: `dev/README.md`. After that, the checks CI runs are one
block in `CONTRIBUTING.md` §4.
