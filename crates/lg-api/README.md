# lg-api

**Job:** HTTP only. Routes, request parsing, agent request signatures (read from the
`lg-` headers; checked by the engine), DTOs, and mapping the engine's answers to status
codes and JSON. Implements `spec/api.openapi.json`, whose worked cases run through
these routes in test `api_11`.

**Must never:** decide anything (every question goes to `lg-engine`'s `AgentApi`), hold
business rules, talk to the database or a ledger, or depend on `lg-worker`.

**Built in:** milestone 5 (the agent's routes); the organisation's routes follow with
onboarding and registration.
