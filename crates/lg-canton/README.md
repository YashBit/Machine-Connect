# lg-canton

**Job:** the Canton rail. Talks to C8's participant over the JSON Ledger API v2 and
implements `lg-rail`'s `Rail` trait, so nothing above it ever sees HTTP, Canton error
text or Daml.

**Must never:** hold a key that can move an organisation's funds; decide on its own
whether a failed call may be repeated (`lg-rail`'s retry policy decides); depend on
anything above `lg-rail`. Only `lg-runtime` names this crate (checked by
`tools/archcheck`).

**Built in:** milestone 3. **Tested at:** L0 (error mapping), L3 (client against a mock
participant), L4 (the `Rail` conformance suite on LocalNet).
**Scenarios:** CER in `docs/scenarios.md`, more as the milestone lands.

| Module | Gives you | Ported from (wallet-backend) |
|---|---|---|
| `error` | `from_http`, `from_transport`: every Canton failure as a `LedgerError` | `common/services/ledger/error.py` (`from_exception`), `signed_batch/drain.py` (`definitive_rejection`) |
| `client` (next) | The HTTP client: timeouts, retries through `lg_rail::with_retries`, one retry after a 401 with a fresh token | `common/services/ledger/ledger_api_base_client.py` |
| `auth` (next) | The Keycloak token cache: refresh 30 s before expiry, one refresher at a time | `common/services/idp/auth_headers_manager.py` |
| `rail` (next) | `Rail` for Canton: `delegation()` from the active contracts, `submit()` as one grouped transfer | `common/services/signed_batch/ledger.py`, `common/services/ledger/tx_types/transfer/signed_batch_gtwf.py` |