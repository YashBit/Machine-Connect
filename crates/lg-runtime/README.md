# lg-runtime

**Job:** the wiring both apps share. Typed config, tracing, the DB pool, and building
the rails and the engine. The only crate that names `lg-canton` (later `lg-arc`).

**Must never:** hold business rules.

**Built in:** from milestone 6, when the apps first need a database and a ledger.
