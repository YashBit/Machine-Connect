# Contributing to Liquid Gate

How we build: the principles every change is checked against, and the conventions
that keep the repo readable for whoever comes next (a person or an LLM).

## 1. The eight principles

| # | Principle | What it means here |
|---|---|---|
| P1 | Robustness | Fail closed. Invariants live in types and in the database, not only in code paths. Every failure path and crash point has a test. |
| P2 | Modularity | One concern per crate. Each crate's README states its job and what it must never do. |
| P3 | DRY | One home for each fact: versions and lints in the workspace `Cargo.toml`; dependency rules in `tools/archcheck/rules.toml`; vectors in `tests/golden`; fixtures in `tests/testkit`; wiring in `lg-runtime`; decisions in `docs/adr/`. Link to a fact; don't copy it. |
| P4 | Separation of concerns | `lg-engine` decides *what*; `lg-api` speaks HTTP; `lg-worker` decides *when*; `lg-store` keeps state; rails settle. |
| P5 | SOTA updates | Pinned toolchain; Dependabot with a cooldown; cargo-deny in CI; upstream artifacts pinned with a VERSION file; generated code regenerated, never edited. |
| P6 | Decoupling | Crates meet only through traits, the database or a written spec. The allowed dependencies are machine-checked in CI. |
| P7 | Testing for each scenario | Every scenario has an ID in `docs/scenarios.md` and a test named after it, at a stated level. CI checks the catalogue against the tests. |
| P8 | Notes for future readers | `PROGRESS.md`, ADRs, a README per crate, module docs (`//!`) that cite the BUILD_README section they implement. |

The nine code rules (never pay twice, no DB transaction across a network call, two
failure classes, no floats, …) are in `docs/BUILD_README.md` §5. They apply to every line.

## 2. Branches, commits, versions

- `main` is always green. Work happens on a branch per milestone: `m<N>/<topic>` (e.g. `m1/lg-core`).
- Commits follow Conventional Commits: `feat(lg-core): …`, `test(lg-core): …`, `docs: …`, `chore: …`.
- The workspace version is `0.1.0` throughout v0.1. When milestone N is done, its merge commit is tagged `v0.1.0-m<N>`. `v0.1.0` is tagged when milestone 9 is done.

## 3. A milestone is done when

1. Every scenario it owns in `docs/scenarios.md` is `active` and its test passes.
2. CI is green: fmt, clippy (`-D warnings`), tests, `archcheck`, `scenarios_check`, cargo-deny.
3. The crate README and module docs describe what was built.
4. Any decision made along the way has an ADR.
5. `PROGRESS.md` is updated.

## 4. Tests

- Levels L0–L5 are defined in `docs/scenarios.md`. CI runs L0–L3 on every push.
- A test for scenario `AMT-03` is named `amt_03_…`. One scenario may have several tests.
- Run everything: `cargo test --workspace --all-features`.

## 5. Dependencies

- Add external crates only in the workspace `Cargo.toml` (`[workspace.dependencies]`), then `crate.workspace = true` in the crate.
- Pick a version published at least 14 days earlier. Dependabot waits the same.
- Who may depend on whom: `tools/archcheck/rules.toml`. A new crate needs a rule there, or CI fails.

## 6. Docs

- Module docs say *why*, and cite the BUILD_README section they implement.
- A decision gets an ADR (`docs/adr/NNNN-title.md`, from `0000-template.md`).
- Generated code says so at the top, and how to regenerate it.
