# LocalNet

A complete Canton network on one machine, for the L4 scenarios and for a full run of
Liquid Gate: open an account, register an agent, complete a payment. It is Splice's own
LocalNet (`third_party/splice`, release 0.5.18, Canton 3.4) with C8's DAR uploaded.

```bash
cd "$(git rev-parse --show-toplevel)" \
&& python3 dev/localnet/localnet.py up \
&& set -a && . dev/localnet/localnet.env && set +a
```

It needs Docker with about 8 GB of memory, `curl` and Python 3.10. The first start
downloads the images; after that a fresh network takes two to three minutes. `up` is safe
to repeat. `down` stops it and deletes its data, so the next `up` has new party ids.

## What runs

| Container | What | On this machine |
|---|---|---|
| `lg-localnet-canton` | The provider's participant, the Super Validator's participant, the synchronizer | JSON Ledger API `127.0.0.1:3975` (provider), `:4975` (Super Validator); gRPC `:3901`, admin `:3902` |
| `lg-localnet-splice` | The provider's validator app, the Super Validator app, Scan | validator `127.0.0.1:3903`, Scan `127.0.0.1:5012` |
| `lg-localnet-postgres` | Their database | not published |

The provider (Splice calls it `app-provider`) stands in for C8: its participant hosts the
provider's party and every party Liquid Gate opens.

## What `up` sets up

1. Starts the containers and waits until they are healthy.
2. Lets the ledger user `ledger-api-user` act as the provider, and read and execute for
   any party. It is also a participant admin, so it can open external parties.
3. Uploads and vets C8's DAR (`third_party/c8`) on the provider's participant.
4. Writes `dev/localnet/localnet.env` (ignored by git): the `CANTON_*` settings the API
   reads, `LG_LEDGER_*` for LNT-01, and `LG_L4_WALLET_URL` with `LG_L4_WALLET_TOKEN` for
   the provider's wallet, which can tap Canton Coin:

```bash
curl -sf -X POST "$LG_L4_WALLET_URL/v0/wallet/tap" \
  -H "Authorization: Bearer $LG_L4_WALLET_TOKEN" \
  -H 'Content-Type: application/json' -d '{"amount":"100.0"}'
```

The amount is in dollars; the wallet receives its worth in Canton Coin.
For about a minute after a fresh start this can answer 429 ("Traffic balance below reserved
traffic amount"), until the validator's first traffic arrives: try again.

**Development only.** LocalNet's tokens are signed with the public secret `unsafe`, so
whoever reaches a port controls the ledger. That is why every port listens on this machine
only. Keep it so.

## The images

`up` runs Splice's published images (`ghcr.io`). Where they can't be downloaded, as in a
cloud sandbox that blocks GitHub's container storage, it builds the same two images from
the GitHub release archives, checked against the sha256 in `localnet.py`. The one
difference: those run Canton 3.4.11, the last 3.4 release published as an archive, while
the published images run a 3.4.12 snapshot.

## Updating Splice

Replace `third_party/splice/localnet` with the new tag's `cluster/compose/localnet`, and
change `third_party/splice/VERSION` and the versions at the top of `localnet.py`. The
participant's version must match the spec we pin (`third_party/canton`): LNT-01 checks it.
