# lg-canton

**Job:** the Canton rail. Talks to C8's participant over the JSON Ledger API v2, so
nothing above it ever sees HTTP, Canton error text or Daml.

**Must never:** hold a key that can move an organisation's funds; decide on its own
whether a failed call may be repeated (`lg-rail`'s retry policy decides); print a token
or a client secret; depend on anything above `lg-rail`. Only `lg-runtime` names this
crate (checked by `tools/archcheck`).

**Built in:** milestone 3 (the client), 6 (opening accounts), 7 (what an organisation
signs) and 9 (holdings, the grouped transfer, what became of a command).
**Tested at:** L0 (each module's logic), L3 (the real HTTP stack against a mock
participant and a mock Keycloak), L4 (a smoke test on LocalNet, run on demand).
**Scenarios:** CER, CLI, TOK, NET, LNT, ACC, RGY, SGN in `docs/scenarios.md`.

| Module | One job | Ported from (wallet-backend) |
|---|---|---|
| `error` | What a failed call means: every Canton failure as a `LedgerError` | `common/services/ledger/error.py` (`from_exception`), `signed_batch/drain.py` (`definitive_rejection`) |
| `client` | One call with auth and retries: the current token on every attempt, one fresh token after a 401, retries through `lg_rail::with_retries`. No I/O of its own: it works over the `Transport`, `TokenSource` and `Sleeper` seams | `common/services/ledger/ledger_api_base_client.py` (`request`) |
| `http` | Moving bytes: `reqwest` behind `Transport` (plain HTTP for now), the jittered wait behind `Sleeper`, default timeouts | `ledger_api_base_client.py` (`create`), `ledger_api/client.py` (submission timeouts) |
| `ledger` | `Canton`: one participant and who we are on it (`Parties`). The ledger's position, an account's active contracts, and what became of a command (`lg_rail::Ledger`) | `ledger_api/state.py`, `automation/tx_status_tracking` |
| `authority` | What an organisation signs, as `lg_rail::Authority`: generate-topology (refused unless the party id ends with the key's fingerprint) and allocate (a 409 or a lost answer is success once the party is visible); prepare and execute for registering, revoking and deposits | `ledger_api/onboarding.py`, `ledger_api/_util.py`, `ledger_api/client.py`, `signed_batch_delegation.py`, `amulet_preapproval.py` |
| `rail` | Payments, as `lg_rail::Rail`: delegations, spendable holdings, and `TransferWithFee_ExecuteSignedGrouped` by the provider alone; the setup step that creates C8's contract on a new network | `signed_batch/ledger.py`, `methods/holdings.py`, `signed_batch_gtwf.py`, `assembly.py` |
| `registry` | Canton Coin's transfer registry (the DSO's Scan): the factory, context and disclosures of a transfer; only a direct one is accepted (D126) | `token_standard_api.py`, `registry_choice_context.py` |
| `auth` | When to fetch a token (`TokenCache`: reuse until 30 s before expiry, one refresher at a time) and how (`ClientCredentials`: Keycloak's client-credentials grant, over the same `Transport`) | `common/services/idp/auth_headers_manager.py` |

`ParticipantClient` names the production combination. Wiring it from configuration is
`lg-runtime`'s job.

Not ported yet: the client's short-circuit callback (no caller in the files we have);
the paged read of active contracts (an account with more than 200 of one kind fails
closed, ADR 0010); metrics and logging (they arrive with
tracing); TLS (with DevNet, milestone 11).