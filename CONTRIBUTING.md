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

- `skeleton` is the default branch and is always green. Each milestone works on branches
  cut from it, named `v1-m<N>/<topic>` (e.g. `v1-m4/lg-store`, `v1-m4/lg-store-2`).
- Open a **draft pull request** as soon as a branch has its first commit: CI runs on pull
  requests and on pushes to `skeleton` only (D46). Mark it ready when the milestone's last
  piece is in, and merge with a merge commit.
- Commits follow Conventional Commits: `feat(lg-store): …`, `test(lg-store): …`,
  `docs: …`, `chore: …`.
- The workspace version is `0.1.0` throughout v0.1. When milestone N is done, its merge
  commit on `skeleton` is tagged `v0.1.0-m<N>`. `v0.1.0` is tagged when milestone 11 (the
  testbed) is done. Milestone numbers are those in `docs/BUILD_README.md` §7.

## 3. A milestone is done when

1. Every scenario it owns in `docs/scenarios.md` is `active` and its test passes.
2. CI is green: fmt, clippy (`-D warnings`), tests (with Postgres), `archcheck`,
   `scenarios_check`, `spec_check`, cargo-deny.
3. The crate README and module docs describe what was built.
4. Any decision made along the way is in an ADR.
5. `PROGRESS.md` is updated.

## 4. Running the checks

The same checks CI runs. Docker Desktop must be running for the database; the first time
on a machine, follow `dev/README.md`, and make the SDK's environment once:
`python3 -m venv sdk/python/.venv && sdk/python/.venv/bin/pip install -e 'sdk/python[test]'`.

```bash
cd "$(git rev-parse --show-toplevel)" \
&& docker compose -f dev/compose.yml up -d --wait \
&& cargo fmt --all \
&& cargo clippy --workspace --all-targets --all-features -- -D warnings \
&& cargo test --workspace --all-features \
&& python3 tools/scenarios_check.py \
&& python3 tools/spec_check.py \
&& python3 tools/archcheck/archcheck.py \
&& sdk/python/.venv/bin/pytest -q sdk/python \
&& cargo deny check \
&& echo "ALL GREEN"
```

After changing an `lg-store` query or a migration, re-save the query data and commit it
(`dev/README.md`, "After changing a query or a migration"): CI builds offline from
`crates/lg-store/.sqlx` and fails if a query is missing.

## 5. Tests

- Levels L0–L5 are defined in `docs/scenarios.md`. CI runs L0–L3 on every push.
- A test for scenario `AMT-03` is named `amt_03_…`. One scenario may have several tests.
- An L1 test gets a fresh database of its own (`#[sqlx::test]`), on the local Postgres.
- Run everything: `cargo test --workspace --all-features`.

## 6. Dependencies

- Add external crates only in the workspace `Cargo.toml` (`[workspace.dependencies]`),
  then `crate.workspace = true` in the crate.
- Updates come from Dependabot, which waits 14 days after a release before proposing it.
- When adding a dependency, check on crates.io that its version, and the main crates it
  pulls in, were published at least 14 days earlier. If one wasn't, pin an older one with
  `cargo update -p NAME --precise V` (D45, ADR 0005). `tools/crate_age_check.py` is
  retired (ADR 0004).
- Who may depend on whom: `tools/archcheck/rules.toml`. A new crate needs a rule there, or
  CI fails.

## 7. Code that arrives from a chat

Most code is written with Claude in a chat. This is how it lands:

- **Whole files only.** For more than about three files, one `apply_<name>.py` carries
  them all, base64-encoded with a checksum each. It refuses to run on the wrong branch or
  over a file that changed since it was written, writes nothing if any check fails, and is
  safe to run twice. The same files come as reading cards named after their path, with
  `/` turned into `-`.
- **Apply scripts are never committed** (`.gitignore` has `/apply_*.py`). Delete them
  once the commit is in.
- **Who runs what:** Yash runs every build, test and check and pastes the output. Claude
  runs only Python checks on its own new files, and names the lines it is least sure of.
- **Port first:** where wallet-backend already does the job, port it, then improve; say
  what was ported and what changed.

## 8. Docs

- Module docs say *why*, and cite the BUILD_README section they implement.
- A decision gets an ADR (`docs/adr/NNNN-title.md`, from `0000-template.md`).
- Generated code says so at the top, and how to regenerate it.
