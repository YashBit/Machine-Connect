# Canton v3 vectors

**`vectors.json`: the golden vectors.** Ported on 2 Nov 2026 from wallet-backend's
`tests/unit/test_signed_batch_intent.py`, which shares them with C8's
`TestSignedBatch.daml`, where they verify on-ledger. They decide the message format
(scenarios MSG-03, SIG-06), checked by `crates/lg-core/tests/golden_canton_v3.rs`.
Compare messages; verify signatures; never compare signature bytes.

- `decimal_cases`: an input and its `show @Decimal` rendering, or `"refused": true`.
- `cases`: a payment's fields (fees as a list of `{admin, id, decimals, amount}`), and
  optionally the exact `expected_message`, a `signature_der_hex` and whether it
  `must_verify` under `public_key_der_hex`.

To add a vector, take it from the Daml test or wallet-backend's test, never from our
own output.

**`python_interop.json`: interop vectors.** Made by `tools/interop/python_reference.py`
with Python's `cryptography`. They check key encoding and signature verification
(high-s included) against an independent implementation, not the message format.
