# lg-scenarios

**Job:** scenarios that span crates (the API with its engines, admission through drain,
crash and recover, the key scenario), one test per ID in `docs/scenarios.md`.
Single-crate scenarios live with their crate.

**Built in:** milestone 8 onward. `tests/l1_serve.rs`: the API as `liquid-gate-api serve`
runs it (`lg_api::app` with the real engines) over a fresh Postgres database: RUN-02,
FEE-02.

**Run:** start the database (`dev/README.md`), then `cargo test -p lg-scenarios`.
