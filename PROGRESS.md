# Liquid Gate — Progress (handoff)

> **Starting a new chat?** Upload this file, `docs/BUILD_README.md`, your repo's `tree` (or a zip), and the C8 DAR (`third_party/c8/transfer-with-fee-v119-0_0_1-d3b94754.dar`). Add wallet-backend files only when a milestone needs them (§6 lists what's already been read). Read §0 first: it says how Yash wants to work.

**Last updated:** 2 Nov 2026 · **Phase:** v0.1, Canton · **Milestone 1:** done, tagged `v0.1.0-m1` (commit `1f012a5` on `skeleton`) · **Milestone 2:** in progress on `v1-m2/lg-rail`, testing not finished

---

## 0. Working agreement

- Plain, short English. Bullets. Story before detail. No filler.
- Deliver **individual files**, each with its exact path. No zips unless Yash asks.
- **Don't run tests, builds or other compute unless Yash asks.** Yash runs the checks and pastes the output.
- One component per reply. End every reply with **Achieved / Next**.
- Port from wallet-backend first, then improve. Say what was ported and what changed.
- Git: the default branch is **`skeleton`** (not `main`). Branches are `v1-m<N>/<topic>`, tags `v0.1.0-m<N>`. Use plain `mv` for files git doesn't track yet.
- Yash is keeping `tools/archcheck` as it is. Solve archcheck findings in the code, not the tool.
- The eight principles (`CONTRIBUTING.md` §1) apply to every change: robustness, modularity, DRY, separation of concerns, SOTA updates, decoupling, a test for each scenario, notes for future readers.

---

## 1. Milestones

| # | Stage | Milestone | Status |
|---|---|---|---|
| 0 | Ground | Skeleton, CI, ledger access | Skeleton and CI done. LocalNet not running. |
| 1 | Building blocks | `lg-core`: amounts, Canton v3 message, signatures, golden vectors | **Done.** 34 tests, 22 scenarios, C8's golden vectors pass. Tagged `v0.1.0-m1`. |
| 2 | Building blocks | `lg-rail` + `lg-canton` | **In progress.** Part A (`lg-rail`) and part B (`FakeRail`, conformance suite) are written; testing isn't finished on Yash's machine (§2.1). Part C (`lg-canton`) not started. |
| 3 | Building blocks | `lg-store`: migration + invariants | Not started. Needs wallet-backend migrations `0050`, `0051`, `0052`, `0039`, `0029`, `0011`, plus `transaction_log.py`. |
| 4 | Authority | Onboarding: sign-up, API key, party allocation | Not started. `onboarding.py` already read (§6). |
| 5 | Authority | Agent registration and revocation | Not started. DAR in hand; revoke is owner-only on-ledger (§5). |
| 6 | Money path | Admission (A2) | Not started. |
| 7 | Money path | Drain + reconcile + confirmations | Not started. `drain.py` already read (§6). |
| 8 | Agent and proof | Python SDK | Not started. |
| 9 | Agent and proof | Testbed + `decisions` export | Not started. Needs DevNet access. |
| 10–14 | Second rail | Arc | Parked until v0.1 is done (BUILD_README §7.3). |

---

## 2. Next: finish milestone 2

### 2.1 First: finish testing the rails crate (parts A and B)

State of Yash's machine on 2 Nov:
- `lg-core` (34 tests) and `lg-rail` (17 tests) pass. `cargo deny check` passes. Tokio is pinned to 1.53.3.
- `tests/testkit/tests/fake_rail.rs` is **empty**. Copy in the downloaded file whose first line is `//! FakeRail passes the conformance suite`.
- `docs/scenarios.md` is still the milestone 1 version. Place the new one (it contains `LER-01`).
- Several files lost their final newline in transfer. `cargo fmt --all` fixes them.
- **archcheck fails** with `lg-testkit enables lg-core/signer in a normal dependency`. Since archcheck stays as it is, the fix agreed in principle is: **rewrite the testkit to sign with `k256` directly**, so it doesn't need `lg-core`'s `signer` feature. That touches three files: `tests/testkit/Cargo.toml`, `src/fake_rail.rs`, `src/conformance.rs`. Waiting for Yash's go.

Then:
```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --all-features          # expect 65: 34 lg-core, 17 lg-rail, 14 testkit
python3 tools/scenarios_check.py               # expect 48 scenarios
python3 tools/archcheck/archcheck.py           # clean once the testkit rewrite lands
cargo deny check
```
Commit, open a pull request into `skeleton`.

### 2.2 Then: part C, `lg-canton` (the network half)

- **Decision needed first:** generate Canton's API types from `openapi.yaml` (in wallet-backend at `common/services/ledger/openapi.yaml`, 7,318 lines; would go to `third_party/canton/` with a `VERSION`), or hand-write the dozen types we use.
- **Port** `ledger_api_base_client.py`:
  - The retry loop goes through `lg_rail::with_retries`; production sleep is a random wait between zero and the ceiling.
  - Default timeout 20 s. Submit timeouts: connect 5 s, read 120 s, write 30 s, pool 5 s.
  - 404 becomes not-found, before any short-circuit.
- **Map Canton errors onto `LedgerError`.** From `error.py`:
  - Timeouts and 5xx are unknown.
  - Canton `UNAVAILABLE` is unknown and not retried.
  - `FAILED_PRECONDITION` with `SEQUENCER_BACKPRESSURE`, `SEQUENCER_OVERLOADED`, `NOT_SEQUENCED_TIMEOUT` or `MEDIATOR_SAYS_TX_TIMED_OUT` is rejected, kind **Busy**.
  - `CONTRACT_NOT_FOUND` is rejected, kind StaleContract.
  - 400, 403, 404, 409 and 422 are rejected (drain's `definitive_rejection`).
  - `DUPLICATE_COMMAND` is **unknown**, kind Duplicate.
- **Token cache**, ported from `auth_headers_manager.py`: refresh 30 s before expiry, one refresher at a time, `invalidate()`.
- **Improvements over wallet-backend:**
  - Trust Canton's `definiteAnswer` and `errorCategory` when they're present.
  - On 401, invalidate the token and retry once.
- **Tests:** port every behaviour in `test_ledger_api_base_client.py` (about 30) as test level L3 against a mock participant.
- **`Rail` for Canton:**
  - `delegation()` reads the ACS, as `signed_batch/ledger.py` does: match user and provider; if several match, take the newest nonce.
  - `submit()` builds the `TransferWithFee_ExecuteSignedGrouped` payload, as `signed_batch_gtwf.py` does: `actAs` provider only; `readAs` provider plus senders; disclose the `TransferWithFee` contract.
  - The conformance suite runs on LocalNet later (L4).

---

## 3. Achieved

| Date | What |
|---|---|
| 28 Oct | Build README updated for Arc (rails, the seam built into v0.1, Stage 6) |
| 29 Oct | Eight principles; directory layout v2 |
| 31 Oct | Skeleton scaffolded (`scaffold.sh`); CI, archcheck, scenarios check, cargo-deny, Dependabot, ADRs |
| 31 Oct–2 Nov | Milestone 1: `lg-core`. Two message mismatches fixed against C8's golden vectors (fees are a list; the memo may be empty). Merged and tagged `v0.1.0-m1`. |
| 2 Nov | C8's DAR read and pinned in `third_party/c8/` (answers in §5) |
| 2 Nov | wallet-backend's ledger and drain code reviewed (§6) |
| 2 Nov | Milestone 2, parts A and B written: `lg-rail` (`error.rs`, `retry.rs`, `rail.rs`), `FakeRail`, conformance suite. They passed on Claude's side: 65 tests, 48 scenarios. Two deliberately broken rails were caught by the suite. |
| 2 Nov | One-page Daml model summary for Yash's boss (`daml_model_onepager.tex`); wallet package map in §7 |

---

## 4. Decisions

| # | Decision |
|---|---|
| D1 | Canton first. No UI until the money path works. Everything tested on simulation first. |
| D2–D5 | Amounts are integer base units, never negative, at most 10^38−1. Over-precision is judged by value. Signatures are produced low-s; high-s is accepted. Only the memo, the last field, may contain `\|`. |
| D6 | `fees` is a list `admin:id:amount`, comma-joined, empty when there are none (confirmed by the Daml). |
| D7–D8 | `SigningScheme` uses associated types. `k256` for secp256k1. |
| D10–D13 | The eight principles; layout v2; edition 2024; branch and tag conventions. |
| D14 | Ids are 1–255 bytes. Memo is 0–1024 bytes in the format; admission requires one. |
| D15 | Agent signing exists only behind `lg-core`'s `signer` feature or in tests. A secret must be exactly 32 bytes. |
| D16 | ADR 0002: stay on `k256` 0.13 with a time-boxed advisory ignore. **On or after 9 Nov 2026, move to 0.14 and drop the ignore.** |
| D17–D19 | Instrument ids can't contain `:` or `,`. At most 16 fees, one per instrument. |
| D20 | `LedgerError` has exactly two outcomes. **Busy** is a rejection: nothing was committed, so retrying is safe. **Duplicate** is unknown: never treated as a rejection. |
| D21 | Retry policy ported from wallet-backend: 3 attempts; ceiling min(10 s, 0.5 s × 2^n) with full jitter; 409 retried only on opt-in; Unavailable never; writes without deduplication never repeat an unknown outcome. |
| D22 | `Rail` has two methods: `delegation()` and `submit()`. Onboarding and registration stay in each rail crate. |
| D23 | `Batch`: 1–50 legs (50 is provisional), one organisation, no repeated intent, consecutive nonces per registration. |
| D24 | The conformance suite lives in `lg-testkit` behind a `Harness` trait. `FakeRail` models C8's rules and supports fault injection. |
| D25 | 14-day rule pins: `tokio` 1.53.3, `rustix` 1.1.5. |
| Open | Rust 1.99.1 (current stable, released 15 Oct 2026) vs the pinned 1.91.1. Generated vs hand-written Canton types. Local ledger: Splice LocalNet proposed. |

---

## 5. What C8's DAR answered (`transfer-with-fee` v119-0.0.1, package `d3b94754…`, Daml SDK 3.4.10)

- **Revoke:** `SignedTransferDelegation_Revoke`, controller **user**, consuming. The owner revokes alone, on-ledger.
- **Execute:** controller **provider**. It checks the nonce, then expiry against ledger time, then the secp256k1 signature over `canonicalIntentMessage`. The memo must equal the transfer's `reason` metadata. Fee legs must sum exactly to the signed fee per instrument, with no unsigned instrument charged and no duplicates. Then it recreates the delegation with `nonce + 1`.
- **Batch:** `TransferWithFee_ExecuteSignedGrouped`, controller provider. Any failed check aborts the whole batch.
- **Other ledger refusals:** "Sender cannot be receiver"; amounts and fee legs must be positive.
- **Instrument allowlist:** the check is **commented out** in `validateInput`. Admission must enforce instruments itself. Ask C8.
- **Newer release:** v119-0.0.2 (`f19b7529`) exists and hasn't been reviewed.

---

## 6. wallet-backend: files already read, and what they settle

| File | What it settles |
|---|---|
| `signed_batch/intent.py`, `tests/unit/test_signed_batch_intent.py` | The canonical message, plus the golden vectors (now in `tests/golden/canton_v3/vectors.json`) |
| `ledger/error.py` | Error kinds and `can_retry`; the Canton `JsCantonError` body (`code`, `cause`, `definiteAnswer`, `errorCategory`) |
| `ledger/ledger_api_base_client.py`, `tests/unit/test_ledger_api_base_client.py` | Retry loop and defaults (0.5 s, 10 s, `retry=True` means 3 attempts, `False` means 1); about 30 behaviours to port |
| `util/retry.py` | `loop_backoff`: ceiling min(max, base × 2^attempt), wait random in [0, ceiling] |
| `idp/auth_headers_manager.py` | Token cache: 30 s skew, a lock, `invalidate()` |
| `ledger/ledger_api/client.py` | Prepare (assert allowed, then record), execute (record the offset bound, write "submitted preflight", execute with retry, record), validator submit-and-wait (no retry) |
| `ledger/ledger_api/onboarding.py` | Party allocation: 5 attempts, 2 s base, retry on 409; if the party is visible, count it as success |
| `signed_batch/ledger.py` | Reading a delegation's state from the ACS |
| `ledger/tx_types/transfer/signed_batch_gtwf.py` | The grouped-batch payload |
| `signed_batch/drain.py` | Definite rejection is 400/403/404/409/422; reconcile is transaction log first, then nonce; legs are rebound to the current delegation contract |

Known weaknesses we improve on:
- It drops a whole batch when one leg fails (we requeue and split).
- It treats 401 as unknown.
- It never checks the prepared-transaction hash before the organisation signs (organisation signatures should verify what they sign).
- It accepts any EC key, not only secp256k1.

---

## 7. The wallet's Daml model (DevNet config, 2 Nov)

- **Standard objects (Splice token standard):** `Holding`, `TransferInstruction` and `Allocation` interfaces. Transfer and allocation factories come from each registry at runtime.
- **Issuers:** Splice Amulet (`a5b05549`), Utility Registry `TransferRule` (`a236e8e2`, `ed73d5b9`).
- **C8 delegations:**
  - `SignedTransferDelegation` (`d3b94754`)
  - `TransferAcceptDelegation` (`b60478a7`)
  - `TransferWithdrawDelegation` (`0152d476`)
  - `AllocationWithdrawDelegation` (`c7e2aec9`)
  - `SplitDelegation` (`7fc7b984`)
  - `RewardCollectionDelegation` (`e511b2d2`)
  - `SwapExpiryDelegation` (`6a84e5a4`)
- **C8 contracts:**
  - `TransferWithFee`, in v116-0.0.1 (`4b94ba86`), v116-0.0.2 (`6fffde8e`) and v119-0.0.1 (`d3b94754`)
  - `SwapTrade` (`6a84e5a4`, `76bae991`, `d9011623`)
  - `BatchSplitUtility`
  - Reward plumbing: `FeaturedAppRight`, `BatchedMarkersProxy`
- **Source seen:** only `d3b94754`. The others are described by name and by how wallet-backend uses them.
- **Deliverable:** `daml_model_onepager.tex`, one page, bullets, in Yash's LaTeX format. Not compiled on Claude's side, so check that it stays on one page.

---

## 8. Blockers and open items

| Item | Blocks | Owner |
|---|---|---|
| Testkit rewrite (archcheck) and finishing the tests (§2.1) | Merging milestone 2 parts A and B | Yash says go → Claude |
| Generated vs hand-written Canton types | Milestone 2 part C | Yash |
| LocalNet running (Docker + Splice LocalNet; upload C8's DAR) | 0 (ledger part), 4, 5, 7 live, L4 conformance | Yash |
| `k256` 0.14 upgrade, on or after 9 Nov | Clearing ADR 0002 | Claude |
| Rust 1.99.1 decision | — | Yash |
| Migrations and `transaction_log.py` from wallet-backend | 3 | Yash |
| Keycloak access to C8's participant | 9 (DevNet) only | C8 |
| What changed in v119-0.0.2; is the allowlist meant to be off? | 5, 7 | Yash → C8 |
| `liquid_gate_technical_design.tex` (never uploaded) | — | Yash |

---

## 9. Repo map (2 Nov)

```
Cargo.toml, rust-toolchain.toml, deny.toml   workspace (edition 2024, Rust 1.91.1), deps, lints, supply-chain checks
.github/workflows/ci.yml, dependabot.yml     fmt, clippy, tests, Python interop, archcheck, scenarios, cargo-deny
crates/lg-core/        DONE: amount.rs, scheme.rs, canton_v3/{mod,fields,keys,signer}.rs, 4 test files, sign_v3 example
crates/lg-rail/        WRITTEN: error.rs, retry.rs, rail.rs, lib.rs
tests/testkit/         WRITTEN: src/{fake_rail,conformance,lib}.rs, tests/fake_rail.rs
crates/lg-{canton,canton-api,store,engine,api,worker,runtime}, apps/{api,worker}, tests/scenarios   placeholders with READMEs
tests/golden/canton_v3/  vectors.json (C8's), python_interop.json
third_party/c8/        the v119-0.0.1 DAR + VERSION
docs/                  BUILD_README.md, architecture.md, scenarios.md, adr/0000–0002
tools/                 archcheck/, scenarios_check.py, interop/python_reference.py
```
