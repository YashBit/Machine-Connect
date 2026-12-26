# lg-testkit

**Job:** test tools shared by every crate (P3).

**Must never:** be a normal dependency of anything. Dev-dependency only (checked by
`tools/archcheck`).

**Built in:** milestones 2 and 4, growing as later milestones need it. `FakeRail` can go silent
before or after a commit, so a test can stop a worker there (RCN-02).

| Module | Gives you |
|---|---|
| `agent_key` | `TestAgentKey`: an agent's signing key for tests, built on `k256`, so no test needs `lg-core`'s `signer` feature |
| `fake_rail` | `FakeRail`: an in-memory Canton-like ledger that holds delegations and holdings, answers what became of a command, and can reject, lose an answer, go silent or fail a read on cue (`SubmitFault`) |
| `conformance` | The suite every `Rail` must pass, and the `Harness` a test environment implements to run it |
| `db` | Builders for L1 tests: `world` makes a complete, valid set of rows (the key scenario's research firm), so a test writes only the rows it is about; `intent`, `batch`; `cc` and the budget's limits |
| `fake_authority` | `FakeAuthority`: the organisation's signed actions on a scripted ledger; allocates, refuses, loses the answer, or stalls (`Opening`). Over a `FakeRail`, an agent registered here can pay there |
| `org_key` | `TestOrgKey`: an organisation's Ed25519 key for tests |
