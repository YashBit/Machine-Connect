# 0007 — Milestone 6: onboarding, built narrow (D74–D80)

- **Status:** accepted
- **Date:** 2026-11-09
- **Deciders:** Yash ("let's build it", on the trimmed scope), Claude (proposed)

## Context

ADR 0006 fixed the organisation's API for milestones 6–8 and the website. Building all
of milestone 6 as first sketched meant six cards: sign-up with invites, API-key routes,
dashboard lists, deposits, a job runner, and the wiring. Most of that serves the website,
which comes after milestone 9 (D1). Milestone 6's test is narrower: an organisation gets
an API key and a Canton party only it can sign for.

## Decision

| # | Decision |
|---|---|
| D74 | **In v0.1, Liquid Gate's operators make organisations and API keys** with an admin command: `liquid-gate-api admin` with `create-organisation`, `create-api-key` or `revoke-api-key`. Self-serve sign-up, the API-key routes, `/v1/me` and the list routes are tagged `"website"` in the spec. |
| D75 | **Milestone 6 signs one thing: the party's topology.** Deposits (`accept_deposits`) move to milestone 7, beside registering and revoking agents: all three are interactive submissions (prepare, sign, execute), so that machinery is built once. |
| D76 | **Allocation runs inline after the signature.** An unknown outcome is finished on the next read of the account or the request: if the party is visible, done; if not, the stored signed topology is sent again, which can't make a second party. A lease stops two readers doing it at once. The worker's job runner arrives with the drain (milestone 9). |
| D77 | **The rail side of the organisation's signed actions is `lg_rail::Authority`** (propose an account, read the ledger's position, open the account, does it exist). `lg-canton` implements it; `lg-engine` sees only the trait, so it never names Canton (rule 9). |
| D78 | **API keys are `lg_live_` or `lg_test_` plus 64 lowercase hex characters**: 256 bits from the operating system, shown once, stored as HMAC-SHA-256 under a versioned pepper from configuration. A bearer token that isn't an API key is refused until person tokens arrive with the website. |
| D79 | **Ed25519 is checked with `ed25519-dalek` 2.2.0** (9 Jul 2025), strictly (`verify_strict`). 3.0 sits on RustCrypto's next line (`sha2` 0.11), so it waits for `k256` 0.14; both move together. |
| D80 | **The API applies the migrations when it starts** (`lg_store::MIGRATOR`), so a deployment can't run against an older schema. |

A signing request is stored in `signing_requests` (migration 0003), one per submission:
its id is the submission's and the ledger command's, and its status is read from the
submission's (`lg-store/src/signing_requests.rs`). What it asks never changes and its
signature is written once (triggers).

## Consequences

- The milestone is code-complete against a mock participant and Postgres; its last
  scenario, LNT-02, runs on LocalNet.
- Milestone 7 grows: deposits join it, on the same prepare-and-execute machinery as the
  delegation.
- Until the website, rotating a key is an operator's job (admin command).

## Open

- **The multi-hash signature's format.** `SIGNATURE_FORMAT_RAW`, as wallet-backend and
  BUILD_README §3.2 use. Canton 3.4 may expect `SIGNATURE_FORMAT_CONCAT` for Ed25519;
  LNT-02 on LocalNet decides (one constant in `lg-canton/src/authority.rs`).
- **The signing request's lifetime:** 10 minutes for now (`LG_SIGNING_REQUEST_TTL_SECONDS`),
  to set against how long Canton keeps a topology valid.

## Alternatives considered

- **All of milestone 6 as first sketched (six cards):** most of it serves a website that
  doesn't exist yet. Lost to D74–D76.
- **A job runner for allocation now:** the right shape for many organisations, but a
  second process to build, run and test before the drain needs it. Lost to D76.
- **The rail's onboarding methods called from `lg-api`, as BUILD_README §6 first
  sketched:** `lg-api` would then decide things (P4). Lost to D77.
