# 0003 — Hand-written Canton types, checked against the pinned spec

- **Status:** accepted
- **Date:** 2026-11-03
- **Deciders:** Claude (proposed), Yash (accepted by default; reopen if needed)

## Context

`lg-canton` needs Rust types for the JSON Ledger API v2 requests and answers it uses.
The participant publishes an OpenAPI spec (`third_party/canton/openapi.yaml`, 7,318
lines, Canton 3.4.8). We call about a dozen of its endpoints. P5 asks for upstream
artifacts to be pinned and for generated code never to be edited by hand.

## Decision

Write the types we use by hand in `lg-canton-api`, and check them in CI against the
pinned spec: every field we send or read must exist there, with the same name and
whether it is required. The spec and its `VERSION` are replaced together.

## Consequences

- Easier: small, readable types; no code generator to install, pin and review.
- Harder: each new call needs its types written. The check catches drift, not typos
  in fields the spec doesn't have.
- Watch: if we come to use many more endpoints, generating becomes cheaper than
  writing. Revisit then.

## Alternatives considered

- **Generate every type from the spec.** Lost: thousands of lines of generated code
  for a dozen calls, and Rust generators handle large specs with many union types
  unevenly.
- **Hand-write without a check.** Lost: a Canton upgrade could change a field silently.