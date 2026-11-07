# 0004 — New crate versions wait 14 days

- **Status:** superseded by 0005 (D45, 2026-11-04)
- **Date:** 2026-10-31 (written down on 2026-11-07, after it was replaced)
- **Deciders:** Yash, Claude

## Context

A new release of a crate can carry a bug, or a deliberate compromise, for days before
anyone notices (P5). Most bad releases are yanked within a week or two: `crypto-bigint`
went through three yanked versions in one week in October (ADR 0002).

## Decision

Every crate version that enters `Cargo.lock` must have been published at least 14 days
earlier. `tools/crate_age_check.py` checked it by comparing `Cargo.lock` with a git
revision and asking crates.io for each new version's publish date. Dependabot waited the
same 14 days before proposing an update.

## Consequences

It kept young versions out, and it shaped ADR 0002 (stay on `k256` 0.13 until the fix
has aged). But it was a manual step that needed network access, and it flagged every
transitive version an update pulled in, nearly all of them harmless.

## Why it was replaced

D45 (ADR 0005): a version reaches the lock in only two ways. Updates come from Dependabot,
whose 14-day cooldown already does this job. A dependency we add on purpose gets its age
checked on crates.io when it is added, and pinned with `cargo update -p NAME --precise V`
if it is too young. The script stays in `tools/` for reference, out of the loop.

## Alternatives considered

- **Run the script in CI:** needs network access in CI and hits crates.io's rate limit,
  for protection Dependabot's cooldown already gives.
