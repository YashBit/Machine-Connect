# The complete run on LocalNet

**What:** LNT-02. An organisation opens its Canton account, accepts deposits and registers
its AI agent, signing with `liquidgate org`; the agent pays a vendor through the SDK;
`liquid-gate-worker` sends the payment and settles it. The vendor's money is read from the
ledger, not from Liquid Gate. Real programs, a real ledger, nothing scripted.

**Tested at:** L4, on demand. Without LocalNet's settings the test is skipped. CI runs the
same story on a scripted ledger (RUN-03, `tests/scenarios/tests/l2_complete_run.rs`).

It also covers what only a real run can: the worker is killed while two payments are on
their way, and each is still paid once.

## Run

LocalNet and the database up (`dev/README.md`), the SDK installed in `sdk/python/.venv`
(`sdk/python/README.md`), and these set, besides `DATABASE_URL` and `LG_API_KEY_PEPPER`:

| Setting | What |
|---|---|
| `CANTON_PARTICIPANT_URL`, `CANTON_SYNCHRONIZER_ID`, `CANTON_PROVIDER_PARTY`, `CANTON_DSO_PARTY`, `CANTON_REGISTRY_URL`, `CANTON_TOKEN`, `CANTON_USER_ID` | As the API reads them (`dev/README.md`) |
| `LG_L4_WALLET_URL` | The provider's validator app, up to `/api/validator`: its wallet gives the test money |
| `LG_L4_WALLET_TOKEN` | A token of that wallet's user |

```bash
sdk/python/.venv/bin/pytest -s tests/localnet
```

Each run makes a new database and drops it at the end. The parties it opens stay on
LocalNet.
