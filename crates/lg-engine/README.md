# lg-engine

**Job:** every use case: onboarding, agent registration and revocation, admission (A2),
drain (A3), reconcile (A4), confirmations. Decides *what* happens; `lg-api` and
`lg-worker` only carry requests in and answers out (P4).

**Must never:** speak HTTP; name a chain or depend on a rail adapter (it sees rails only
through `lg-rail`); hold a DB transaction open across a network call (rule 2).

**Built in:** milestone 5 (the `AgentApi` port), 6 (onboarding), 8 (admission), 7 (agents and
deposits) and 9 (payments).
**Tested at:** L0 (the admission checks), L1, L2.

| Module | Gives you |
|---|---|
| `admission` | Admission (A2, ADR 0008), the engine behind the agent's routes (`AgentApi`). `Admission::submit_payment`: authenticate writing nothing, lock the delegation, catch a repeat, check, hold the budgets in id order, record the decision, in one transaction. `checks`: steps 3–12 of D88 as one pure function, `decide`, over a `Snapshot`; the first failing check gives the `Reason`. `status`: `payment_status` (`lg/request/v1`, a fresh timestamp, a nonce used once) and the fee quote |
| `funds` | Choosing holdings for a payment: largest first, among those free (D119) |
| `payments` | `Payments`: sending admitted payments (A3) and settling them (A4), as the chores `SendDue` and `SettleDue` (D120–D125) |
| `agent_api` | `AgentApi`: what an agent can ask (a fee quote, a payment, a payment's status) and every answer it can get. Admission implements it |
| `organisation_api` | `OrganisationApi`: authenticate, open an account, read it, read a signing request, sign it; accept deposits; register, read and revoke agents; the views and `OrgError` |
| `onboarding` | `Onboarding`: those use cases over Postgres and an `lg_rail::Authority` (ADR 0007). `agents`: registering, reading and revoking agents (D114–D117). `grants`: every prepared transaction an organisation signs, from asking to settled, and deposits; the chore `SettleSigned` (D112, D113, D118) |
| `chore` | `Chore`: what the worker runs; `Progress`: how a pass went |
| `keys` | API keys: `mint`, `Pepper` (HMAC-SHA-256), `mode_of`, `account_hint` |
| `admin` | The operators' commands: an organisation with its first owner and key; another key; revoke one; list an instrument |
