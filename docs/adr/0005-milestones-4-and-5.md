# 0005 — Milestones 4 and 5: storage, the agent API, jobs and submissions (D34–D65)

- **Status:** accepted
- **Date:** 2026-11-07
- **Deciders:** Yash, Claude

## Context

Milestone 4 built `lg-store` (BUILD_README §4) and milestone 5 the agent API contract.
Both were built in one stretch, 4–7 November, and their decisions lean on each other: the
payment id (D48) is an intent's idempotency key and a decision's key; the split
submissions table (D36) is what the prepare guard (D59) and the write-ahead (D60) stand
on. ADR 0001 gives each decision its own file. These 32 share one, because they only make
sense together; later decisions go back to one file each.

## Decision

### Storage

| # | Decision | Where it lives |
|---|---|---|
| D34 | `sqlx` 0.8.6 (0.9 needs Rust 1.94; we pin 1.91.1), no TLS. Compile-time checked queries, their offline data in `crates/lg-store/.sqlx`; CI builds with `SQLX_OFFLINE=true` | workspace `Cargo.toml`, `dev/README.md` |
| D35 | Postgres 18; ids are UUIDv7 made by the database (`uuidv7()`) | `dev/compose.yml`, migration 0001 |
| D36 | Submissions split: `submissions` holds each command's current state (compare-and-set); `transaction_log` keeps every move, written by trigger and chained by `from_status`, never by timestamps | migration 0001, `submissions.rs` |
| D37 | Budgets: `budget_holds` and `budget_settlements`, append-only; no stored totals; the rolling 24-hour check adds up the non-voided holds under a row lock on the budget | `budgets.rs` |
| D38 | Reservations follow their intent: explicit state, no `held`, no clock expiry; consumed rows stay, so no cooldown; a holding's uniqueness ignores released rows | `reservations.rs` |
| D39 | Intents point, they don't copy: delegation, receiver and instrument by key; one live intent per `(delegation_id, nonce)`; signed fields never change (trigger) | migration 0001 |
| D40 | State machines enforced by trigger (`lg_status_moves`); append-only tables refuse UPDATE and DELETE (`lg_refuse`); every refusal carries a constraint name, which `StoreError` maps to a rule | migration 0001, `error.rs` |
| D41 | Shared reference tables (`rails`, `instruments`, `relayers`, `rail_cursors`) carry no `organisation_id`; every customer row does, with composite keys | migration 0001 |
| D42 | Amounts cross the database as text, converted only in `units.rs` (sqlx's decimals stop near 28 digits) | `units.rs` |
| D43 | A merged migration never changes; a change is a new migration | `MIG-02` |
| D44 | `lg-store` dev-depends on `lg-testkit`, which depends on `lg-store`: fine for integration tests | `crates/lg-store/Cargo.toml` |

### Process

| # | Decision | Where it lives |
|---|---|---|
| D45 | The local age check is dropped (ADR 0004 superseded); Dependabot's 14-day cooldown covers updates; Claude checks the age of a dependency it adds. Pins at the time: `uuid` 1.28.0, `mime` 0.3.17, `unicode-properties` 0.1.4 | `CONTRIBUTING.md` §6 |
| D46 | CI runs on pull requests and on pushes to `main` only (named `skeleton` until December 2026), so each branch opens a draft PR early | `.github/workflows/ci.yml` |
| D47 | Milestone 5 = the agent API contract, inserted before milestone 4 closed; every later milestone moved up by one | BUILD_README §7 |

### The agent API

| # | Decision | Where it lives |
|---|---|---|
| D48 | The payment id is made by the SDK (`pay_` + lowercase hyphenated UUIDv7) before any network call, and is the idempotency key; a refused payment must be findable by it (migration 0002) | `lg-core::payment`, `intents.rs`, `decisions.rs` |
| D49 | The model sees two tools and five statuses (`pending`, `settled`, `refused`, `failed`, `unconfirmed`; only the SDK says `unconfirmed`); receivers by label from the SDK's own config; never a rail, fee, nonce, key or address | `spec/agent-tools.json` |
| D50 | 18 reason codes with one home, `spec/reasons.json`; every message says "nothing was paid"; `sdk_retries` marks what the SDK fixes itself; mirrored in `lg_core::Reason` with a both-ways test | `spec/reasons.json` |
| D51 | HTTP: 200 answer; 422 refused (with reason and next nonce); 404 `not_received`; 400 `invalid_request` (never retried); 401 `unauthenticated`; 503 retry under the same payment id; 500 shows no internals; also `not_found`, `conflict` | `spec/api.openapi.json`, `lg-api` |
| D52 | `spec/api.openapi.json` is JSON, checked with the standard library; built routes carry `x-cases`, run through the real routes by `api_11`; planned routes carry `x-milestone` | `tools/spec_check.py` |
| D53 | Organisation routes take its API key (Bearer); sign-up takes an invite; agent routes never take one. Every organisation signature goes through one route, `/v1/signing-requests/{id}`, checked against the stored prepared transaction | `spec/api.openapi.json` |
| D54 | Agent requests sign `lg/request/v1\|registration_id\|timestamp\|nonce\|METHOD\|path\|sha256(body)` with the agent key; nonce 16–128 of `[A-Za-z0-9_-]`; vectors from an independent Python implementation | `lg-core::request_v1`, `tests/golden/lg_request_v1/` |
| D55 | `lg-api` decides nothing: handlers call `lg_engine::agent_api::AgentApi`; engine traits use `impl Future + Send`, like `Rail` | `lg-engine`, `lg-api` |
| D56 | A step that may hit a taken holding runs in a savepoint inside the caller's transaction, so a refusal rolls back only that step and admission carries on | `reservations.rs` |
| D57 | A payment id belongs to one signed payment: when the SDK must re-sign (fee changed, nonce out of order, expired), it makes a new id | `spec/agent-tools.json` |
| D58 | Every decision carries the payment id; `find_payment` reads a refused payment from its decision and an admitted one from its intent | migration 0002, `decisions.rs` |

### Jobs and submissions (ported from wallet-backend's `transaction_log.py` and migration 0029)

| # | Decision | Where it lives |
|---|---|---|
| D59 | A Canton submission is prepared at most once, and never once in flight or confirmed: the compare-and-set of the `prepared` step, which moves only from `prepare_allowed`. One row is one command, so no advisory lock is needed. A failed submission stays failed; a retry is a new submission with a new command id | `submissions.rs` |
| D60 | The write-ahead and the byte match are one move: `prepare_recorded → preflight` happens only if the signed transaction's hash equals the prepared one, and records the offset bound in the same statement. A drain batch is created in `preflight` with its bound | `submissions.rs` |
| D61 | A step that finds its submission elsewhere changes nothing and says where it is (a late submit answer after the confirmation; a second confirmation). wallet-backend's timestamp shift (`submitted + 1 s`) is gone: history follows the `from_status` chain | `submissions.rs` |
| D62 | Leases share out work; they don't keep a submission correct. Submission steps don't check the lease (the command id and each compare-and-set do that job). Job moves are fenced by owner *and* attempt | `submissions.rs`, `jobs.rs` |
| D63 | Taking over a job whose lease ran out counts an attempt; on its last attempt the job fails as `lease_expired`, so a job that kills its worker can't loop forever | `jobs.rs` |
| D64 | JSON crosses the database as text (`::text::jsonb`), and durations as whole milliseconds added to the database's clock, so `lg-store` needs no new `sqlx` features | `lease.rs` |
| D65 | A job's request hash must cover its organisation: a hash another organisation used is an error, never that organisation's job | `jobs.rs` |

### Open

Rust 1.91.1 vs newer (sqlx 0.9 needs 1.94). Per-agent allowlists (receivers are per
organisation today). How a fee in another instrument is held. Arc account-nonce reuse
after a definite rejection (Arc milestones). `AgentRequest` carries no body yet (GET
only). `lg-api` logs nothing yet (tracing arrives with `lg-runtime`).

## Consequences

- Every rule the database can hold is held there, and tested by breaking it with plain
  SQL (`l1_invariants.rs`): a bug in the engine can't store a payment twice, move a
  status backwards or rewrite a signed field.
- The engine reads one row for a submission's state and one chain for its history; no
  query ever infers state from timestamps.
- `.sqlx` must be re-saved after any query change, or CI fails offline.
- The agent API is fixed before admission is written, so milestones 8 and 10 build
  against a contract that already has worked cases.

## Alternatives considered

- **wallet-backend's single log table, state read from the newest event:** races on
  timestamps (hence its `+ 1 s` shift) and needs an advisory lock per command. Lost to
  D36.
- **Stored budget totals:** two homes for one fact, and a second row to lock. Lost to
  D37.
- **`sqlx` 0.9:** needs Rust 1.94 while we pin 1.91.1. Revisit with the toolchain.
- **A lease check on every submission step:** adds a failure mode (a slow worker loses a
  true outcome) without adding safety the command id doesn't already give. Lost to D62.
