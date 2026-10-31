# Liquid Gate — Progress

> **Starting a new chat?** Upload this file, `docs/BUILD_README.md` and the repo zip. This file is the record: where we are, what's done, what's next. Decisions live in `docs/adr/` (and, until moved there, in §4). Update this file at the end of every working session.

**Last updated:** 31 Oct 2026 · **Phase:** v0.1, Canton · **Current milestone:** 1 (`lg-core`) · **Branch:** `main` (skeleton)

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
| 0 | Ground | Repo skeleton, CI, ledger access | — | LocalNet, set up by Yash | **Skeleton committed.** CI not yet run on GitHub; ledger not running. |
| 1 | Building blocks | `lg-core`: amounts, Canton v3 message, signing, golden vectors | L0: unit, property, interop | wallet-backend signing files | **Next** (branch `m1/lg-core`) |
| 2 | Building blocks | `lg-rail` + `lg-canton` | L3: mock participant | wallet-backend client files, participant `openapi.yaml` | Not started |
| 3 | Building blocks | `lg-store` | L1: real Postgres | wallet-backend migrations | Not started |
| 4 | Authority | Onboarding API | L1 + L3, then L4 | LocalNet | Not started |
| 5 | Authority | Agent registration and revocation | L4 with C8's DAR | **C8's DAR + Daml source** | Blocked |
| 6 | Money path | Admission (A2) | L1 + L2 | — | Not started |
| 7 | Money path | Drain + reconcile + confirmations | L2 with injected faults, then L4 | C8's DAR (live run) | Not started |
| 8 | Agent and proof | Python SDK | golden vectors + mock API | — | Not started |
| 9 | Agent and proof | Testbed harness + `decisions` export | L4, then L5 | DevNet access (C8 Keycloak) | Not started |

---

## 2. Achieved

| Date | What | Where |
|---|---|---|
| 28 Oct 2026 | Build README updated for Arc (rails, the rail seam in v0.1, Stage 6) | `docs/BUILD_README.md` |
| 29 Oct 2026 | Eight working principles; directory layout v2 proposed | `CONTRIBUTING.md`, `docs/architecture.md` |
| 31 Oct 2026 | Layout v2 agreed (with `daml/` added by Yash) and scaffolded: workspace, 13 packages with a README each, CI (fmt, clippy, tests, dependency rules, scenario catalogue, cargo-deny), Dependabot, ADR template | whole repo |

---

## 3. Next

**Yash:** commit this skeleton on `main`; push so CI runs once; then switch to `m1/lg-core`. Still needed: the wallet-backend files for milestones 1–3 (BUILD_README §3), C8's DAR and Daml source, LocalNet running locally, `liquid_gate_technical_design.tex`.

**Claude:** milestone 1 on `m1/lg-core`.

---

## 4. Decisions made in chat (to move into `docs/adr/`)

| # | Decision |
|---|---|
| D1 | Canton first; no UI until the money path works; every component tested on simulation first. |
| D9 | Proposed local ledger: Splice LocalNet (includes Canton Coin). Not yet confirmed. |
| D10 | The eight principles (`CONTRIBUTING.md` §1) are standing rules for every change. |
| D11 | Layout v2 (`docs/architecture.md`); use-case crate named `lg-engine`; decisions recorded as ADRs; SDK stays pure Python, kept honest by the shared golden vectors. |
| D12 | Rust edition 2024, toolchain 1.91.1. |
| D13 | Branch per milestone (`m<N>/<topic>`); Conventional Commits; tag `v0.1.0-m<N>` when milestone N is done, `v0.1.0` when v0.1 is done. |

---

## 5. Blockers and open items

| Item | Blocks | Owner |
|---|---|---|
| wallet-backend files | 1 (golden vectors), 2, 3 | Yash |
| C8's DAR and Daml source | 5, 7 live; the archive and `fees` questions | Yash → C8 |
| Keycloak access to C8's participant | 9 (DevNet) only | C8 |
| LocalNet running | 0 (ledger part), 4, 5, 7 live | Yash |
| Everything in BUILD_README §8 | as listed there | as listed |
