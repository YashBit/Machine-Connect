# apps/worker

The worker binary: startup only. It builds the runtime (`lg-runtime`), starts
`lg-worker`'s loops and stops on Ctrl-C or SIGTERM.

```
liquid-gate-worker
```

It sends waiting payments, settles those whose outcome isn't recorded, and finishes the
organisation's signed actions. Without it, payments stay `pending`. Settings are the
API's (`dev/README.md`). Several may run at once: give each its own `LG_INSTANCE`.

**Built in:** milestones 7 and 9.
