# Liquid Gate — Progress (handover)

> **Next chat: before anything else, ask Yash for the repo zip** and wait for it. Do not
> write code from memory or from this file alone. Milestone 8 works on the branch
> `v1-m8/admission`; Yash makes the zip with:
>
> ```bash
> cd "$(git rev-parse --show-toplevel)" && git switch v1-m8/admission \
> && git archive --format=zip -o ~/liquid-gate.zip HEAD
> ```
>
> The BUILD_README is in the repo (`docs/BUILD_README.md`). Read §0 first: it says how
> Yash wants to work.

**Last updated:** 10 Nov 2026 · **Phase:** v0.1, Canton · **Now:** milestone 8
(admission): cards A–C committed (PR #13, draft), card D delivered: the last card ·
**Next:** close milestone 8 (§2.1), then the `k256` card

---

## 0. Working agreement

- Plain, short English. Bullets. Story before detail. No filler. Answer the question
  asked; one component per reply; end every reply with **Achieved / Next**.
- **Files (changed 9 Nov):** plain files only, **no apply scripts** ("just give me the
  file"). Whole files, never fragments. Name each card after its path with `/` → `-`, and
  add `.txt` to code files (`.rs`, `.toml`, `.sql`): browsers don't save `.rs` downloads.
  Give one `cp` block that puts every file in place, dropping the `.txt`
  (`cp ~/Downloads/crates-lg-api-src-lib.rs.txt crates/lg-api/src/lib.rs && …`). For a
  one-line fix, show the before and after and let Yash edit it.
- **Who runs what:** Yash runs every build, test and check, and pastes the output. Claude
  never compiles or runs the repo's code. It may run only Python checks on its own new
  files (`spec_check`, `scenarios_check`) and crates.io age lookups, and says so. Since it
  can't compile, it names the lines it is least sure of. Never call the scratch folder a
  "workspace".
- **New dependencies:** Claude checks on crates.io that each new version (and the main
  ones it pulls in) is at least 14 days old, and gives `cargo update -p NAME --precise V`
  for any that isn't (D45).
- **Commands:** every block starts with `cd "$(git rev-parse --show-toplevel)"` and chains
  with `&&`; every block that builds starts the database (`docker compose -f
  dev/compose.yml up -d --wait`): `sqlx` checks queries against it while compiling. Prefix
  `gh` with `GH_PAGER=cat`. No wildcards in chained commands (zsh stops on one that
  matches nothing). Never use placeholder paths.
- **wallet-backend:** Yash's checkout is `~/Desktop/Engineering/core_projects/canton/wallet-backend`.
  Take files from commit `457cac2896cadfe743d931edcb2e726dbc54999b` with `git archive`,
  so local changes there never leak in. Port first, then improve; say what was ported
  and what changed.
- **C8 (changed 10 Nov, D82):** questions for C8 are collected in §6 and sent in one
  message once we've done all we can without them.
- Git: default branch `skeleton`; branches `v1-m<N>/<topic>`; tags `v0.1.0-m<N>`;
  Conventional Commits. CI runs on pull requests and pushes to `skeleton` only, so open a
  **draft PR** with a branch's first commit. Merge with a merge commit.
- The eight principles (`CONTRIBUTING.md` §1) apply; Yash asks for DRY and separation of
  concerns in particular. Archcheck stays as it is.

**The everyday block** (also `CONTRIBUTING.md` §4):

```bash
cd "$(git rev-parse --show-toplevel)" \
&& docker compose -f dev/compose.yml up -d --wait \
&& cargo fmt --all \
&& cargo clippy --workspace --all-targets --all-features -- -D warnings \
&& cargo test --workspace --all-features \
&& python3 tools/scenarios_check.py \
&& python3 tools/spec_check.py \
&& python3 tools/archcheck/archcheck.py \
&& cargo deny check \
&& echo "ALL GREEN"
```

After changing an `lg-store` query or a migration, first:
`sqlx migrate run --source crates/lg-store/migrations && (cd crates/lg-store && cargo sqlx prepare)`,
then commit `crates/lg-store/.sqlx` (CI builds offline from it).

**What bit us in milestone 6** (avoid in new code):

- clippy `manual_async_fn`: in a trait impl, write `async fn`, not
  `fn … -> impl Future { async move { … } }` (a body that computes first and then
  returns `async move { value }` is fine).
- clippy `nonminimal_bool`: write `x.is_none_or(|s| s.is_empty())`, not
  `!x.is_some_and(|s| !s.is_empty())`.
- `cargo test` stops at the first failing test binary: later crates' tests haven't run.
- A route case that sends no body is refused as malformed (400) before the engine runs.

---

## 1. Milestones

Numbers as in BUILD_README §7. **Order (D81, ADR 0008), for quick wins:** what needs no
one else first: 8 (cards A–D), the `k256` card, then 10. The tags of 3 and 6 land whenever
LocalNet runs, in parallel. Then the questions go to C8, and 7, 9 and 11 follow.

| Needs | Milestones |
|---|---|
| Nothing: done | 1, 2, 4, 5 (tagged); 0, except LocalNet |
| Nothing: can do now | 8 (cards A–D), 10, the `k256` card |
| Only LocalNet (ours, not C8) | Tags of 3 and 6 (code merged); 7 can be built and tested there with the DAR we hold |
| C8's answer on who submits payments | 9 (and the holdings, ADM-17..18) |
| C8's participant and Keycloak | 11 |

| # | Milestone | Status |
|---|---|---|
| 0 | Ground: skeleton, CI, ledger access | Done, except LocalNet: not running yet |
| 1 | `lg-core`: amounts, Canton v3 message, signatures | **Done**, `v0.1.0-m1` |
| 2 | `lg-rail` + testkit: `Rail`, `LedgerError`, retries, `FakeRail` | **Done**, `v0.1.0-m2` |
| 3 | `lg-canton`: participant client, errors, token cache | **Merged**; tag after LNT-01 on LocalNet |
| 4 | `lg-store`: schema, invariants, repositories | **Done**, `v0.1.0-m4` |
| 5 | Agent API: what the model sees, the HTTP API, request signatures | **Done**, `v0.1.0-m5` |
| 6 | Onboarding: API keys, a Canton party only the organisation's key controls, the signing route | **Merged** (PR #11, `0d79d97`); tag after LNT-02 on LocalNet |
| 8 | Admission (A2): implements `AgentApi` | **Cards A–D done** (§2.1): PR #13 to mark ready, merge, tag `v0.1.0-m8` |
| 10 | Python SDK: `pay()`, `payment_status()`, `agent init`, `org …` | After 8 and the `k256` card. No ledger needed |
| 7 | Agents and deposits: prepare, sign, execute (D75) | After C8 answers; earlier on LocalNet if it runs first (§2.3) |
| 9 | Drain, reconcile, confirmations; the holdings (ADM-17..18). Marking intents executed must move `delegations.ledger_nonce` on in the same transaction (admission's next nonce relies on it, D90) | After C8 says who submits payments |
| 11 | Testbed on DevNet + decisions export; the agent's payments list (D85) | Needs C8's Keycloak and ledger rights. **v0.1 done** |
| 12–16 | Second rail: Arc | Parked until v0.1 is done (v0.2) |

**Left for v0.1:** five milestones (7, 8, 9, 10, 11), plus two tags that need only LocalNet
(3, 6). Then five for v0.2 (12–16).

---

## 2. Next

### 2.1 Milestone 8: admission (ADR 0008), branch `v1-m8/admission`

**To close it:** CI green on PR #13, mark it ready, merge with a merge commit, tag
`v0.1.0-m8` on `skeleton`.

Implements `lg_engine::agent_api::AgentApi`. The rules are in ADR 0008 (D86–D98); every
scenario is in `docs/scenarios.md`, and each card turns its own `active`. Four cards, so
the milestone doesn't wait on C8 (D84).

| Card | What | Scenarios | Status |
|---|---|---|---|
| A | ADR 0008; scenarios; reasons `expiry_too_long`, `too_many_pending`; 401 on `POST /v1/payments`; the payments list moved to 11 | — | Committed 10 Nov (`444a635`, PR #13) |
| B | The checks: `lg_engine::admission::checks::decide`, a pure function over a `Snapshot` (steps 3–12 of D88) | ADM-04..12 | Committed 10 Nov (`27af872`) |
| C | `lg_engine::admission::Admission::submit_payment` and `lg_store::admission` (the reads and the delegation lock): authenticate, lock, repeat, decide, intent, holds, decision | ADM-01..03, ADM-13..16 | Committed 10 Nov (`5175050`) |
| D | `fee_quote` (`LG_CANTON_FEES`), `payment_status` (`lg/request/v1`, `lg_store::request_nonces`), `Admission` implements `AgentApi`, `lg_runtime::engines` and `lg_api::app`, so `serve` answers the agent's routes; the first `lg-scenarios` test | FEE-02, STS-01..02, RUN-02 | Delivered 10 Nov |
| — | Holding reservations: moved to milestone 9 (D84) | ADM-17..18 | Pending |

Ported from wallet-backend's `pool.py` (`wb-m8.zip`, read 10 Nov): `next_free_nonce`
(D90), the idempotent resend and its race (D87), the cap of 20 (D91). The reservation
files in the same zip are for the holdings, now in milestone 9. `pool.py` has no unit tests at
that commit.

### 2.2 The `k256` card (ADR 0002), after milestone 8 (D83)

Branch `v1-m1/k256-0-14` exists. Right after milestone 8 merges, at the latest before
milestone 11 (DevNet).

- `lg-core`: `k256` 0.13 → 0.14; remove the RUSTSEC-2026-0387 ignore from `deny.toml`.
- `ed25519-dalek` 2.2 → 3.0 in the same card (D79): both are on RustCrypto's newer line
  (`sha2` 0.11, `signature` 3), so moving one alone doubles `sha2` and `signature`.
  Check every new version's age on crates.io first (D45): `k256` 0.14.x and what it
  pulls in (`ecdsa`, `elliptic-curve`, `crypto-bigint`, `sha2`, `signature`), and
  `ed25519-dalek` 3.0 with `curve25519-dalek` and `ed25519`.
- Follow the API changes in `lg-core/src/canton_v3/{keys,signer}.rs`, `lg-core/src/org_key.rs`,
  `tests/testkit/src/{agent_key,org_key}.rs`. Golden vectors (MSG, SIG, OKY, REQ) must pass
  unchanged: that is the proof the upgrade changed nothing.
- ADR 0002 → status "done"; PROGRESS.

### 2.3 The ledger track (waits for C8 and LocalNet)

- **C8:** the questions in §6, sent together (D82).
- **LocalNet** (Docker + Splice, Canton 3.4.x): LNT-01 → tag `v0.1.0-m3`; LNT-02 →
  tag `v0.1.0-m6` (it also settles `SIGNATURE_FORMAT_RAW` vs `CONCAT` in
  `lg-canton/src/authority.rs`). Also check whether Splice's `TransferPreapproval` has an
  expiry and a renew choice (§5).
- **Milestone 7** (agents, deposits): wallet-backend files with the same `git archive`
  pattern, output `~/wb-m7.zip`, filter
  `grep -E 'tx_types/transfer/signed_batch_delegation\.py$|routes/signed_batch\.py$|tx_types/setup/_prepare\.py$|tx_types/types\.py$|signed_batch/.*(revoke|archive)'`.
  Already read for it: `wb-m6b.zip` (`client.py` prepare/execute, `amulet_preapproval.py`).

---

## 3. Achieved

| Date | What |
|---|---|
| 28 Oct – 3 Nov | Milestones 1–3 (see the 3 Nov handover in git history) |
| 4–6 Nov | Milestone 5, the agent API (`v0.1.0-m5`); milestone 4, first half and card A |
| 6–7 Nov | Milestone 4, cards B–D (PR #8, `v0.1.0-m4`): jobs, submissions, the 20 database rules tested by name, the daily-limit property test, the docs batch |
| 9 Nov | Milestone 6, the organisation's API contract (ADR 0006): 19 planned routes with worked examples, both ways in (API key, a person's token), roles, signing requests that carry their content; `spec_check` API-12, API-13 |
| 9 Nov | Milestone 6, the code (ADR 0007; PR #11, `0d79d97`): `lg_core::org_key`; `lg_rail::Authority`; `lg_canton::CantonAuthority`; migration 0003; repositories for organisations, API keys, rail accounts, signing requests; `lg_engine::{keys, organisation_api, onboarding, admin}`; four organisation routes; `lg-runtime`; `liquid-gate-api` |
| 10 Nov | Milestone 8, card D: `payment_status` and the fee quote; `Admission` is the agent's engine (`AgentApi`); `LG_CANTON_FEES`; `lg_runtime::engines` (one pool); `lg_api::app`; `serve` answers the agent's routes; `lg_store::request_nonces`; `find_payment` returns the instrument's decimals; `lg-scenarios`' first test; FEE-02, STS-01..02, RUN-02 active. ADR 0008 accepted |
| 10 Nov | Milestone 8, card C: `Admission::submit_payment` (one transaction: authenticate writing nothing, the delegation's row lock, repeats, the checks, the intent, budget holds in id order, the decision); `lg_store::admission` (7 reads); ADM-01..03, ADM-13..16 active (8 L1 tests) |
| 10 Nov | Milestone 8, card B: `lg_engine::admission::checks`: `decide` and `next_nonce` over a `Snapshot`, the order of D88 steps 3–12; ADM-04..12 active (10 tests) |
| 10 Nov | Milestone 8, card A: ADR 0008 (D81–D98, proposed); 22 scenarios (ADM-01..18, FEE-02, STS-01..02, RUN-02), all pending; reasons `expiry_too_long` and `too_many_pending` (spec and `lg_core::Reason`); a 401 and its worked case on `POST /v1/payments`; the agent's payments list moved to milestone 11 |

Counts on 10 Nov: 200 tests with card D, 1 ignored (LNT-01); 175 scenarios, 5
pending (ADM-17..18 in milestone 9, ACC-03 in 7, SGN-05 in 10, LNT-02 on LocalNet); 20 reasons; 24 HTTP cases, 15 planned routes; 61 saved queries in
`crates/lg-store/.sqlx`; migrations 0001–0003; ADRs 0000–0008.

---

## 4. Decisions (index)

D1–D33: the 3 Nov handover (git history) and ADRs 0001–0003. **D34–D65: ADR 0005.
D66–D73: ADR 0006. D74–D80: ADR 0007. D81–D98: ADR 0008.**

| # | In short |
|---|---|
| D34–D58 | Storage, process and the agent API (ADR 0005) |
| D59–D65 | Jobs and submissions (ADR 0005) |
| D66–D73 | The organisation's API (ADR 0006) |
| D74–D80 | Milestone 6 built narrow (ADR 0007) |
| D81–D85 | Plan: what needs no one else first (8, `k256`, 10; tags of 3 and 6 when LocalNet runs); C8's questions batched; `k256` after 8; four cards, holdings to 9; the payments list to 11 |
| D86–D98 | Admission: nothing recorded before authentication; one decision per payment id; the order of checks; one agent at a time (delegation lock, then budgets by id); the next nonce; at most 20 queued; expiry with 60 s margin and 30 s skew; fees from a setting, each held on its own instrument's budget; instruments checked here; duplicates; pure decision, limits in the store; `payment_status`; two new reasons |

Open: Rust 1.91.1 vs newer (sqlx 0.9 needs 1.94); per-agent allowlists; Arc account-nonce
reuse after a definite rejection; a body on `AgentRequest`; logging; the multi-hash
signature format (`RAW` or `CONCAT`); a signing request's lifetime (10 minutes for now);
who submits payments (§6); what C8's execute checks about fee legs; the model's
self-reported name (milestone 10).

---

## 5. What C8 has told us

From the DAR (3 Nov): revoke is the user's (owner-only, on-ledger); execute checks nonce,
expiry, signature, memo = reason, fee legs; a grouped batch is all-or-nothing; the
instrument allowlist check is commented out in `validateInput` (admission must enforce
instruments); v119-0.0.2 exists, unreviewed.

From wallet-backend (9 Nov): deposits are a `TransferPreapprovalProposal` signed once by
the party, provider C8's validator, which accepts it; cETH needs C8's separate auto-accept
contract (migration 0017).

From Kate at C8 (10 Nov, Slack):

- **Instrument allowlist:** off on purpose; it is moving into C8's database as a setting.
  So the ledger will never check instruments: admission does (D94).
- **Transfer preapproval:** she thinks it doesn't expire, and that if it did, a new one
  would be needed (their validator doesn't renew it). She sounded unsure. From memory,
  unchecked: Splice's `TransferPreapproval` may carry an expiry and a renew choice for the
  provider. Check on LocalNet; it only affects milestone 7.
- **Ledger rights:** she asked who the "user" is, and said we may not need it, depending
  on the architecture. The real question is who submits payments (§6).
- **What changed in v119-0.0.2:** not answered.

---

## 6. Blockers and open items

**Questions for C8, held until we've done all we can without them (D82).** A draft reply
to Kate covering 1–3 was written on 10 Nov.

1. **Who submits payments?** (A) Our backend's ledger user on C8's participant acts as
   C8's validator party, reads as our parties, runs interactive submissions and allocates
   external parties; or (B) C8 batches and submits our signed payments for us. We lean to
   A: each payment's budget and outcome stay in one place. B changes milestone 9 and
   drops the holdings (ADM-17..18).
2. **Preapproval:** does the contract have an expiry (`expiresAt`)? How long? Would C8's
   validator accept a new proposal from the party the same way?
3. **DAR:** build against v119-0.0.2? A changelog or the Daml source?
4. **Fee legs:** what does execute check about them (D93)?

| Item | Blocks | Owner |
|---|---|---|
| Who submits payments (question 1) | 9 (holdings included), 7, 11 | Yash → C8 |
| C8's Wallet SDK docs (introduction, API) | Deciding where it fits | Yash |
| LocalNet running (Docker + Splice, Canton 3.4.x) | Tags `v0.1.0-m3`, `v0.1.0-m6`; milestones 7, 9 live | Yash |
| Preapproval expiry (question 2); cETH deposits in v0.1? | 7 | Yash → C8 |
| DAR v119-0.0.2 (question 3) | 7, 9 | Yash → C8 |
| Keycloak access to C8's participant | 11 | C8 |

---

## 7. Repo map (10 Nov)

```
Cargo.toml, rust-toolchain.toml, deny.toml   workspace (edition 2024, Rust 1.91.1)
.github/workflows/ci.yml   rust (fmt, clippy, tests with Postgres, SQLX_OFFLINE), architecture (archcheck, scenarios, spec), deny
crates/lg-core/            amount, canton_v3, scheme, payment (20 reasons), request_v1, org_key
crates/lg-rail/            Rail, Authority, LedgerError, retry
crates/lg-canton/          participant client, errors, HTTP, Keycloak tokens, CantonAuthority
crates/lg-store/           migrations/0001–0003, .sqlx/ (61), src/{error,ids,units,lease,admission,budgets,intents,reservations,decisions,request_nonces,jobs,submissions,organisations,api_keys,rail_accounts,signing_requests}.rs, tests/{l1_invariants,l1_money,l1_jobs_submissions,l1_onboarding}.rs
crates/lg-engine/          admission/{admit,checks,status}, agent_api (port), organisation_api (port), onboarding, keys, admin; tests/{l1_onboarding,l1_admission}.rs
crates/lg-api/             routes (agent), organisation, dto, org_dto; tests/{l0_agent_routes,l0_organisation_routes}.rs
crates/lg-runtime/         config (environment, LG_CANTON_FEES), tokens, engines, admin
apps/api/                  liquid-gate-api: serve (agent and organisation routes, /healthz), admin commands
tests/scenarios/           lg-scenarios: tests/l1_serve.rs (the API as serve runs it)
crates/lg-{canton-api,worker}, apps/worker   placeholders
tests/testkit/             agent_key, org_key, fake_rail, fake_authority, conformance, db
tests/golden/              canton_v3/, lg_request_v1/
spec/                      agent-tools.json, reasons.json (20), api.openapi.json (built and planned routes), README.md
tools/                     archcheck/, scenarios_check.py, spec_check.py, crate_age_check.py (retired), interop/
dev/                       compose.yml (Postgres 18 on 127.0.0.1:55432), local.env, README.md (the API's settings)
docs/                      BUILD_README.md, architecture.md, scenarios.md (175), adr/0000–0008
```
