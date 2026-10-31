# lg-testkit

**Job:** test tools shared by every crate (P3): FakeRail (a scripted ledger that can
reject, time out or crash on cue), a Postgres harness (a fresh schema per test),
builders for orgs, agents, budgets and intents, crash-point injection.

**Must never:** be a normal dependency of anything. Dev-dependency only (checked).

**Built in:** milestones 2, 3, 6, 7, as each needs it.
