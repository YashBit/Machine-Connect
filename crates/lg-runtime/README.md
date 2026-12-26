# lg-runtime

**Job:** the wiring both apps share. Typed config, tracing, the DB pool, and building
the rails and the engine. The only crate that names `lg-canton` (later `lg-arc`).

**Must never:** hold business rules.

**Built in:** milestone 6: settings from the environment (`config`, listed in
`dev/README.md`), the database with its migrations applied, the Canton rail (a fixed
token or Keycloak), the organisation's engine, the operators' commands. Milestone 8:
`engines`, both engines over one database pool (the agent's is admission, with the fee
quote from `LG_CANTON_FEES`). Milestones 7 and 9: one Canton rail shared by every engine
of a process, `chores` (what the worker runs) and `admin::setup_canton`. Tracing comes
later.
