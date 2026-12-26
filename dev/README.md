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

## Run the API and the worker

`liquid-gate-api` and `liquid-gate-worker` read the same settings from the environment. `dev/local.env` has the
database and a local pepper; for Canton, add the participant's settings.

| Setting | What | Default |
|---|---|---|
| `DATABASE_URL` | Postgres | (required) |
| `LG_API_KEY_PEPPER` | Hex, at least 32 bytes: API keys are stored as an HMAC under it | (required) |
| `LG_API_KEY_PEPPER_VERSION` | Which pepper, stored beside each key | `1` |
| `LG_LISTEN` | Where the API listens | `127.0.0.1:8080` |
| `LG_INSTANCE` | This process's name, as a lease owner: its own for each worker | `lg-api` |
| `LG_SIGNING_REQUEST_TTL_SECONDS` | How long a signing request waits for its signature | `600` |
| `LG_CANTON_FEES` | The fee legs every Canton payment must sign now, as `admin:id:amount` joined by `,` (`DSO::1220abcd:Amulet:0.1`); `GET /v1/fees` answers them and admission checks them (ADR 0008, D93). They go to the provider, which needs a transfer preapproval of its own first | none |
| `CANTON_PARTICIPANT_URL` | The participant's JSON Ledger API (serving needs it; admin commands don't) | — |
| `CANTON_SYNCHRONIZER_ID` | The synchronizer accounts are opened on | — |
| `CANTON_PROVIDER_PARTY` | The party that submits agents' payments and accepts deposits' preapprovals: C8's validator party | — |
| `CANTON_DSO_PARTY` | The DSO party, Canton Coin's administrator | — |
| `CANTON_REGISTRY_URL` | The DSO's Scan, which serves Canton Coin's transfer registry; it never gets our token | — |
| `CANTON_USER_ID` | The ledger user our token belongs to; needed when the token doesn't name one | empty |
| `CANTON_TOKEN` | A fixed token (LocalNet), or instead: | — |
| `CANTON_TOKEN_SERVER_URL`, `CANTON_TOKEN_PATH`, `CANTON_CLIENT_ID`, `CANTON_CLIENT_SECRET`, `CANTON_AUDIENCE` | Keycloak's client-credentials grant (C8's participant) | — |

```bash
cd "$(git rev-parse --show-toplevel)" \
&& set -a && . dev/local.env && set +a \
&& cargo run -q -p liquid-gate-api -- admin create-organisation "Acme Research" ops@acme.example --test
```

The API key is printed once and stored nowhere. `serve` (the default) also needs the
Canton settings; it applies migrations when it starts (D80). Once per network, run
`admin setup-canton` (`apps/api/README.md`); then run `liquid-gate-worker` beside the API:
without it, payments stay `pending`.

## Splice LocalNet (L4)

Start-up notes and scripts arrive here, including uploading C8's DAR.