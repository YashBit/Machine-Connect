# lg-core

**Job:** the pure domain every crate shares: amounts in base units, typed ids, the
signing schemes (Canton v3 first) and signature checks, payment ids, statuses and
reasons (`payment`), and the agent's signed requests (`request_v1`). State machines and
budget limits ended up in the database (`lg-store`, D37, D40).

**Must never:** do I/O, read a clock, use floats, or sign payments in a backend build
(agent signing sits behind the `signer` feature, for the SDK and tests).

**Built in:** milestone 1. **Tested at:** L0. **Scenarios:** AMT, FLD, MSG, SIG, SCH, SEC, OKY
in `docs/scenarios.md`.

## What's inside

| Module | Gives you |
|---|---|
| `amount` | `Amount` (i128 base units, 0 to 10^38−1), `PositiveAmount`, `Decimals` (≤ 18); strict parsing; plain and Daml renderings |
| `canton_v3::fields` | `PartyId`, `RegistrationId`, `InstrumentId`, `Memo`, `Nonce`, `ExpiryMicros`, `Instrument`, `PaymentFields`: each checks itself when built |
| `canton_v3` | `canonical_message()` (cannot fail), the `CantonV3` scheme |
| `canton_v3::keys` | `AgentPublicKey`, `AgentSignature`, read from DER hex; verification accepts high-s |
| `canton_v3::signer` | `AgentSigningKey`: only with the `signer` feature or in tests |
| `scheme` | `SigningScheme`, `SchemeId`, `VerifyError`: the seam a second rail plugs into |
| `org_key` | `OrganisationKey` (Ed25519, its Canton DER form, a strict `verify`), `signature_from_hex` |

## Run

```
cargo test -p lg-core
cargo run -q -p lg-core --features signer --example sign_v3 -- "<message>"
```
