# lg-api

**Job:** HTTP only. Routes, request parsing, agent request signatures (read from the
`lg-` headers; checked by the engine), DTOs, and mapping the engine's answers to status
codes and JSON. Implements `spec/api.openapi.json`, whose worked cases run through these
routes in test `api_11`.

**Must never:** decide anything (every question goes to `lg-engine`'s `AgentApi`, D55),
hold business rules, talk to the database or a ledger, or depend on `lg-worker`.

**Built in:** milestone 5 (the agent's routes), 6 (the organisation's: rail accounts and
signing requests), 8 (`app`: both, as `serve` runs them, the agent's backed by
admission), 7 (agents, budgets, receivers, deposits); the website's routes later.
**Tested at:** L0. **Scenarios:** API, AUT in `docs/scenarios.md`.

| Module | Gives you |
|---|---|
| `routes` | `GET /healthz`, `GET /v1/fees`, `POST /v1/payments`, `GET /v1/payments/{payment_id}` |
| `dto` | The JSON bodies, as the spec shows them, and the status code for every answer (D51) |
| `organisation` | `POST /v1/rail-accounts`, `GET /v1/rail-accounts/{id}`, `POST …/accept-deposits`, `GET` and `POST /v1/signing-requests/{id}`, `POST` and `GET /v1/agents`, `GET /v1/agents/{id}`, `POST …/revoke`, `GET …/budgets`, `GET /v1/receivers`, each behind `Authorization: Bearer <API key>` |
| `org_dto` | The organisation's JSON bodies |
