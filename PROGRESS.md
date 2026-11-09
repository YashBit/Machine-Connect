# Liquid Gate — Progress (handover)

> **Next chat: before anything else, ask Yash for the repo zip** and wait for it. Do not
> write code from memory or from this file alone. Yash makes the zip with:
>
> ```bash
> cd "$(git rev-parse --show-toplevel)" && git switch skeleton && git pull origin skeleton \
> && git archive --format=zip -o ~/liquid-gate.zip HEAD
> ```
>
> The BUILD_README is in the repo now (`docs/BUILD_README.md`). Read §0 first: it says how
> Yash wants to work.

**Last updated:** 9 Nov 2026 · **Phase:** v0.1, Canton · **Milestone 4:** done, tag
`v0.1.0-m4` · **Milestone 5:** done, tag `v0.1.0-m5` · **Now:** milestone 6, code delivered
(`apply_m6b.py`) on `v1-m6/org-contract`: first build, then LNT-02 on LocalNet (§2.2)

---

## 0. Working agreement

- Plain, short English. Bullets. Story before detail. No filler. When Yash asks for "the
  directories and then the code", give exactly that: a tree, the files, the commands.
- **Files:** whole files only. For more than about three files, deliver one
  `apply_<name>.py` (files base64-embedded, checksummed, refuses to run on the wrong
  branch or over a changed file) plus the same files as reading cards. Card names are the
  path with `/` → `-`; always print the exact target path beside each. Apply scripts are
  never committed (`.gitignore`).
- **Who runs what:** Yash runs every build, test and check, and pastes the output. Claude
  may run only Python checks on its own new files (`spec_check`, `scenarios_check`, a
  vector generator, the apply script on a copy) and says so. Since Claude can't compile,
  it names the lines it is least sure of.
- **New dependencies:** Claude checks on crates.io that each new version (and the main
  ones it pulls in) is at least 14 days old, and gives `cargo update -p NAME --precise V`
  for any that isn't (D45).
- Every command block starts with `cd "$(git rev-parse --show-toplevel)"` and chains with
  `&&`. Docker Desktop must be running for the database, and every block that builds
  starts the database (`docker compose … up -d --wait`). Prefix `gh` with `GH_PAGER=cat`.
  No wildcards in chained commands (zsh stops on a wildcard that matches nothing).
- One component per reply. End every reply with **Achieved / Next**.
- Port from wallet-backend first, then improve; say what was ported and what changed.
  Yash's checkout: `~/Desktop/Engineering/core_projects/canton/wallet-backend`; take files
  from commit `457cac2896cadfe743d931edcb2e726dbc54999b` with `git archive`, so local
  changes there never leak in. Read so far: `wb-m4.zip` (storage), `wb-m6b.zip` and the
  onboarding files (6 and 9 Nov).
- Git: default branch `skeleton`; branches `v1-m<N>/<topic>`; tags `v0.1.0-m<N>`;
  Conventional Commits. CI runs on pull requests and on pushes to `skeleton` only, so open
  a **draft PR** with a branch's first commit. Merge with a merge commit.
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

After changing an `lg-store` query or a migration:
`sqlx migrate run --source crates/lg-store/migrations && (cd crates/lg-store && cargo sqlx prepare)`,
then commit `crates/lg-store/.sqlx` (CI builds offline from it; it fails if one is missing).

---

## 1. Milestones (numbers as in BUILD_README §7)

| # | Stage | Milestone | Status |
|---|---|---|---|
| 0 | Ground | Skeleton, CI, ledger access | Done, except LocalNet: not running yet |
| 1 | Building blocks | `lg-core`: amounts, Canton v3 message, signatures | **Done**, `v0.1.0-m1` |
| 2 | Building blocks | `lg-rail` + testkit: `Rail`, `LedgerError`, retries, `FakeRail` | **Done**, `v0.1.0-m2` |
| 3 | Building blocks | `lg-canton`: participant client, errors, token cache | **Merged**; tag after LNT-01 runs on LocalNet |
| 4 | Building blocks | `lg-store`: schema, invariants, repositories | **Done**, `v0.1.0-m4` |
| 5 | Building blocks | Agent API: what the model sees, the HTTP API, request signatures | **Done**, `v0.1.0-m5` |
| 6 | Authority | Onboarding: API keys, a Canton party only the organisation's key controls, the signing route | **Code delivered** (§2.2); LNT-02 needs LocalNet |
| 7 | Authority | Agent registration and revocation, deposits (D75): prepare, sign, execute | Needs LocalNet + C8's DAR uploaded |
| 8 | Money path | Admission (A2): implements `AgentApi::submit_payment` | Large, high risk |
| 9 | Money path | Drain, reconcile, confirmations; `Rail::submit` for Canton | Largest, highest risk; LocalNet |
| 10 | Agent and proof | Python SDK: `pay()`, `payment_status()`, `agent init`, `org …` | Must pass `tests/golden/*` |
| 11 | Agent and proof | Testbed on DevNet + decisions export | Needs C8's Keycloak and ledger rights |
| 12–16 | Second rail | Arc | Parked until v0.1 is done |

---

## 2. Next

### 2.1 Milestone 6, step 1: the organisation API contract (spec only) — written 9 Nov

Done on `v1-m6/org-contract`: 19 planned routes with 31 worked examples, both ways in,
roles, signing requests that carry their content (ADR 0006, D66–D73), `spec_check`
API-12 and API-13, milestone 6's scenarios as `pending`. What was weighed:

As milestone 5 began: agree the contract before any code. `spec/api.openapi.json` already
sketches the organisation's routes for milestones 6 and 7, but for software (the CLI)
only: every route takes the organisation's API key. The website must fit too (D1 still
holds: no UI is built until the money path works, but its API is agreed now). Decide,
with a proposed answer for each:

- **People signing in:** a session for a person (`memberships` has email and role),
  separate from the API key, which stays for software.
- **Where the organisation's signing key lives:** the CLI or the org's key service in
  v0.1; in a browser, a WebCrypto Ed25519 key that can't be exported. The backend never
  sees it (rule 5); `/v1/signing-requests/{id}` takes a signature wherever it was made.
- **Read routes for a dashboard:** lists of agents, payments and decisions; the budget's
  rolling day; the allowlist.
- **Still open in the spec (`x-open`):** the deposit preapproval (with C8) and the CLI's
  shape (`liquidgate org …`).

Output: planned routes with worked cases in the spec, `spec_check` green, milestone 6's
scenarios added as `pending`. Branch `v1-m6/org-contract`.

### 2.2 Milestone 6: the code — delivered 9 Nov (ADR 0007)

Narrowed (D74–D80): admin command instead of sign-up; deposits to milestone 7;
allocation inline, finished on the next read. Built: `lg_core::org_key`,
`lg_rail::Authority`, `lg_canton::CantonAuthority`, migration 0003 and four
repositories, `lg_engine::{keys, organisation_api, onboarding, admin}`, four routes,
`lg-runtime`, `liquid-gate-api` (serve, admin). Left: the first build and test run;
LNT-02 on LocalNet (it also settles RAW vs CONCAT for the signature); then close.

As first planned:

Builds the routes marked `"x-milestone": 6`: sign-up (invite), API keys (HMAC + pepper),
`POST /v1/rail-accounts` (a Canton external party; `onboarding.py` was read on 2 Nov;
allocation runs as a job, `lg-store::jobs`), and the signing route (D53), on
`lg-store::submissions` (the prepare guard, the write-ahead, the byte match: D59, D60).
Also the job runner in `lg-worker` and the wiring in `lg-runtime`. Built and tested on
Postgres and a mock participant (L1, L3); LocalNet only for the live step (L4).

### 2.3 Dated

- On or after 9 Nov: `lg-core` to `k256` 0.14, drop the RUSTSEC-2026-0387 ignore in
  `deny.toml` (ADR 0002); `tests/testkit/src/agent_key.rs` moves with it.

---

## 3. Achieved

| Date | What |
|---|---|
| 28 Oct – 3 Nov | Milestones 1–3 (see the 3 Nov handover in git history) |
| 4 Nov | Milestone 4, first half (PR #5): baseline migration (22 tables, every §4 invariant as a constraint or trigger, Postgres 18); `sqlx`; database errors in four outcomes; local Postgres in Docker, also used by CI; typed ids; amounts across the database in one place; budget holds and intents; testkit builders (`db::world`) |
| 4–6 Nov | Milestone 5 (PR #6, `v0.1.0-m5`): the model's two tools, 18 reasons, the HTTP spec (4 built routes, 11 worked cases, 8 planned organisation routes), `spec_check`; `lg-core::payment` and `lg-core::request_v1` with golden vectors; the `AgentApi` port; `lg-api` routes tested against a fake engine |
| 6 Nov | Milestone 4, card A (PR #7): migration 0002 (decisions by payment id); `reservations.rs`; `decisions.rs`; budget refusals as `lg_core::Reason` |
| 6–7 Nov | Milestone 4, cards B–D (PR #8, `v0.1.0-m4`). **B:** `jobs.rs` (once per request, one worker at a time, retries, reclaim), `submissions.rs` (ported from `transaction_log.py`: the prepare guard, the write-ahead, a confirmation that beats the submit answer, reconcile's lookup, history by chain), `lease.rs`; 8 scenarios. **C:** the 20 database rules each broken by name in `l1_invariants.rs`; HLD-05, a property test of the daily limit. **D:** `docs/BUILD_README.md` in the repo (milestones renumbered, §4 as built), ADRs 0004–0005, `CONTRIBUTING.md`, crate READMEs, root README, this file |

Counts on 7 Nov: 150 tests pass, 1 ignored (LNT-01); 137 scenarios, none pending; 36
saved queries in `crates/lg-store/.sqlx`; migrations 0001 and 0002.

---

## 4. Decisions (index)

D1–D33: the 3 Nov handover (git history) and ADRs 0001–0003. **D34–D65: ADR 0005**;
**D66–D73: ADR 0006**; **D74–D80: ADR 0007**:

| # | In short |
|---|---|
| D34–D44 | Storage: `sqlx` 0.8.6; Postgres 18 and UUIDv7; submissions split from their log; budget holds without totals; reservations follow intents; intents point; triggers for state and append-only; composite keys; amounts as text; migrations never change; testkit as a dev-dependency |
| D45–D47 | Process: Dependabot's cooldown instead of the local age check (ADR 0004 superseded); CI on PRs and `skeleton`; milestone 5 inserted |
| D48–D58 | Agent API: the SDK's payment id is the idempotency key; two tools, five statuses; 18 reasons; HTTP codes; the spec as JSON with worked cases; organisation routes and the one signing route; `lg/request/v1`; `lg-api` decides nothing; savepoints; a new id for a re-signed payment; decisions by payment id |
| D59 | A submission is prepared once; a failed one stays failed; a retry is a new submission |
| D60 | The write-ahead and the byte match are one move into `preflight` |
| D61 | A late or repeated step changes nothing and says where the submission is |
| D62 | Leases share out work; job moves are fenced by owner and attempt |
| D63 | Reclaiming a job counts an attempt; the last one fails as `lease_expired` |
| D64 | JSON as text, durations as milliseconds on the database's clock |
| D65 | A job's request hash covers its organisation |
| D74–D80 | **ADR 0007**, milestone 6 built narrow: operators make organisations and keys (admin command); one signature in milestone 6 (the topology), deposits in 7; allocation inline, finished on the next read; `lg_rail::Authority`; API keys `lg_live_`/`lg_test_` + 64 hex under a versioned pepper; `ed25519-dalek` 2.2; migrations at start-up |
| D66–D73 | **ADR 0006**, the organisation's API: two ways in (API key, a person's token); owners and members, easy to stop; a signing request carries its content and is never signed as a bare hash; only the signature is posted; the key stays with the organisation, not in a browser in v0.1; two signatures to open a Canton account (topology, deposits); `x-examples` on planned routes; read routes by milestone |

Open: Rust 1.91.1 vs newer (sqlx 0.9 needs 1.94); per-agent allowlists; how a fee in
another instrument is held; Arc account-nonce reuse after a definite rejection; a body
on `AgentRequest`; logging in `lg-api`.

---

## 5. What C8's DAR answered

Unchanged since 3 Nov: revoke is the user's (owner-only, on-ledger); execute checks nonce,
expiry, signature, memo = reason, fee legs; a grouped batch is all-or-nothing; the
instrument allowlist check is commented out in `validateInput` (admission must enforce
instruments; ask C8); v119-0.0.2 exists, unreviewed.

---

## 6. Blockers and open items

| Item | Blocks | Owner |
|---|---|---|
| LocalNet running (Docker + Splice quickstart, Canton 3.4.x) | Tag `v0.1.0-m3`; milestone 6's live step; milestones 7, 9 | Yash |
| Deposits: does C8's `TransferPreapproval` expire, and does C8's validator renew it? cETH deposits (C8's auto-accept) in v0.1? | 6 | Yash → C8 |
| Ledger rights for our user on C8's participant | 6, 7, 9 on DevNet | C8 |
| What changed in v119-0.0.2; is the instrument allowlist meant to be off? | 7, 9 | Yash → C8 |
| Keycloak access to C8's participant | 11 | C8 |
| `k256` 0.14, on or after 9 Nov | ADR 0002 | Claude |

---

## 7. Repo map (7 Nov)

```
Cargo.toml, rust-toolchain.toml, deny.toml   workspace (edition 2024, Rust 1.91.1)
.github/workflows/ci.yml   rust (fmt, clippy, tests with Postgres, SQLX_OFFLINE), architecture (archcheck, scenarios, spec), deny
crates/lg-core/            amount, canton_v3, scheme, payment (ids, statuses, reasons), request_v1
crates/lg-rail/            Rail, LedgerError, retry
crates/lg-canton/          participant client, errors, HTTP, Keycloak tokens
crates/lg-store/           migrations/{0001_baseline,0002_decisions_by_payment_id}.sql, .sqlx/ (36), src/{lib,error,ids,units,lease,budgets,intents,reservations,decisions,jobs,submissions}.rs, tests/{l1_invariants,l1_money,l1_jobs_submissions}.rs
crates/lg-engine/          agent_api.rs (the AgentApi port)
crates/lg-api/             src/{lib,dto,routes}.rs, tests/l0_agent_routes.rs
crates/lg-{canton-api,worker,runtime}, apps/{api,worker}   placeholders
tests/testkit/             agent_key, fake_rail, conformance, db (World builders)
tests/golden/              canton_v3/ (C8's vectors, Python interop), lg_request_v1/
spec/                      agent-tools.json, reasons.json, api.openapi.json, README.md
tools/                     archcheck/, scenarios_check.py, spec_check.py, crate_age_check.py (retired, ADR 0004), interop/
dev/                       compose.yml (Postgres 18 on 127.0.0.1:55432), local.env, README.md
docs/                      BUILD_README.md, architecture.md, scenarios.md (153), adr/0000–0007
```
