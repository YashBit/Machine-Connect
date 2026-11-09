# apps/api

The API server binary: startup only. It builds the runtime (`lg-runtime`), mounts the
routes (`lg-api`) and serves; or runs an operator's command.

```
liquid-gate-api [serve]
liquid-gate-api admin create-organisation <name> <owner-email> [--test]
liquid-gate-api admin create-api-key <organisation-id> <label> [--test]
liquid-gate-api admin revoke-api-key <api-key-id>
```

Settings come from the environment; `dev/README.md` lists them.

**Built in:** milestone 6 (the organisation's routes, the admin commands); the agent's
routes join in milestone 8.
