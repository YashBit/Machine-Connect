# The complete run on LocalNet

**What:** LNT-02 and LNT-03. An organisation opens its Canton account, accepts deposits and registers
its AI agent, signing with `liquidgate org`; the agent pays a vendor through the SDK;
`liquid-gate-worker` sends the payment and settles it. The vendor's money is read from the
ledger, not from Liquid Gate. Real programs, a real ledger, nothing scripted. LNT-03
is one more payment, with a fee.

**Tested at:** L4, on demand. Without LocalNet's settings the test is skipped. CI runs the
same story on a scripted ledger (RUN-03, `tests/scenarios/tests/l2_complete_run.rs`).

It also covers what only a real run can: the worker is killed while two payments are on
their way, and each is still paid once. That takes 150 s, the dead worker's lease.

## Run

The database up (`dev/README.md`), the SDK installed in `sdk/python/.venv`
(`sdk/python/README.md`), and LocalNet up (`dev/localnet/README.md`), which writes every
setting the run needs:

```bash
cd "$(git rev-parse --show-toplevel)" \
&& set -a && . dev/local.env && . dev/localnet/localnet.env && set +a \
&& sdk/python/.venv/bin/pytest -s tests/localnet
```

Each run makes a new database and drops it at the end. The parties it opens stay on
LocalNet.
