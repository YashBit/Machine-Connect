# Contracts (milestone 5)

Each file is the one home for one contract (P3). Code on every side reads it or is
checked against it; nothing restates it.

| File | Contract between | What it fixes | Checked by |
|---|---|---|---|
| `agent-tools.json` | The model and the SDK | The two tools, `pay` and `payment_status`: their inputs, their results, and the five statuses | `tools/spec_check.py` (API-01, API-02) |
| `reasons.json` | Backend, SDK and model | Every reason a payment is refused or fails, with the message the model reads | `tools/spec_check.py` (API-03); a test in each crate that emits codes (API-04) |
| `api.openapi.json` | Liquid Gate and its callers: the agent's SDK, and the organisation's software | The HTTP API: routes, bodies, status codes. Built routes carry worked cases (`x-cases`); planned ones name the milestone that builds them (`x-milestone`) | `tools/spec_check.py` (API-10, API-12); `lg-api` runs every case through its routes (API-11) |

## Rules the tools follow

- **The model never sees a rail, a fee, a nonce, a key or an address.** It picks a
  receiver by name from the SDK's own config; the SDK fills in `{receivers}` in
  `pay`'s description, with each receiver's currency.
- **`pay` answers at once**, with a payment id and `pending`, `refused` or
  `unconfirmed`. It never waits for the ledger.
- **The payment id is made by the SDK** (`pay_` and a UUIDv7) before any network call,
  and doubles as the idempotency key. So `pay` always has an id to return, even when
  Liquid Gate can't be reached (`unconfirmed`), and `payment_status` can always ask.
- **Refused and failed both mean no money moved**, and every reason's message says so.
- **`sdk_retries`** marks the reasons the SDK fixes on its own (a changed fee, a nonce
  out of order, an expired signature). The model sees those only if the SDK gives up.
- **JSON, not YAML**, so the checks need nothing beyond Python's standard library.
- **An agent's requests that aren't payments are signed** with its own key, over
  `lg/request/v1|registration_id|timestamp|nonce|METHOD|path|sha256(body)`, sent in the
  `lg-` headers. Defined in `lg-core` (`request_v1`); golden vectors from an independent
  Python implementation in `tests/golden/lg_request_v1/`.
- **The organisation signs through one route.** Opening an account, registering an
  agent and revoking one each answer with a *signing request*; the organisation signs its
  hash with its own key and posts the signature to `/v1/signing-requests/{id}`.
- **Who sends what:** the organisation's software sends its API key; an agent's host
  never holds one, because the agent signs with its own key instead.
