# Liquid Gate — Progress

> **Starting a new chat?** Upload this file, `docs/BUILD_README.md` and the repo zip. This file is the record: where we are, what's done, what's next. Decisions live in `docs/adr/` (and, until moved there, in §4). Update this file at the end of every working session.

**Last updated:** 2 Nov 2026 · **Phase:** v0.1, Canton · **Current milestone:** 1 done on its branch; 2 next · **Branch:** `v1-m1/lg-core`

**How we work:** Canton first. Each component is built on its own branch and tested on simulation (test levels L0–L3, `docs/scenarios.md`) before any UI. Principles: `CONTRIBUTING.md` §1. Layout and dependency rules: `docs/architecture.md`.

---

## 1. Milestones

| Stage | Milestones | What finishing it indicates |
|---|---|---|
| 1. Ground | 0 | We can build, test and reach a ledger. |
| 2. Building blocks | 1, 2, 3 | The contracts every later part leans on are pinned by tests: message bytes, failure classes, database invariants. No feature yet. |
| 3. Authority | 4, 5 | An organisation controls who may spend: it has a party, grants an agent, revokes it. |
| 4. Money path | 6, 7 | A payment is checked, held, submitted and settled exactly once, within budget. |
| 5. Agent and proof | 8, 9 | An LLM pays through tool calls without seeing a key; the key scenario runs. **v0.1 done.** |
| 6. Second rail: Arc | 10–14 | Parked until v0.1 is done (BUILD_README §7.3). |

| # | Stage | Milestone | Simulated with | Needs from outside | Status |
|---|---|---|---|---|---|
| 0 | Ground | Repo skeleton, CI, ledger access | — | LocalNet, set up by Yash | **Skeleton on `main`.** CI not yet run on GitHub; ledger not running. |
| 1 | Building blocks | `lg-core`: amounts, Canton v3 message, signing, golden vectors | L0: unit, property, interop, golden | — | **Done on its branch:** 34 tests, 22 of 22 scenarios active, golden vectors pass. Merge and tag `v0.1.0-m1`. |
| 2 | Building blocks | `lg-rail` + `lg-canton` | L0/L2 for `lg-rail`; L3 mock participant for `lg-canton` | `lg-rail`: nothing. `lg-canton`: wallet-backend client files, participant `openapi.yaml` | **Next** |
| 3 | Building blocks | `lg-store` | L1: real Postgres | wallet-backend migrations | Not started |
| 4 | Authority | Onboarding API | L1 + L3, then L4 | LocalNet | Not started |
| 5 | Authority | Agent registration and revocation | L4 with C8's DAR | LocalNet | DAR in hand (`third_party/c8/`). Waits for LocalNet. |
| 6 | Money path | Admission (A2) | L1 + L2 | — | Not started |
| 7 | Money path | Drain + reconcile + confirmations | L2 with injected faults, then L4 | LocalNet (live run) | Not started |
| 8 | Agent and proof | Python SDK | golden vectors + mock API | — | Not started |
| 9 | Agent and proof | Testbed harness + `decisions` export | L4, then L5 | DevNet access (C8 Keycloak) | Not started |

---

## 2. Achieved

| Date | What | Where |
|---|---|---|
| 28 Oct 2026 | Build README updated for Arc (rails, the rail seam in v0.1, Stage 6) | `docs/BUILD_README.md` |
| 29 Oct 2026 | Eight working principles; directory layout v2 proposed | `CONTRIBUTING.md`, `docs/architecture.md` |
| 2 Nov 2026 | wallet-backend reviewed (file tree, `intent.py`, its tests, the ledger dump). Golden vectors found in its test, shared with C8's Daml test | `tests/golden/canton_v3/vectors.json` |
| 2 Nov 2026 | Two mismatches fixed before they shipped: `fees` is a list (`admin:id:amount`, comma-joined), and the memo may be empty in the format. Golden test on and passing: our bytes are the ledger's bytes | `crates/lg-core/src/canton_v3/` |
| 2 Nov 2026 | C8's DAR v119-0.0.1 read (source included). Answers in §4a. Duplicate fee instruments now refused at the edge | `third_party/c8/VERSION` |
| 31 Oct 2026 | Milestone 1 code: `Amount`/`PositiveAmount`/`Decimals`; typed Canton v3 fields that check themselves, so building the message can't fail; DER keys and signatures; `CantonV3` scheme; signer behind a feature the backend may not enable. 19 unit, 6 property, 3 interop tests; golden harness ready and ignored. archcheck, scenarios_check and cargo-deny pass. | `crates/lg-core/`, `docs/scenarios.md` |
| 31 Oct 2026 | cargo-deny found RUSTSEC-2026-0387 (crypto-bigint, via k256 0.13). Not exploitable here (verification only); time-boxed ignore until 9 Nov, then k256 0.14 | `docs/adr/0002-…`, `deny.toml` |
| 31 Oct 2026 | Layout v2 agreed (with `daml/` added by Yash) and scaffolded: workspace, 13 packages with a README each, CI (fmt, clippy, tests, dependency rules, scenario catalogue, cargo-deny), Dependabot, ADR template | whole repo |

---

## 3. Next

**Yash:**
1. Add the remaining milestone 1 files, run the checks, commit on `v1-m1/lg-core`, push, merge when CI is green, tag `v0.1.0-m1`.
2. Copy the DAR to `third_party/c8/` and the build README to `docs/BUILD_README.md`.
3. Batch 2 for milestone 2: `common/services/ledger/ledger_api_base_client.py`, `common/services/ledger/error.py`, `common/services/ledger/ledger_api/client.py`, `common/services/idp/auth_headers_manager.py`, `common/services/ledger/openapi.yaml`, `tests/unit/test_ledger_api_base_client.py`, `common/services/signed_batch/fees.py`.
4. Ask C8 what changed in v119-0.0.2, and whether the commented-out instrument allowlist check (§4a) is intended.
5. When convenient: Docker + Splice LocalNet; decide on Rust 1.99.1.

**Claude:**
1. Milestone 2, part A: `lg-rail` (the `Rail` trait, `LedgerError`, retry policy, conformance suite) and `FakeRail` in `tests/testkit`. Needs nothing external.
2. Part B, `lg-canton`, from batch 2.
3. **On or after 9 Nov 2026:** move `lg-core` to `k256` 0.14 and drop the advisory ignore (ADR 0002).

---

## 4a. What C8's DAR answered (v119-0.0.1, `Cantor8/SignedBatch.daml`)

| Question (BUILD_README §8) | Answer | Consequence for us |
|---|---|---|
| Who controls the archive? | `SignedTransferDelegation_Revoke`, **controller user** (the org), consuming. The org is the only signatory; the provider is an observer and can't archive. | Revocation is on-ledger and needs only the org's signature. Milestone 5 builds it as an org-signed transaction. |
| What does `fees` mean? | `[SignedFee]`: per instrument, the **exact total** the provider may charge. Ledger checks: no duplicate instruments; fee legs in each instrument sum to the signed amount; no fee in an unsigned instrument. Legs may go to different recipients. | Our `SignedFees` refuses duplicates; the fee quote (milestone 6) signs totals; the drain may split a total across recipients. |
| The message | `canonicalIntentMessage` is exactly what `lg-core` builds; `renderSignedFees` matches `SignedFees::render`. | Confirmed by the golden test. |
| Expiry | Checked against ledger time: `epochMicros now <= expiresAtMicros`. | Keep the 60 s preflight margin. |
| Nonce | Must equal the delegation's nonce; each execution archives the delegation and recreates it with `nonce + 1`. Legs from one sender chain inside a batch. | Contract id changes every payment (as the README assumed). |
| Memo | Must equal the transfer's `reason` metadata (empty if absent). | The drain sets `reason` = memo. |
| Batch | `TransferWithFee_ExecuteSignedGrouped` on C8's `TransferWithFee` contract, **controller provider**; any failed check aborts the whole batch. | Matches the requeue-and-split design (A3.5). |
| Other ledger refusals | "Sender cannot be receiver"; amounts and fee legs must be positive; one `TokenInput` per instrument. | Admission refuses sender = receiver (milestone 6). |
| Instrument allowlist | The check is **commented out** in `TransferWithFeeLib.validateInput`: the contract doesn't enforce `allowedInstruments`. | Admission must enforce instruments itself (it does, through per-instrument budgets). Ask C8. |
| Daml SDK | 3.4.10. | `daml/daml.yaml` uses 3.4.10 when we write Daml. |

---

## 4. Decisions made in chat (to move into `docs/adr/`)

| # | Decision |
|---|---|
| D1 | Canton first; no UI until the money path works; every component tested on simulation first. |
| D9 | Proposed local ledger: Splice LocalNet (includes Canton Coin). Not yet confirmed. |
| D10 | The eight principles (`CONTRIBUTING.md` §1) are standing rules for every change. |
| D11 | Layout v2 (`docs/architecture.md`); use-case crate named `lg-engine`; decisions recorded as ADRs; SDK stays pure Python, kept honest by the shared golden vectors. |
| D12 | Rust edition 2024, toolchain 1.91.1. |
| D2 | Over-precision is judged by value: trailing zeros past the instrument's decimals are accepted, a non-zero digit is refused. |
| D3 | `Amount` is never negative and at most 10^38−1 base units (`NUMERIC(38,0)`); instruments have at most 18 decimals, Canton instruments at most 10. |
| D4 | Signing produces low-s; verification also accepts high-s (other signers produce it; Daml accepts it). |
| D5 | Only the memo (last field) may contain `\|`; every field is checked by its own type, so the message can't be built from bad input. |
| D6 | `fees` is a list of signed fees, `admin:id:amount` joined by `,`, empty when none (confirmed by the Daml and the golden vectors). |
| D7 | `SigningScheme` uses associated types (static dispatch); `signing_input` cannot fail. |
| D8 | `k256` for secp256k1 (RustCrypto; RFC 6979 built in). |
| D14 | Field limits: ids 1–255 bytes (party ids in Daml-LF's alphabet without space; other ids visible ASCII without `\|`); memo 0–1024 bytes in the format (C8 signs empty memos), no control characters; admission requires a memo; nonce ≤ `i64::MAX`. |
| D15 | Agent signing compiles only for tests or with the `signer` feature; archcheck forbids enabling it in a normal dependency (SEC-01). A secret must be exactly 32 bytes. |
| D16 | Stay on `k256` 0.13 with a time-boxed advisory ignore; move to 0.14 on or after 9 Nov 2026 (ADR 0002). |
| D17 | Instrument ids may not contain `:` or `,`, so every fee list renders uniquely. |
| D18 | At most 16 signed fees per payment. |
| D19 | At most one signed fee per instrument, refused at the edge (the ledger refuses it too). |
| D13 | Branch per milestone (`m<N>/<topic>`); Conventional Commits; tag `v0.1.0-m<N>` when milestone N is done, `v0.1.0` when v0.1 is done. |

---

## 5. Blockers and open items

| Item | Blocks | Owner |
|---|---|---|
| wallet-backend batch 2 | 2 (`lg-canton` part) | Yash |
| LocalNet running | 0 (ledger part), 4, 5, 7 live | Yash |
| Keycloak access to C8's participant | 9 (DevNet) only | C8 |
| What changed in v119-0.0.2; is the instrument allowlist meant to be off? | 5, 7 | Yash → C8 |
| Rust 1.99.1 (current stable) vs the pinned 1.91.1 | — | Yash |
| Everything still open in BUILD_README §8 (§4a answers some) | as listed there | as listed |
