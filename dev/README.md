# Local environment

## Postgres (L1 tests, and checking queries while building)

One Postgres 18 in Docker, defined in `compose.yml`, with its settings in `local.env`.
CI starts the same file.

**Once per machine:**

```bash
cd "$(git rev-parse --show-toplevel)" \
&& cp dev/local.env .env \
&& cargo install sqlx-cli --version 0.8.6 --locked --no-default-features --features postgres
```

`.env` is ignored by git; sqlx reads `DATABASE_URL` from it.

**Everyday:**

| Task | Command |
|---|---|
| Start (safe to repeat) | `docker compose -f dev/compose.yml up -d --wait` |
| Apply new migrations to the dev database | `sqlx migrate run --source crates/lg-store/migrations` |
| See which migrations are applied | `sqlx migrate info --source crates/lg-store/migrations` |
| Open a SQL prompt | `docker compose -f dev/compose.yml exec postgres psql -U lg -d liquid_gate` |
| Stop (keeps the data) | `docker compose -f dev/compose.yml stop` |
| Start over (deletes the data) | `docker compose -f dev/compose.yml down -v` |

**After changing a query or a migration** (CI tells you if you forget):

```bash
cd "$(git rev-parse --show-toplevel)" \
&& sqlx migrate run --source crates/lg-store/migrations \
&& (cd crates/lg-store && cargo sqlx prepare) \
&& git add crates/lg-store/.sqlx
```

The build checks `lg-store`'s queries against the dev database. `cargo sqlx prepare`
saves those checks in `crates/lg-store/.sqlx`, so CI builds without a database
(`SQLX_OFFLINE=true`).

**Two kinds of database live on this one server:**

- `liquid_gate`, the dev database. It keeps its data, and the build checks
  `lg-store`'s queries against its tables, so apply new migrations to it.
- A fresh database for each L1 test. `#[sqlx::test]` creates it from `DATABASE_URL`,
  applies every migration, runs the test, and drops it. Tests never see each other's
  rows or the dev database's.

## Splice LocalNet (L4)

Start-up notes and scripts arrive here, including uploading C8's DAR.