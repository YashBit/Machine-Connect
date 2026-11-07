# lg-api

**Job:** HTTP only. Routes, request parsing, agent request signatures (read from the
`lg-` headers; checked by the engine), DTOs, and mapping the engine's answers to status
codes and JSON. Implements `spec/api.openapi.json`, whose worked cases run through these
routes in test `api_11`.

**Must never:** decide anything (every question goes to `lg-engine`'s `AgentApi`, D55),
hold business rules, talk to the database or a ledger, or depend on `lg-worker`.

**Built in:** milestone 5 (the agent's routes); the organisation's routes follow in
milestones 6 (sign-up, rail accounts, signing requests) and 7 (agents).
**Tested at:** L0. **Scenarios:** API in `docs/scenarios.md`.

| Module | Gives you |
|---|---|
| `routes` | `GET /healthz`, `GET /v1/fees`, `POST /v1/payments`, `GET /v1/payments/{payment_id}` |
| `dto` | The JSON bodies, as the spec shows them, and the status code for every answer (D51) |
