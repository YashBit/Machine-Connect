# 0010 — Milestones 7 and 9: agents, deposits, and payments on Canton (D112–D131)

- **Status:** proposed (accepted when its pull request merges)
- **Date:** 2026-12-26
- **Deciders:** Yash (one complete run on LocalNet before anything else, 26 Dec), Claude
  (the rules below, proposed)

## Context

Until now no agent could be registered, so every payment was a 401, and an admitted
payment stayed `pending` for ever. These two milestones close the gap: an organisation
opens its account, registers its agent, and the agent's payment reaches the ledger and
settles.

Both write to Canton, in two ways. The organisation's actions (register, revoke, accept
deposits) are *prepared transactions* it signs itself. The agents' payments are C8's
grouped submission, which the provider submits alone, since each payment carries its
agent's signature (BUILD_README §3.4).

**One assumption C8 hasn't confirmed:** our own backend submits payments (option A in
PROGRESS §6). If C8 submits them for us instead, D119–D128 change; the rest stands.

What is ported from wallet-backend (commit `457cac2`), and what changed, is written at the
top of each module that ports it: `lg-canton`'s `ledger`, `rail`, `registry` and
`authority`, `lg-engine`'s `payments`, `lg-worker`.

## Decision

### Agents and deposits (milestone 7)

| # | Decision |
|---|---|
| D112 | **One question decides every unknown outcome: what became of this command?** `lg_rail::Ledger` (`position`, `outcome`) is shared by `Rail` (payments) and `Authority` (the organisation's actions). `outcome` reads the ledger's own record since the offset written ahead: committed, rejected, or not seen. |
| D113 | **The command id comes first.** An organisation-signed action creates its submission, asks the ledger to prepare a transaction under that id, then stores what is to be signed. The id is inside the signed hash, so the ledger refuses to run it twice, and we can ask about it later. A new step, `Abandoned`, closes one that was never signed; it can't race a signature, because signing leaves the state it starts from. |
| D114 | **One signature registers an agent.** `POST /v1/agents` (owners only) records the agent, its delegation, budgets and receivers in one transaction with the signing request; nothing works until the ledger has the delegation. At least one budget; at most 100 budgets and 100 receivers. The key is stored in one form, and one key has one live delegation per organisation. The registration id is `reg-` and 128 random bits. |
| D115 | **Receivers belong to the organisation**, not to one agent (as the schema has it since milestone 4): registering an agent adds the ones it names. A label or address already used for something else is a 409 and nothing is written. Per-agent allowlists stay open. |
| D116 | **Defaults and bounds:** a payment may stay valid 300 s at most unless the registration says otherwise (up to 3600); the duplicate window is 600 s (up to 86400, 0 turns it off). |
| D117 | **Revoking stops the agent before anyone signs.** The agent is revoked in our database first, so admission and the drain refuse it at once; taking its delegation off the ledger then needs the organisation's signature. If the ledger is away the answer is 503, the agent is already stopped, and asking again gives the request. A delegation the ledger doesn't have is closed without a signature. |
| D118 | **Accepting deposits** proposes Splice's transfer preapproval to the provider, whose validator accepts and pays for it. `accepts_deposits` turns true when the preapproval is seen on the ledger, not when the proposal is signed. |

### Payments (milestone 9)

| # | Decision |
|---|---|
| D119 | **Admission reserves holdings** (ADM-17, ADM-18). They are read from the ledger before the transaction, as the organisation's own party, and enough free ones are reserved for amount and fees, largest first. Too few is `insufficient_funds`; a read that fails admits nothing and records nothing. |
| D120 | **Look, then lock, then send.** The payments waiting are noted before the ledger is read; only those are sent, so nothing is judged by a reading older than itself. Then one transaction under the delegations' locks checks, picks and writes ahead; then the submission, with no transaction open (rule 2); then one transaction records the end. |
| D121 | **The preflight** drops what can't execute any more: a revoked agent or a delegation gone (`agent_revoked`), less than 60 s left (`expired`), and an agent's payments behind a dropped one (`earlier_payment_failed`). A nonce ahead of the ledger waits. A nonce behind it, on a payment that was never sent, is dropped (`rejected_by_ledger`); on one that was sent, it is left for a person and reported, because it may have been paid. |
| D122 | **A refused batch goes back to wait, and the next one is smaller:** every clean chain together, then the oldest payment's agent alone, then 7 of its payments, then one. Only a payment refused on its own, for a ledger rule or a bad request, is dropped. A busy ledger or a token problem costs no attempt; ten counted refusals alone drop it (`too_many_attempts`). |
| D123 | **An unknown outcome records nothing.** The batch stays `draining` and nothing more of its agents is sent until it is settled. |
| D124 | **Settling asks the ledger first, the nonce second.** The ledger's record of the command decides. With no record, we ask again every 5 s for 300 s, longer than a command can still be on its way; then the delegation's nonce decides: passed, the batch executed; not passed, its payments go back to wait. |
| D125 | **Times:** a submission may take 120 s; a batch's lease is 150 s, so its sender always knows the outcome or has given up before another worker looks; the ledger refuses a repeated command for an hour. |
| D126 | **Only direct transfers.** When a receiver has no preapproval, the registry offers a two-step transfer that locks the money until the receiver accepts. That isn't a settled payment, so the payment is refused (`rejected_by_ledger`). The receivers an organisation lists must accept deposits. |
| D127 | **Every fee an agent signed goes to the provider**, in the instrument it was signed in. wallet-backend's separate fee collector isn't ported. |
| D128 | **C8's `TransferWithFee` contract is found, not configured:** the provider's oldest one for our DSO. `liquid-gate-api admin setup-canton` creates it where there is none (LocalNet), and lists Canton Coin as `CC`. |
| D129 | **The worker is loops only.** A chore does what is due and says how it went; `lg-worker` runs it again at once while there is work, waits when there is none (1 s to send, 2 s to settle, 5 s for signed actions), and backs off on trouble, up to 5 s for sending, so one organisation's trouble can't hold up another's payments. Each chore has its own loop. Several workers may run. |

### The organisation's signing tool (SGN-05)

| # | Decision |
|---|---|
| D130 | **It lives in the Python package**, as `liquidgate org`: `init`, `public-key`, `sign`, `agent-config`. It reads what would be signed with a strict decoder of its own (an unknown field is refused, never skipped), recomputes the hash, and signs only one of four known actions by the key's own party. A participant that could act without the organisation's signature, a second key, a second action, or another package under C8's name is refused. Registering needs the agent's public key from the organisation itself, so Liquid Gate can't slip in a key of its own. The vectors are made with Digital Asset's published packages, never by our own code. |
| D131 | **The agent's config comes from what was signed:** `org agent-config` takes the party, the provider and the registration id from the checked transaction, and the receivers and instruments from the organisation (D106). |

## Consequences

- A complete run works: open an account, register an agent, pay (RUN-03, on a scripted
  ledger; LNT-02 on LocalNet).
- On LocalNet (Splice 0.5.18, Canton 3.4.11; 26 Dec), with the real programs, all of it
  works: accounts, deposits, agents, payments with and without a fee, revoking. A worker
  killed while two payments were on their way paid each once.
- **A fee is a deposit too:** the provider needs a preapproval of its own before
  `LG_CANTON_FEES` is set, or every payment is refused (D126).
- **An organisation with one large holding can have one payment in flight at a time**: the
  holding is reserved whole until its payment settles. Splitting holdings (BUILD_README's
  "holding maintenance") lifts it.
- **An account with more than 200 active contracts of one kind can't be read** through the
  JSON API in one answer; the read fails closed and payments wait. It needs the paged
  read before real use.
- A worker sends for one organisation after another. One slow submission delays the next
  organisation's; more workers help.
- A dead worker's payments are settled up to 150 s later, when its lease runs out.
- `lg-canton-api` stays a placeholder (ADR 0003).

## Open

- **Who submits payments** (PROGRESS §6, question 1).
- **A preapproval expires** after 90 days on LocalNet, unless the provider renews it.
  Whether C8's validator does is question 2. Until then `accepts_deposits`, which
  is remembered once true, can be out of date after 90 days; reading it again is the fix.
- The fee legs' other side: who the fee is for once the fees model is decided.

## Alternatives considered

- **Reading the outcome from the nonce alone**, as wallet-backend's reconcile does: it
  can't tell a refusal from a command still on its way. Kept as the second question
  (D124).
- **Dropping a batch the ledger refuses:** one bad payment would fail 49 good ones. Lost
  to D122 (BUILD_README §2, "Batching").
- **Accepting two-step transfers and calling the payment pending:** it could hang for days
  with the money locked, and the model would be told nothing useful. Lost to D126.
- **Signing the hash the ledger gives:** a compromised Liquid Gate could get anything
  signed. Lost to D68 and D130.
- **A JavaScript signing tool on Digital Asset's packages:** a second language and six
  packages on the machine that holds the organisation's key. We check our decoder against
  theirs instead.
