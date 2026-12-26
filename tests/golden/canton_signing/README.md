# What an organisation signs on Canton: vectors

**`vectors.json`**: signing requests as the API gives them, with the true hash of their
content. Made on 26 Dec 2026 by `make.mjs` with Digital Asset's own
`@canton-network/core-tx-hashing` 2.2.0 and `@canton-network/core-ledger-proto` 1.21.0
(Apache-2.0), never by our own code. They check the organisation's signing tool
(SGN-05, `sdk/python/tests/test_org_sign.py`).

- `requests`: each does what its `purpose` says and may be signed.
- `refused`: each has a true hash and must still be refused. `every_kind_of_node` holds
  every kind of value and node the format has, so the whole encoding is compared.
