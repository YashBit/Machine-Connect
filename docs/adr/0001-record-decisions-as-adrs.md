# 0001 — Record decisions as ADRs

- **Status:** accepted
- **Date:** 2026-10-31
- **Deciders:** Yash, Claude

## Context

Decisions were scattered across chats, `PROGRESS.md` and the build README. A future
reader (or a new chat) can't tell what was decided, when, or why (P3, P8).

## Decision

Each decision gets one file in `docs/adr/`, numbered, from `0000-template.md`.
`PROGRESS.md` keeps only an index line per decision.

## Consequences

One home per decision. Small cost: a file per decision. Decisions D1–D13 in
`PROGRESS.md` §4 move here as the code they touch is written.

## Alternatives considered

- A decisions table in `PROGRESS.md`: the table outgrows the file and loses the "why".
