# Architecture

## Layers

```
apps/api, apps/worker        what we deploy: startup only
        │
lg-api, lg-worker            transport: HTTP / loops. Never each other.
        │
lg-runtime                   wiring: config, tracing, DB pool, which rails exist
        │
lg-engine                    use cases: onboard, register, admit, drain, reconcile, confirm
        │
lg-store      lg-rail        state (Postgres)   ·   the Rail trait + LedgerError
                 │
              lg-canton      the Canton adapter (only lg-runtime names it)
                 │
              lg-canton-api  types generated from Canton's openapi.yaml
        │
lg-core                      pure domain: amounts, ids, signing schemes; no I/O
```

Each crate's README gives its job and what it must never do. **Who may depend on
whom** has one home: [`tools/archcheck/rules.toml`](../tools/archcheck/rules.toml),
checked in CI. `python3 tools/archcheck/archcheck.py --table` prints it.

## How a payment flows (v0.1)

1. The agent's SDK makes the payment id, signs the payment (Canton v3 message, `lg-core`'s format) and calls `POST /v1/payments`.
2. `lg-api` reads the call and hands it to `lg-engine` through the `AgentApi` port; it decides nothing itself (D55).
3. `lg-engine` admits it (A2) in one `lg-store` transaction: checks, budget hold, reservation, intent, decision. A refusal is recorded too, findable by the payment id.
4. `lg-worker`'s loop asks `lg-engine` to drain (A3): it writes a submission ahead (its offset bound), moves a batch of intents into it, and submits it through the `Rail` trait.
5. `lg-canton` turns the batch into a Canton command and maps every outcome to *definitely rejected* or *outcome unknown*.
6. `lg-engine` records the outcome, or leaves it to reconcile (A4), which takes each submission whose lease ran out and asks the ledger what became of it (ADR 0010).

An organisation's signature (onboarding, registering or revoking an agent) is a submission too: Liquid Gate prepares the transaction, the organisation signs it through `/v1/signing-requests/{id}`, and it executes only if what was signed is what was prepared (D53, D60).

## Folders outside `crates/`

| Folder | Holds |
|---|---|
| `apps/` | The two binaries. |
| `spec/` | Contracts we own: `api.openapi.json` (the SDK and the organisation's tools ↔ the backend), `agent-tools.json` (what the model sees), `reasons.json` (every refusal). See `spec/README.md`. |
| `sdk/python/` | The agent SDK. |
| `tests/golden/` | Vectors shared by Rust and Python. |
| `tests/testkit/` | Shared test tools (dev-dependency only). |
| `tests/scenarios/` | Cross-crate scenario tests. |
| `daml/` | Daml we write ourselves (none yet). |
| `third_party/` | Upstream artifacts, pinned with a VERSION file: Canton's openapi, C8's DAR. |
| `config/canton/` | Network configs. |
| `dev/` | The local environment: Postgres, LocalNet. |
| `tools/` | archcheck, scenarios_check, spec_check, interop. |
