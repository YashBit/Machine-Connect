# lg-worker

**Job:** loops only: when each of `lg-engine`'s chores runs, and how the worker stops.
Decides *when*; the engine decides what is due and does it.

**Must never:** hold business rules, or depend on `lg-api`.

**Built in:** milestone 9 (ADR 0010, D129). **Tested at:** L0, with the clock paused.
**Scenarios:** WRK in `docs/scenarios.md`; RUN-03 runs it beside the API.

- `Worker::start` gives a `Chore` its own loop at a `Pace`: again at once while there is
  work, a wait when there is none, a growing wait on trouble, up to the pace's slowest.
- `Worker::run_until` runs until told to stop, lets the pass in hand finish (10 s at
  most), and answers with an error if a loop died.

A chore's work is claimed in the database, so several workers may run at once, and one
that dies leaves nothing another won't pick up.
