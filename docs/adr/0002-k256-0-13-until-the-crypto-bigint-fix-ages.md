# 0002 — Stay on k256 0.13 until the crypto-bigint fix has aged

- **Status:** done (2026-11-11): `k256` 0.14 and `ed25519-dalek` 3.0; the ignore is gone. Moved past 2026-11-09 to after milestone 8 by ADR 0008, D83
- **Date:** 2026-10-31
- **Deciders:** Claude (proposed), Yash (to confirm)

## Context

cargo-deny reports RUSTSEC-2026-0387 against `crypto-bigint` 0.5.5, which `lg-core` gets
through `k256` 0.13.4 → `elliptic-curve` 0.13. Some operations meant to be constant-time
can branch on their inputs, so code that does arithmetic on **secret** integers may leak
them through timing. The fix is `crypto-bigint` 0.7.9 / 0.7.10, reached through `k256`
0.14. Those releases came out on 25–26 Oct 2026, after three yanked attempts
(0.7.6–0.7.8), so they are younger than our 14-day rule (CONTRIBUTING.md §5).

## Decision

Stay on `k256` 0.13 and ignore RUSTSEC-2026-0387 in `deny.toml`, with this ADR as the
reason. On or after 2026-11-09, move `lg-core` to `k256` 0.14 and remove the ignore.

## Why this is safe

- The backend only **verifies** signatures. Every input to verification (public key,
  message, signature) is public, so a timing leak reveals nothing secret.
- Signing with a secret key exists only in tests (fixed test keys) and behind the
  `signer` feature, which no backend crate may enable (scenario SEC-01, archcheck).
- The SDK signs in Python, with a different library.

## Consequences

- No exposure today. A fix line that was still being yanked last week gets two
  weeks to settle before it reaches us.
- The ignore is visible in `deny.toml` and in `PROGRESS.md` next steps, with a date.
- If the SDK ever signs through Rust, this ADR must be revisited first.

## Alternatives considered

- **Upgrade now to `k256` 0.14 with `crypto-bigint` 0.7.10:** breaks our 14-day rule for
  a fix we don't need yet, on a release line that was yanked three times in a week.
- **Switch to the `secp256k1` crate (libsecp256k1 bindings):** constant-time and
  battle-tested, but C code over FFI and a second migration. Not worth it for
  verification-only use.

## Done (2026-11-11)

`lg-core` and the testkit moved to `k256` 0.14.0 and, in the same change (D79),
`ed25519-dalek` 3.0.0, so both sit on RustCrypto's newer line (`ecdsa` 0.17,
`elliptic-curve` 0.14, `signature` 3, `sha2` 0.11). RUSTSEC-2026-0387 left with
`crypto-bigint` 0.5, and its ignore left `deny.toml`.

- **Pinned below the newest** (14-day rule, ADR 0004): `crypto-bigint` 0.7.10 (0.7.11 was
  3 days old), `ctutils` 0.4.6 (0.4.8 was 9 days old; `crypto-bigint` 0.7.10 needs only
  0.4.6), `const-oid` 0.10.2 (0.10.3 was a day old). Every other new crate was at least
  17 days old.
- **Code that changed:** `ecdsa` 0.17's `normalize_s` always returns a signature (0.13
  returned `None` when it was already low-s), so `AgentPublicKey::verify` and
  `AgentSignature::is_low_s` changed by a line each; `ToEncodedPoint` became `ToSec1Point`,
  so the testkit's key uses `VerifyingKey::to_sec1_point`. `ed25519-dalek` 3.0 has no
  `std` feature, and needs none of its features here.
- **The proof nothing else changed:** the golden vectors (MSG, SIG, OKY, REQ) and the
  Python interop tests pass as they were.
- `sha2` 0.10 and `hmac` 0.12 stay for our own hashing: `sqlx` locks them anyway, so
  moving would not remove a duplicate.
