# 0006 — The organisation's API: people, roles and signatures (D66–D73)

- **Status:** accepted
- **Date:** 2026-11-09
- **Deciders:** Claude (proposed), Yash (accepted by default when the contract's PR
  merges; reopen any of them there)

## Context

Milestone 6 builds onboarding, and with it the first routes the organisation calls. The
spec sketched them in milestone 5 for software only: every route took the API key. A
website for the organisation's people will come once the money path works (D1), so the
contract has to fit it now; changing a contract later costs more than agreeing it now.

wallet-backend shows the pattern for the ledger side: opening a Canton account is a
topology for the party's key, signed once (`onboarding.py`); every other signature is an
interactive submission whose hash the signer signs (`service.py`, `transaction.py`); its
web users sign in with a Keycloak token (`deps/auth_user.py`). Its web wallet signs
whatever hash the backend hands it. For Liquid Gate that would break the promise that
Liquid Gate alone can't move an organisation's funds.

## Decision

| # | Decision | Port or change |
|---|---|---|
| D66 | **Two ways in.** The organisation's software sends its API key. A person on the website sends a token from Liquid Gate's identity provider (OpenID Connect), checked for issuer, audience, expiry and signature, whose email maps to a membership. Agent routes take neither. Person tokens arrive with the website; the routes name them now | Port (wallet-backend's user tokens) |
| D67 | **Roles.** An owner does everything; a member reads, and can revoke an agent or an API key. An API key acts as an owner. Stopping is easy, starting is not. Each route lists its roles (`x-roles`) | New |
| D68 | **A signing request carries everything to be signed:** the topology transactions (opening an account) or the prepared transaction and its hashing scheme (everything else), the hash, the party it acts for, and a sentence saying what it does. The organisation's tool recomputes the hash from the content and checks the content against the purpose before signing. It never signs a bare hash | Change |
| D69 | **The organisation posts only its signature.** Liquid Gate checks it with the account's key over the hash it stored, then submits only the transaction it stored, written ahead. wallet-backend's byte match, made stronger: a caller can't send a transaction at all. 409 for a second signature or an expired or finished request; 404 for an unknown one; 400 for a signature that doesn't verify; a ledger refusal marks the request failed | Port, stronger |
| D70 | **The organisation's key stays with the organisation:** its tool's key file or its own key service, backed up by it. Not in a browser in v0.1. One key controls the account, and a key that can't be exported can't be backed up: a lost key is lost funds. The website shows what waits for a signature; the tool signs | New |
| D71 | **Opening a Canton account takes two signatures:** the party's topology (its multi-hash), then, once the party exists, the deposit preapproval (`TransferPreapprovalProposal`, provider C8's validator, which accepts it). Allocation runs as a job; a 409 or a lost answer is success once the party is visible | Port (`onboarding.py`, `amulet_preapproval.py`) |
| D72 | **Planned routes show how they answer:** `x-examples`, checked against the schemas and the roles (API-13), become `x-cases` once the route is built | New |
| D73 | **The dashboard's read routes are planned with the milestone that fills them:** milestone 6 the caller, API keys, rail accounts and signing requests; 7 agents, budgets with their rolling day, receivers; 8 an agent's payments with their decisions | New |

## Consequences

- The website needs no new routes for what milestones 6–8 build, only the token check
  and the pages.
- The organisation's tool (milestone 10) must decode Canton's prepared transactions and
  topology transactions, and recompute their hashes. That is real work, but it is what
  makes D68 true, and the contract already carries what it needs.
- Every organisation route has one more thing to test: who may call it (AUT-01).

## Open

Whether the transfer preapproval expires and whether C8's validator renews it; cETH
deposits (C8's auto-accept contract); which identity provider; how long a signing request
stays open; inviting people and changing roles (with the website). Listed in the spec's
`x-open`.

## Alternatives considered

- **Sign a bare hash, as wallet-backend's wallet does:** simpler tools, but a compromised
  Liquid Gate could get any transaction signed. Lost to D68.
- **The organisation sends the prepared transaction back with its signature, as in
  wallet-backend:** a byte match the server must then check; sending nothing but the
  signature leaves nothing to mismatch. Lost to D69.
- **A key in the browser that can't be exported:** safe from theft, but it can't be
  backed up, so clearing the browser loses the account. Lost to D70, for v0.1.
- **An API key that can't manage API keys:** safer if a key leaks, but with no website
  in v0.1 an organisation couldn't rotate its keys. Revisit with the website.
