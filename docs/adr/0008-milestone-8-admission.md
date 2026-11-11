# 0008 — Milestone 8: admission (D81–D98)

- **Status:** accepted (with milestone 8, PR #13)
- **Date:** 2026-11-10
- **Deciders:** Yash (the order, the five cards, C8's questions held back), Claude (the
  admission rules, proposed)

## Context

Milestone 8 builds admission (A2, BUILD_README §3.4): the engine behind the agent routes
that milestone 5 built against a fake. Every signed payment is either let in (checked,
budget held, holdings reserved, queued) or refused with a reason. Nothing reaches the
ledger yet; the drain is milestone 9.

On Canton the delegation caps nothing (§2 "Limits"), and C8's DAR doesn't check the
instrument: C8 confirmed on 10 Nov that its allowlist is moving into their database. So
admission is the only limit on what an agent can spend.

wallet-backend's `SignedIntentPool.admit` (`common/services/signed_batch/pool.py`, commit
`457cac2`) checks four things: expiry, the nonce chain, a cap on queued payments, and the
signature. Three of its ideas are ported (D90, D91, and the resend rule in D87).
Everything else here is new. `pool.py` has no unit tests at that commit.

C8 also left one question open on 10 Nov: whether Liquid Gate submits payments itself or
C8 submits them for us. That decides the drain (milestone 9) and holding reservations, not
the checks.

## Decision

### Plan and process

| # | Decision |
|---|---|
| D81 | **What needs no one else comes first** (Yash, 10 Nov: quick wins). Milestone 8 (cards A–D), then the `k256` card (D83), then milestone 10 (the Python SDK). The tags of milestones 3 and 6 land whenever LocalNet runs, beside the rest. Then the questions go to C8 (D82), and 7, 9 and 11 follow its answers. Milestone 7 can move up if LocalNet runs before C8 answers: it can be built and tested there with the DAR we already hold (v119-0.0.1, the one on DevNet). Milestone numbers are unchanged. |
| D82 | **Questions for C8 are collected** in PROGRESS §6 and sent in one message once we have done everything we can without them. |
| D83 | **The `k256` card (ADR 0002) moves** to right after milestone 8 merges, and at the latest before anything runs on DevNet (milestone 11). Waiting is safe for the reason ADR 0002 gives: the backend only verifies, over public inputs. Until then, no crate imports `k256` outside `lg-core` and the testkit, so the upgrade stays small. |
| D84 | **Four cards, so milestone 8 doesn't wait on C8.** A: this ADR, the scenarios, the reasons, the spec. B: the checks, as a pure function (L0). C: `submit_payment` in one transaction (L1). D: `fee_quote`, `payment_status`, and serving the agent routes. Holding reservations (ADM-17, ADM-18) depend on who submits payments, so they move to milestone 9, which that answer shapes anyway. |
| D85 | **`GET /v1/agents/{agent_id}/payments` moves to milestone 11**, beside the decisions export. It reads the record admission writes; nothing in milestone 8 needs it. |

### Admission

| # | Decision |
|---|---|
| D86 | **Nothing is recorded before the payment is authenticated.** Admission finds the delegation by rail and registration id, reads the signed fields with the decimals of instruments we list, and verifies the signature with the delegation's key. Until that passes, a failure writes nothing: an unknown registration id or a bad signature is unauthenticated (401); an unknown rail or a field `lg-core` can't read is refused `invalid_request`; an instrument we don't list is refused `no_budget`. A decision under an agent's payment id is that agent's record; otherwise anyone who knows a registration id could write refusals into it. |
| D87 | **One decision per authenticated payment id, and the first stands.** The same payment again (same id, same signature) gets the first answer, as the payment stands now, including when two copies race (the unique index keeps one, as in `pool.py`). A different payment under a used id is `invalid_request` and changes nothing. The decision keeps the submitted payment with its signature (`decisions.request`), so a repeat of a refused payment is recognised the same way as one of an admitted payment. |
| D88 | **The checks run in a fixed order, and the first that fails gives the reason:** (1) authenticity (D86); (2) repeat (D87); (3) the signed sender and provider are the delegation's, else `invalid_request`; (4) agent and delegation: pending or not yet on the ledger is `agent_not_active`, revoked or archived is `agent_revoked`; (5) the rail account is active, else `rail_not_funded`; (6) the receiver is on the allowlist, else `receiver_not_allowed`; (7) the agent has a budget for the instrument, else `no_budget`; (8) expiry (D92); (9) queue (D91); (10) nonce (D90); (11) fee (D93); (12) duplicate (D95); (13) budget holds: `over_payment_limit`, `over_max_fee`, `over_daily_limit`; (14) funds: `insufficient_funds` (milestone 9, D84). What a person must fix comes before what the SDK fixes by re-signing (expiry, nonce, fee), so the SDK never re-signs a payment that would be refused anyway. |
| D89 | **One agent's payments on a rail are admitted one at a time.** Admission locks the agent's delegation row first, then budget rows in id order. The nonce chain, the queue cap and the duplicate check can't race, and two admissions can't deadlock. Locking only the budget (as `lg_store::budgets::hold` does) would serialise per instrument, not per agent. |
| D90 | **The next nonce** is one past the highest pending or draining nonce on the delegation, and never below the stored ledger nonce (wallet-backend's `next_free_nonce`, ported). Not "ledger nonce + count": a draining payment that already executed is still live until reconciled. Admission doesn't read the ledger: the drain keeps the stored nonce current (milestone 9), and a stale one can only make a payment fail, never pay twice. |
| D91 | **At most 20 payments pending or draining per delegation**, else `too_many_pending` (wallet-backend's `max_live_per_sender`). A drain takes an agent's chain whole (wallet-backend's `_group_whole_delegations`), so the cap keeps one agent's chain inside a batch's 50 legs (BAT-01). |
| D92 | **Expiry, by the database's clock** (rule 8). A payment needs at least 60 s left, the drain's preflight margin (§3.4 A3.3), else `expired`. It may stay valid at most the agent's `max_expiry_seconds` plus 30 s, else `expiry_too_long`. The 30 s absorbs clock skew: without it, an SDK signing the default 5 minutes against the default maximum of 300 s would be refused whenever its clock ran ahead of ours. |
| D93 | **Fees.** Until the fees model is decided (§8), the quote is a setting per rail, with no fee by default. A payment must sign exactly the quote's instruments, each at least the quoted amount, so a fee that fell after the SDK asked still passes; anything else is `fee_changed`. Each fee is held on the agent's budget for its own instrument, with amount zero there when it isn't the payment's instrument: no such budget is `no_budget`, and above its maximum fee is `over_max_fee`. This settles ADR 0005's open "how a fee in another instrument is held". |
| D94 | **Instruments are checked here**, because the ledger doesn't (C8, 10 Nov). A payment's instrument must be in our `instruments` table on its rail (D86), and the agent must have a budget for it (D88, step 7). |
| D95 | **Duplicates:** an intent of the same agent, with the same receiver, amount and memo, not dropped, created within the payment budget's `duplicate_window_seconds` (0 turns it off), is `possible_duplicate`. Refusals don't count: they paid nothing. |
| D96 | **The engine decides, the store keeps (P4).** Steps 3–12 are a pure function over a snapshot read inside the transaction, so each refusal is an L0 test. The budget limits stay in `lg_store::budgets::hold`, under its row lock (HLD-02..05), and admission maps its outcome. |
| D97 | **`payment_status`** needs the agent's `lg/request/v1` signature with its delegation's key, a timestamp within 5 minutes of the database's clock, and a request nonce used once (kept until that window ends). Anything else is unauthenticated and spends no nonce. A revoked agent may still ask. Pending or draining answers `pending`; executed, `settled`; dropped, `failed` with its reason; refused, `refused` with its reason; never seen, or another agent's, `not_received`. |
| D98 | **Two new reasons:** `expiry_too_long` and `too_many_pending`, both refused and not retried by the SDK (`spec/reasons.json`, `lg_core::Reason`). `POST /v1/payments` gains a documented 401 for D86. |

## Consequences

- Every refusal has a scenario (ADM-01..18, FEE-02, STS-01..02, RUN-02), written down as
  `pending`; each card turns its own to `active`. ADM-17 and ADM-18 stay pending into
  milestone 9 (D84).
- Admission holds a row lock on the delegation for one short transaction. The drain's
  writes to that row wait for it, so nothing slow may run inside (rule 2).
- Changing the fee means changing a setting and restarting, until the fees model lands.
- The RUSTSEC-2026-0387 ignore stays in `deny.toml` through milestone 8.

## Open

- **Who submits payments** (us, or C8 for us): decides milestone 9, holdings included.
- **What C8's execute checks about fee legs**, to confirm against the DAR or with C8
  before DevNet.
- **The model's self-reported name** (`decisions.model`): the SDK doesn't send one until
  milestone 10.

## Alternatives considered

- **Record every payment, authenticated or not:** lets anyone who knows a registration
  id write into an agent's record. Lost to D86.
- **Read the delegation nonce from the ledger at every admission**, as wallet-backend
  does: a network read per payment for a value the drain keeps current, while a stale
  stored nonce can't pay twice. Lost to D90.
- **An exact fee match:** refuses payments signed just before a fee fell. Lost to D93.
- **Lock only the budget row:** one agent paying in two instruments could race its own
  nonce chain and queue cap. Lost to D89.
- **Limits in the pure decision too:** a second home for checks that must stay under the
  store's row lock anyway. Lost to D96.
- **No cap on queued payments:** one agent's chain could outgrow a batch. Lost to D91.
