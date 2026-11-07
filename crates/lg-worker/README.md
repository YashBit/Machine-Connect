# lg-worker

**Job:** loops only. Leases, the job runner, scheduling. Calls `lg-engine` to do the
work. Decides *when*.

**Must never:** hold business rules, or depend on `lg-api`.

**Built in:** milestone 6 (the job runner, for party allocation) and milestone 9 (drain,
reconcile, confirmations).
