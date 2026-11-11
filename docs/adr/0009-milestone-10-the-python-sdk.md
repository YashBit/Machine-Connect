# 0009 — Milestone 10: the Python SDK (D99–D111)

- **Status:** accepted (with milestone 10)
- **Date:** 2026-11-11
- **Deciders:** Yash (the SDK and `k256` today, 11 Nov), Claude (the rules below)

## Context

The SDK is what an LLM actually uses: it holds the agent's key, signs every payment
inside the SDK, and gives the model two tools, `pay()` and `payment_status()`
(`spec/agent-tools.json`, D49). Milestones 5 and 8 fixed what it talks to: the agent's
routes, the reasons (`spec/reasons.json`), the payment id as idempotency key (D48), a
new id for every re-signed payment (D57), and `lg/request/v1` for status reads. The
golden vectors in `tests/golden/` decide the bytes it signs.

What is still open is the SDK's own behaviour: which library signs, how it retries,
when it re-signs, where receivers and keys live, and how the tools reach a model.

## Decision

| # | Decision |
|---|---|
| D99 | **Pure Python ≥ 3.10, one dependency: `cryptography`** (50.0.2). It signs secp256k1 with RFC 6979 and does Ed25519, and CI already uses it. HTTP through the standard library (`urllib`), JSON through `json`. No PyO3: D11 chose pure Python, kept honest by the shared vectors. |
| D100 | **Signatures are deterministic (RFC 6979) and low-s**, the kind `lg-core`'s signer makes: `cryptography` signs, the SDK flips a high `s`. Verification accepts high-s (D4). The SDK passes the same golden vectors as Rust, read from `tests/golden/`, not copied (P3). |
| D101 | **The payment id is made first**: `pay_` + a UUIDv7, before any network call (D48). Python 3.12 has no `uuid7`, so the SDK builds one: 48 bits of milliseconds, version 7, the rest random. |
| D102 | **A lost answer is retried under the same payment id, with the same signed bytes**: a timeout, a dropped connection, a 503 or a 500, three attempts in all (0.5 s, 1 s apart). Still nothing: the model is told `unconfirmed`, which says not to pay again. A 400 or 401 is never retried. |
| D103 | **Re-signing is driven by `sdk_retries`** in `spec/reasons.json`, not a list in code: `wrong_nonce` (sign the nonce the answer gives), `fee_changed` (fetch the fee again), `expired` (a new expiry). Each re-sign is a new payment id (D57). At most two re-signs; then the model gets the refusal. |
| D104 | **The next nonce comes from Liquid Gate's answers**, kept in memory; a fresh SDK starts at 0 and one `wrong_nonce` answer corrects it. Optional: a state file keeps it across restarts. |
| D105 | **Expiry: 5 minutes from signing** (BUILD_README §2), configurable; never longer than the agent's maximum. |
| D106 | **The SDK's config is a JSON file the organisation writes**: base URL, registration id, sender party, provider party, the key file, and the receivers, each a label with its rail, address and instrument (admin, id, decimals). Liquid Gate never supplies a receiver (BUILD_README §2 "SDK"), so a compromised Liquid Gate can't redirect a payment. |
| D107 | **The tools come from `spec/`**: the SDK ships copies of `agent-tools.json` and `reasons.json`, and a test keeps them byte-identical (P3). The `pay` tool's receiver becomes an enum of the config's labels. Two formats: OpenAI/Ollama (`function`) and Anthropic (`input_schema`). |
| D108 | **What the model sees is only what `agent-tools.json` allows**: a receiver by label, amount, memo, payment id, status, reason, message. Never a rail, fee, nonce, key, address or party (D49). A status for a receiver missing from the config omits the receiver. |
| D109 | **The model's mistakes are refused locally, and nothing is sent**: an unknown receiver (`receiver_not_allowed`), an amount that doesn't parse at the receiver's decimals or a bad memo (`invalid_request`). Each still gets a payment id, so every `pay()` has one answer. |
| D110 | **`liquidgate agent init`** makes the agent's key: a file holding the secret as hex, readable only by its owner (mode 0600), never printed. It prints the public key as Liquid Gate registers it (DER SubjectPublicKeyInfo, hex). |
| D111 | **SGN-05 moves to milestone 7.** The organisation's tool must recompute Canton's hash of a prepared transaction before signing; real prepared transactions exist only with a ledger, so it is built and tested where agents are registered, on LocalNet. Milestone 10 is the agent's SDK. |

## Consequences

- The SDK and `lg-core` can't drift on bytes: the golden vectors fail first.
- A crash between submitting and hearing back costs nothing: the same payment id finds
  the first answer (D87), and the model is told to check rather than pay again.
- The tests run against a stub of Liquid Gate's HTTP API (L3), written from
  `spec/api.openapi.json`. The SDK against the real API comes with the testbed (11).

## Open

- Where the config file comes from: the organisation writes it at registration
  (milestone 7, which knows the registration id and the receivers).
- An Ollama example that runs a real model end to end: with the testbed (milestone 11).

## Alternatives considered

- **`coincurve` (libsecp256k1) to sign:** a second crypto stack beside `cryptography`,
  which Ed25519 needs anyway. Lost to D99.
- **`httpx` or `requests`:** a dependency for what `urllib` does in a few lines. Lost to
  D99.
- **Re-signing every refusal:** would re-sign refusals only a person can fix (budget,
  receiver) and hide them from the model. Lost to D103.
- **The SDK reading tools from Liquid Gate at start-up:** a compromised server could
  change what the model is told. Lost to D107.
