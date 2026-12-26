# lg-store

**Job:** the Postgres side (BUILD_README §4). The migrations, every invariant of §4 as a
constraint or trigger, and the repositories the engine calls. It keeps what happened and
refuses what can't happen.

**Must never:** call the network or a ledger; hold business rules beyond the invariants
(what to admit, when to drain: `lg-engine`); open a transaction of its own across a
network call (rule 2). Every function takes the caller's connection or transaction.

**Built in:** milestone 4; onboarding's tables in milestone 6; admission's reads and request nonces in milestone 8;
agents, receivers and batches in milestones 7 and 9. **Tested at:** L0 (pure helpers) and L1 (a real Postgres 18, a
fresh database per test). **Scenarios:** MIG, DBE, OWN, RAL, INS, AGT, BUD, INT, FEE,
STM, HLD, APP, RSV, SUB, JOB, KEY, DEC, SGN in `docs/scenarios.md`.

| Module | Gives you | Ported from (wallet-backend) |
|---|---|---|
| `MIGRATOR` | The embedded migrations: `0001_baseline` (22 tables, every §4 rule), `0002_decisions_by_payment_id`, `0003_onboarding` (signing requests, the account's key), `0004_agents_and_deposits` (deposits seen on the ledger; one live delegation per key, one address per receiver label, one instrument per symbol) | `0011`, `0029`, `0039`, `0050`–`0052`, as one fresh baseline |
| `error` | `StoreError`: `Refused` by a named `Rule` (`Taken`, `Unmatched`, `Invalid`, `IllegalMove`, `Immutable`), `Retry`, `Unavailable`, `Other` | — |
| `ids` | A typed id for every table | — |
| `lease` | `Lease`: who holds a row, for how long, on the database's clock (D64) | — |
| `admission` | What admission reads: `delegation` and `instrument` (before authentication), `lock_delegation` (the delegation's row lock, D89, with the agent, account and live nonces), `earlier_signature`, `receiver`, `budget`, `recent_duplicate` | `signed_batch/pool.py` (`admit`, its reads; `next_free_nonce`'s query) |
| `budgets` | `hold` (every limit under a row lock on the budget), `settle_holds`, `used_in_window` | `signed_batch/pool.py` (`admit`, its budget part) |
| `intents` | `insert` (once per payment id), `take_into_batch`, `requeue_batch`, `mark_executed`, `drop_intents` | `signed_batch/pool.py`, `assembly.py`, `drain.py` |
| `reservations` | `reserve` (all or none, in a savepoint), `replace`, `settle`, `blocked`, `held_for` | `holding_input_reservations.py` and its repository |
| `instruments` | `list_canton`, `by_symbol`: the instruments we list, written only by an operator's command | — |
| `agents` | An agent with its delegation: `register`, `get`, `list`, `live_by_key`, `activate`, `revoke`, `archive_delegation`, and what the ledger showed of it (`observe_delegation`, `advance_nonce`) | — |
| `receivers` | The organisation's allowlist: `allow` (one address per label), `list` | — |
| `drains` | What a drain reads: `waiting_accounts`, `waiting_intents`, `lock_waiting` (under the delegations' locks), `draining` (a batch's payments) | `signed_batch/assembly.py` |
| `decisions` | `record` (once per payment id), `find_payment` (with the instrument's decimals) | `ghost_decisions` |
| `request_nonces` | `spend`: an agent's request nonce, once, while its timestamp is within the window of the database's clock (D97) | — |
| `jobs` | `enqueue` (once per request), `take_due`, `complete`, `retry_later`, `fail`, `reclaim` | `registration_allocation_jobs` (`0029`) |
| `submissions` | `create`, `advance` (the prepare guard, the write-ahead, the byte match, `Observed`, `Abandoned`), `take_in_flight`, `take_lease`, `renew_lease`, `history` | `db/transaction_log.py`, `0011` |
| `organisations` | `create` (with its first owner) | — |
| `api_keys` | `insert`, `find_live` (by HMAC), `revoke` | — |
| `rail_accounts` | `open` (with the organisation's key), `get`, `live`, `activate`, `fail` | `onboarding.py` (the party record) |
| `signing_requests` | `create` (a submission and what is to be signed), `get` (with its status), `latest_for_account`, `record_signature` (once) | `transaction.py` (the stored prepare) |

Amounts cross the database as text, in `units.rs` only (D42).

## Run

Start the local Postgres first (`dev/README.md`), then:

```
cargo test -p lg-store
```

After changing a query or a migration, re-save `.sqlx` (`dev/README.md`): CI builds
offline from it.
