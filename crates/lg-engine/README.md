# lg-engine

**Job:** every use case: onboarding, agent registration and revocation, admission (A2),
drain (A3), reconcile (A4), confirmations. Decides *what* happens; `lg-api` and
`lg-worker` only carry requests in and answers out (P4).

**Must never:** speak HTTP; name a chain or depend on a rail adapter (it sees rails only
through `lg-rail`); hold a DB transaction open across a network call (rule 2).

**Built in:** milestone 5 (the `AgentApi` port), 6 (onboarding), then 7–9.
**Tested at:** L1, L2.

| Module | Gives you |
|---|---|
| `agent_api` | `AgentApi`: what an agent can ask (a fee quote, a payment, a payment's status) and every answer it can get. Admission implements it in milestone 8; until then `lg-api` is tested against a fake |
| `organisation_api` | `OrganisationApi`: authenticate, open an account, read it, read a signing request, sign it; the views and `OrgError` |
| `onboarding` | `Onboarding`: those use cases over Postgres and an `lg_rail::Authority` (ADR 0007) |
| `keys` | API keys: `mint`, `Pepper` (HMAC-SHA-256), `mode_of`, `account_hint` |
| `admin` | The operators' commands: an organisation with its first owner and key; another key; revoke one |
