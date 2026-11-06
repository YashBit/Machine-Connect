# lg/request/v1 vectors

The agent's signed non-payment requests (milestone 5), defined in
`crates/lg-core/src/request_v1.rs`:

```text
lg/request/v1|registration_id|timestamp|nonce|METHOD|path|hex(sha256(body))
```

**`vectors.json`** is made by `tools/interop/request_v1_vectors.py`, an independent
implementation in Python (`cryptography`). `crates/lg-core/tests/golden_request_v1.rs`
checks it (scenario REQ-02); the Python SDK must pass it too (milestone 10).

- `cases`: the fields, the `expected_message` (compared byte for byte), a
  `signature_der_hex`, and whether it `must_verify` under `public_key_der_hex`.
  The cases that must not verify: another path, another body, a payment message signed
  by the same key, another key.
- `refused`: fields that can't be signed at all.

Compare messages; verify signatures; never compare signature bytes. To add a vector,
add it to the script and rerun it, never write one from lg-core's own output.
