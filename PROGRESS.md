# Liquid Gate — Progress (handover)

> **Next chat: before anything else, ask Yash for the repo zip** and wait for it. Do not
> write code from memory or from this file alone. Yash makes the zip from the branch
> being worked on (milestone 10: `v1-m10/sdk`, made from `main`):
>
> ```bash
> cd "$(git rev-parse --show-toplevel)" && git switch v1-m10/sdk \
> && git archive --format=zip -o ~/liquid-gate.zip HEAD
> ```
>
> The BUILD_README is in the repo (`docs/BUILD_README.md`). Read §0 first: it says how
> Yash wants to work.

**Last updated:** 26 Dec 2026 · **Phase:** v0.1, Canton · **Done:** milestones 1–6, 8 and
10 · **Now:** milestones 7 (agents and deposits) and 9 (sending and settling payments),
in one pull request from `claude/project-thread-jpnyhj` (ADR 0010) · **Next:** the
complete run on LocalNet (LNT-02), then the UI/UX

---

## 0. Working agreement

- Plain, short English. Bullets. Story before detail. No filler. Answer the question
  asked; one component per reply; end every reply with **Achieved / Next**.
- **Files (changed 9 Nov):** plain files only, **no apply scripts** ("just give me the
  file"). Whole files, never fragments. Name each card after its path with `/` → `-`, and
  add `.txt` to code files (`.rs`, `.toml`, `.sql`): browsers don't save `.rs` downloads.
  Give one `cp` block that puts every file in place, dropping the `.txt`
  (`cp ~/Downloads/crates-lg-api-src-lib.rs.txt crates/lg-api/src/lib.rs && …`). For a
  one-line fix, show the before and after and let Yash edit it. **(11 Nov)** The browser
  renames `.toml` downloads, so a `.toml` or a new folder comes in a zip holding the files
  at their paths (`unzip -o ~/Downloads/NAME.zip -d .`), or as a before/after edit.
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
- **C8 (D82):** questions for C8 are collected in §6 and sent in one
  message once we've done all we can without them.
- Git: default branch `main`; branches `v1-m<N>/<topic>`; tags `v0.1.0-m<N>`;
  Conventional Commits. CI runs on pull requests and pushes to `main` only, so open a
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
&& sdk/python/.venv/bin/pytest -q sdk/python \
&& cargo deny check \
&& echo "ALL GREEN"
```

The SDK's environment, once per machine:
`python3 -m venv sdk/python/.venv && sdk/python/.venv/bin/pip install -e 'sdk/python[test]'`.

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
| Nothing: done | 1, 2, 4, 5, 8 (tagged); 0, except LocalNet |
| Nothing: done | 10 (once tagged); the `k256` card (merged) |
| Only LocalNet (ours, not C8) | Tags of 3 and 6 (code merged); the live run of 7 and 9 (code written) |
| C8's answer on who submits payments | Nothing until 11: 9 is built on "we do" (option A, §6). Option B would change it |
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
| 8 | Admission (A2): implements `AgentApi`; `serve` answers the agent's routes | **Done**, `v0.1.0-m8` (PR #13, `5e05a4d`) |
| 10 | Python SDK: `pay()`, `payment_status()`, the model's tools, `agent init` | **Delivered** (§2.1): PR, merge, tag `v0.1.0-m10`. The organisation's `org` tool moved to 7 (D111) |
| 7 | Agents and deposits: prepare, sign, execute (D75); the organisation's signing tool (SGN-05, D111); the SDK's config file | **Written** (ADR 0010), tested to L3; LNT-02 on LocalNet to close it |
| 9 | Drain, reconcile, confirmations; the holdings (ADM-17..18); the worker | **Written** (ADR 0010), tested to L3, on the assumption that we submit payments; LNT-02 to close it |
| 11 | Testbed on DevNet + decisions export; the agent's payments list (D85) | Needs C8's Keycloak and ledger rights. **v0.1 done** |
| 12–16 | Second rail: Arc | Parked until v0.1 is done (v0.2) |

**Left for v0.1:** milestone 11 (C8's Keycloak and ledger rights), and four tags that need
only LocalNet (3, 6, 7, 9). Then five for v0.2 (12–16).

---

## 2. Next

### 2.1 Milestone 10: the Python SDK (ADR 0009), delivered 11 Nov, branch `v1-m10/sdk`

`sdk/python`: the package `liquidgate` (one dependency, `cryptography` 50.0.2). Signing
(Canton v3, `lg/request/v1`, RFC 6979 low-s) passes the golden vectors from
`tests/golden/`; `Agent.pay` and `Agent.payment_status` retry under the same id and
re-sign what `sdk_retries` marks; `tool_definitions` and `call` for OpenAI/Ollama and
Anthropic; `liquidgate agent init`. 44 tests (L0, and L3 against a stub of the agent
routes that checks every signature). CI: a `sdk` job on Python 3.10 and 3.12, and a step
proving Rust and Python sign the same bytes. The spec gained the 422 the status route
already answers for a refused payment. **To close it:** PR, CI green, merge, tag
`v0.1.0-m10`.

### 2.2 Milestones 7 and 9: agents and payments (ADR 0010), written 26 Dec

An organisation opens its account, registers its agent and accepts deposits, signing with
`liquidgate org`; the agent pays; `liquid-gate-worker` sends the payment and settles it.
RUN-03 runs all of it through the HTTP API with the worker beside it, on a scripted
ledger. **To close it:** the same run on LocalNet (LNT-02), then tags `v0.1.0-m7` and
`v0.1.0-m9`.

New to run it: `CANTON_PROVIDER_PARTY`, `CANTON_DSO_PARTY`, `CANTON_REGISTRY_URL`
(`dev/README.md`), `liquid-gate-api admin setup-canton` once per network, and
`liquid-gate-worker` beside the API.

### 2.3 The ledger track

- **C8:** the questions in §6, sent together (D82).
- **LocalNet** (Docker + Splice, Canton 3.4.x): LNT-01 → tag `v0.1.0-m3`; LNT-02 → tags
  `v0.1.0-m6`, `-m7`, `-m9`. Run it with `tests/localnet/README.md`. Accounts, agents and
  the signature format are already checked on a plain Canton 3.4.8 node. Also check
  whether Splice's `TransferPreapproval` has an expiry and a renew choice (§5).
- **Known limits, before real use** (ADR 0010, "Consequences"): one payment in flight per
  organisation that has one big holding; accounts with more than 200 holdings can't be read.

---

## 3. Achieved

| Date | What |
|---|---|
| 26 Dec | Milestones 7 and 9 (ADR 0010, D112–D131): migration 0004; `lg_rail::Ledger`; `lg_canton::{ledger, rail, registry}`, `CantonAuthority` becomes `Canton`; `lg_engine::{agents, grants, funds, payments, chore}`; `lg-worker` and `liquid-gate-worker`; seven organisation routes; `admin setup-canton`; `liquidgate org` (SGN-05) with vectors from Digital Asset's packages; 28 scenarios active |
| 28 Oct – 3 Nov | Milestones 1–3 (see the 3 Nov handover in git history) |
| 4–6 Nov | Milestone 5, the agent API (`v0.1.0-m5`); milestone 4, first half and card A |
| 6–7 Nov | Milestone 4, cards B–D (PR #8, `v0.1.0-m4`): jobs, submissions, the 20 database rules tested by name, the daily-limit property test, the docs batch |
| 9 Nov | Milestone 6, the organisation's API contract (ADR 0006): 19 planned routes with worked examples, both ways in (API key, a person's token), roles, signing requests that carry their content; `spec_check` API-12, API-13 |
| 9 Nov | Milestone 6, the code (ADR 0007; PR #11, `0d79d97`): `lg_core::org_key`; `lg_rail::Authority`; `lg_canton::CantonAuthority`; migration 0003; repositories for organisations, API keys, rail accounts, signing requests; `lg_engine::{keys, organisation_api, onboarding, admin}`; four organisation routes; `lg-runtime`; `liquid-gate-api` |
| 11 Nov | Milestone 10, the Python SDK (ADR 0009, D99–D111): `liquidgate` signing, agent, tools, CLI; SDK-01..11 active (44 tests); CI `sdk` job and the same-bytes check; the 422 on `GET /v1/payments/{id}` in the spec |
| 11 Nov | The `k256` card merged (PR #14, `efde1e8`). ADR 0002 done: `k256` 0.14, `ed25519-dalek` 3.0, three pins, the advisory ignore removed |
| 11 Nov | Milestone 8 merged (PR #13, `5e05a4d`), tag `v0.1.0-m8`. Cards: A `444a635`, B `27af872`, C `5175050`, D `1151517` |
| 9–11 Nov | Milestone 8, card D: `payment_status` and the fee quote; `Admission` is the agent's engine (`AgentApi`); `LG_CANTON_FEES`; `lg_runtime::engines` (one pool); `lg_api::app`; `serve` answers the agent's routes; `lg_store::request_nonces`; `find_payment` returns the instrument's decimals; `lg-scenarios`' first test; FEE-02, STS-01..02, RUN-02 active. ADR 0008 accepted |
| 9–11 Nov | Milestone 8, card C: `Admission::submit_payment` (one transaction: authenticate writing nothing, the delegation's row lock, repeats, the checks, the intent, budget holds in id order, the decision); `lg_store::admission` (7 reads); ADM-01..03, ADM-13..16 active (8 L1 tests) |
| 9–11 Nov | Milestone 8, card B: `lg_engine::admission::checks`: `decide` and `next_nonce` over a `Snapshot`, the order of D88 steps 3–12; ADM-04..12 active (10 tests) |
| 9–11 Nov | Milestone 8, card A: ADR 0008 (D81–D98, proposed); 22 scenarios (ADM-01..18, FEE-02, STS-01..02, RUN-02), all pending; reasons `expiry_too_long` and `too_many_pending` (spec and `lg_core::Reason`); a 401 and its worked case on `POST /v1/payments`; the agent's payments list moved to milestone 11 |

Counts on 26 Dec: 233 Rust tests and 59 Python, 1 ignored (LNT-01); 214 scenarios, 1
pending (LNT-02, on LocalNet); 20 reasons; 38 HTTP cases, 8 planned routes; 93 saved
queries in `crates/lg-store/.sqlx`; migrations 0001–0004; ADRs 0000–0010.

---

## 4. Decisions (index)

D1–D33: the 3 Nov handover (git history) and ADRs 0001–0003. **D34–D65: ADR 0005.
D66–D73: ADR 0006. D74–D80: ADR 0007. D81–D98: ADR 0008. D99–D111: ADR 0009.
D112–D131: ADR 0010.**

| # | In short |
|---|---|
| D34–D58 | Storage, process and the agent API (ADR 0005) |
| D59–D65 | Jobs and submissions (ADR 0005) |
| D66–D73 | The organisation's API (ADR 0006) |
| D74–D80 | Milestone 6 built narrow (ADR 0007) |
| D81–D85 | Plan: what needs no one else first (8, `k256`, 10; tags of 3 and 6 when LocalNet runs); C8's questions batched; `k256` after 8; four cards, holdings to 9; the payments list to 11 |
| D99–D111 | The SDK: pure Python with `cryptography`; RFC 6979 low-s, the golden vectors from `tests/golden/`; UUIDv7 payment ids first; retries under the same id; re-signs what `sdk_retries` marks; the next nonce from answers; 5-minute expiry; the config file is the organisation's; tools from bundled `spec/` copies; the model sees labels only; its mistakes refused locally; `agent init`; SGN-05 to milestone 7 |
| D86–D98 | Admission: nothing recorded before authentication; one decision per payment id; the order of checks; one agent at a time (delegation lock, then budgets by id); the next nonce; at most 20 queued; expiry with 60 s margin and 30 s skew; fees from a setting, each held on its own instrument's budget; instruments checked here; duplicates; pure decision, limits in the store; `payment_status`; two new reasons |
| D112–D131 | Agents and payments: one question decides every unknown outcome (what became of this command?); the command id before the signature; one signature registers; receivers are the organisation's; revoking stops at once; holdings reserved at admission; look, lock, send; smaller batches find the bad payment; the ledger's record first, the nonce second; only direct transfers; the worker is loops only; the signing tool trusts only what it decodes |

Open: Rust 1.91.1 vs newer (sqlx 0.9 needs 1.94); per-agent allowlists; Arc account-nonce
reuse after a definite rejection; a body on `AgentRequest`; logging; a signing
request's lifetime (10 minutes for now); who submits payments (§6); the model's
self-reported name (milestone 10); holding maintenance (splitting one big holding).

---

## 5. What C8 has told us

From the DAR (3 Nov): revoke is the user's (owner-only, on-ledger); execute checks nonce,
expiry, signature, memo = reason, fee legs; a grouped batch is all-or-nothing; the
instrument allowlist check is commented out in `validateInput` (admission must enforce
instruments); v119-0.0.2 exists, unreviewed.

From wallet-backend (9 Nov): deposits are a `TransferPreapprovalProposal` signed once by
the party, provider C8's validator, which accepts it; cETH needs C8's separate auto-accept
contract (migration 0017).

From Kate at C8 (9–11 Nov, Slack):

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
to Kate covering 1–3 was written this week.

1. **Who submits payments?** (A) Our backend's ledger user on C8's participant acts as
   C8's validator party, reads as our parties, runs interactive submissions and allocates
   external parties; or (B) C8 batches and submits our signed payments for us. We lean to
   A: each payment's budget and outcome stay in one place. **Milestone 9 is built on A**
   (26 Dec); B would replace its sending half and drop the holdings (ADM-17..18).
2. **Preapproval:** does the contract have an expiry (`expiresAt`)? How long? Would C8's
   validator accept a new proposal from the party the same way?
3. **DAR:** build against v119-0.0.2? A changelog or the Daml source?
4. ~~**Fee legs:** what does execute check about them (D93)?~~ Answered by the DAR's own
   source (26 Dec): per instrument, the fees charged must sum to exactly what was signed.

| Item | Blocks | Owner |
|---|---|---|
| Who submits payments (question 1) | 11; 9 is built on option A | Yash → C8 |
| C8's Wallet SDK docs (introduction, API) | Deciding where it fits | Yash |
| LocalNet running (Docker + Splice, Canton 3.4.x) | Tags `v0.1.0-m3`, `-m6`, `-m7`, `-m9` | Claude (26 Dec) |
| Preapproval expiry (question 2); cETH deposits in v0.1? | 7 | Yash → C8 |
| DAR v119-0.0.2 (question 3) | 7, 9 | Yash → C8 |
| Keycloak access to C8's participant | 11 | C8 |

---

## 7. Repo map (26 Dec)

```
Cargo.toml, rust-toolchain.toml, deny.toml   workspace (edition 2024, Rust 1.91.1)
.github/workflows/ci.yml   rust (fmt, clippy, tests with Postgres, SQLX_OFFLINE, Rust and Python sign the same bytes), architecture (archcheck, scenarios, spec), sdk (Python 3.10 and 3.12), deny
crates/lg-core/            amount, canton_v3, scheme, payment (20 reasons), request_v1, org_key
crates/lg-rail/            Ledger, Rail, Authority, LedgerError, retry
crates/lg-canton/          participant client, errors, HTTP, Keycloak tokens; Canton: ledger, authority, rail, registry; tests/{l3_http,l3_authority,l3_rail,l4_localnet}.rs
crates/lg-store/           migrations/0001–0004, .sqlx/ (93), src/{error,ids,units,lease,admission,budgets,intents,reservations,decisions,request_nonces,jobs,submissions,organisations,api_keys,rail_accounts,signing_requests,instruments,agents,receivers,drains}.rs, tests/{l1_invariants,l1_money,l1_jobs_submissions,l1_onboarding}.rs
crates/lg-engine/          admission/{admit,checks,status}, agent_api (port), organisation_api (port), onboarding, agents, grants, funds, payments, chore, keys, admin; tests/{l1_onboarding,l1_admission,l2_agents,l2_payments}.rs
crates/lg-api/             routes (agent), organisation, dto, org_dto; tests/{l0_agent_routes,l0_organisation_routes}.rs
crates/lg-runtime/         config (environment, LG_CANTON_FEES), tokens, engines, chores, admin
crates/lg-worker/          the loops: Worker, Pace
apps/api/                  liquid-gate-api: serve (agent and organisation routes, /healthz), admin commands
apps/worker/               liquid-gate-worker: sends and settles payments, finishes signed actions
tests/scenarios/           lg-scenarios: tests/{l1_serve,l2_complete_run}.rs
tests/localnet/            the complete run on LocalNet (LNT-02), on demand
sdk/python/                liquidgate: amounts, canton_v3, request_v1, keys, config, http, spec, agent, tools, org, canton_signing, protobuf, cli; tests/ (59, stub_api.py)
crates/lg-canton-api/      placeholder
tests/testkit/             agent_key, org_key, fake_rail, fake_authority, conformance, db
tests/golden/              canton_v3/, lg_request_v1/, canton_signing/
spec/                      agent-tools.json, reasons.json (20), api.openapi.json (built and planned routes), README.md
tools/                     archcheck/, scenarios_check.py, spec_check.py, crate_age_check.py (retired), interop/
dev/                       compose.yml (Postgres 18 on 127.0.0.1:55432), local.env, README.md (the settings)
docs/                      BUILD_README.md, architecture.md, scenarios.md (214), adr/0000–0010
```
