# Liquid Gate — Build README

> **For the next chat.** You are picking up Liquid Gate after the design phase. The full design is in `liquid_gate_technical_design.tex` (upload it alongside this file). This README is the short version: what we are building, what is decided, what to port from **wallet-backend**, and in what order to build. Much of v0.1 is a port, not an invention — reuse wallet-backend wherever it already does the job, and change only what this README says to change.

> **Updated 7 Nov 2026: as built.** The milestones are renumbered (§7): `lg-canton` became its own milestone (3) and the agent API contract became milestone 5 (D47), so every later milestone moved up, and Arc is now 12–16. §4 describes the schema as built (migrations 0001 and 0002; D36–D41, D48). `POST /v1/payments` replaced `POST /v1/intents` (D52). Decisions made since 28 Oct live in `docs/adr/` (0002–0005); where this README and an ADR disagree, the ADR is the newer word.

> **Updated 28 Oct 2026: Arc.** Liquid Gate now has two **rails** (ledgers). v0.1 builds Canton plus the seam that lets a second rail plug in (§2, §4, §6, Stages 1–5 in §7). v0.2 adds **Arc**, Circle's EVM chain (Stage 6 in §7; the full technical picture in §10). wallet-backend has no EVM code, so on Arc we port its *patterns*, not its code (§3.7). Arc facts marked "to confirm" come from memory, not from Arc's current docs: check them before building on them.

---

## 1. What Liquid Gate is

Liquid Gate lets an organisation's LLMs pay on a ledger **without the organisation signing each payment** and **without the LLM ever holding the organisation's key**.

The ledger is a **rail**: Canton in v0.1, Arc added in v0.2. Everything above the rail is the same on every rail: budgets, admission, the decision record, and the SDK's two tools.

- The **organisation** signs only to change authority: create its ledger identity, register an agent, revoke one.
- The **agent** (an LLM plus our SDK) signs each payment with its own key, inside the SDK, out of the model's context.
- **Liquid Gate** holds no key that can move an organisation's funds. It checks every payment against the agent's budget, records it, and submits it as the rail's **provider**: C8's validator party on Canton, Liquid Gate's relayer account on Arc. The ledger (on Arc, our delegation contract) checks the signatures again. On Arc the relayer signs the *transaction* that carries the payments and pays its gas, but the contract moves funds only with the agent's signature.
- Neither the agent nor Liquid Gate can move funds alone.

**v0.1** is a send-only testbed: an agent pays preapproved receivers in **CC (Canton Coin)** and **cETH**, within a budget, and every decision is recorded as data on where LLMs add value before `.execute()`.

**Key scenario (the v0.1 acceptance test):** a research firm onboards, funds its party with CC, registers one LLM with a budget (50 CC per payment, 500 CC per day, three permitted vendors), the LLM calls `pay()` and the payment settles; a payment to a fourth vendor is refused with a reason; the firm revokes the agent and its next payment is refused.

**Key scenario on Arc (the v0.2 acceptance test):** the same story in **USDC** on Arc. The firm connects its wallet, approves the delegation contract for a USDC amount, registers the LLM (50 USDC per payment, 500 USDC per day, three permitted vendors); the payment settles; the fourth vendor is refused; the firm revokes the agent from its own wallet, on-chain, and the next payment is refused. The model's calls are identical to the Canton run.

**Versions:** v0.1 = Canton + the rail seam · v0.2 = Arc · v0.3 = the conceptual leap for LLMs (to be designed).

---

## 2. Decisions that are final

Updated after the design review: limits, budgets (rolling window), payment expiry, nonces, duplicates, fees and batching. Updated again for the Arc integration: rows marked **(rails)** changed or are new. Decisions that only concern Arc are proposals, in §2.1.

| Area | Decision |
|---|---|
| Backend | Our own Rust backend. On Canton it talks directly to C8's participant (JSON Ledger API v2), no gateway. On Arc it talks to Ethereum JSON-RPC nodes. **(rails)** |
| Rails **(rails)** | A rail is one ledger plus its signing scheme and its submitter. Each rail implements one Rust trait, `Rail`, in its own crate (`lg-canton`, `lg-arc`). Nothing above `lg-rail` names a chain. v0.1 ships Canton and the seam; v0.2 adds Arc. |
| Rail selection **(rails)** | The org picks a rail when it funds a **rail account**, in onboarding's "Fund your account" step (v0.1 lists Canton only). An org may fund several rails. Each receiver on the allowlist carries its rail and address, so **the receiver fixes the rail** for each payment. `pay()` never names a chain. Funds never cross rails: no bridge. |
| Ledger identity | One **rail account** per organisation per rail. **(rails)** Canton: one external party, hosted on C8's participant, threshold 1, opaque random hint. Arc: the org's own EVM address, proven with a signed sign-in message (EIP-4361). |
| Organisation key | Per rail. **(rails)** Canton: one Ed25519 key for identity and signing. Arc: the org's secp256k1 wallet key (browser wallet or KMS). On every rail it lives in the org's browser/SDK or its own signing service (KMS/HSM). Never reaches us, never on an agent's host. |
| Agent key | **One** secp256k1 key per agent **per rail**, held by the SDK, so a leaked key can't spend on the other rail. **(rails)** Canton: signs payments in C8's format. Arc: signs EIP-712 typed data. Under a separate prefix it signs the agent's other requests (e.g. status). |
| API key | A credential, not a key: lets the org's software call us. Prefixed (`lg_live_`, `lg_test_`), ≥256 bits, stored only as HMAC-SHA-256 with a pepper. |
| Authority | **One `SignedTransferDelegation` per agent**, signed once by the org. Not one per org (shared nonce stalls everyone, no per-agent revocation), not a party per agent (fragments funds, key too powerful). On Arc: one registration per agent in our delegation contract, sent from the org's wallet (§10.3). **(rails)** |
| Provider | Canton: C8's validator party is the only submitter. Arc: Liquid Gate's relayer account is the only caller allowed to execute payments; it pays gas in USDC; its key lives in a KMS and cannot move an org's funds without an agent's signature. **(rails)** |
| Limits | One budget per agent per instrument, enforced at admission (the delegation holds no caps). **No child scopes in v0.1.** On Canton the ledger itself caps nothing, so fund each testbed party only with what the organisation would accept losing. On Arc, the org's ERC-20 allowance to the contract caps total exposure on-chain. **(rails)** |
| Budgets | Per agent **per instrument**: CC, cETH and USDC are never added together. **(rails)** Two-phase holds: hold at admission, post on execution, void on drop. Append-only holds and settlements, no stored totals (D37). **Rolling 24-hour window**, not calendar days (calendar days allow 2× the limit around midnight): a payment fits if the open and posted holds of the last 24 hours, plus its amount and fee, stay within the daily limit. |
| Payment expiry | **5 minutes** from signing by default. Each agent has a maximum; admission refuses anything longer. A refused payment stays valid on the ledger until it expires (a refusal doesn't advance the nonce), so expiry must stay short. |
| Nonces | A refusal at admission uses no nonce; admission returns the next expected nonce. When an intent is dropped, its agent's later pending intents are dropped too (they can't execute out of order). `payment_status()` reports drops, and the SDK re-signs from the ledger nonce. On Arc there is a second nonce, the relayer account's, managed only by `lg-arc`. **(rails)** |
| Duplicates | Two layers. The SDK makes each payment's id (`pay_` + a UUIDv7) before any network call, and the id is the idempotency key, so its own retries return the first payment (D48). The model may also call `pay()` twice: admission refuses the same receiver, amount and memo from the same agent within **10 minutes** (set per budget; 0 turns it off) with reason `possible_duplicate`. `pay()` returns a payment id at once, so the model checks `payment_status()` instead of paying again. |
| Fees | The fee stays inside the signed message (so no one can inflate it) but is never hardcoded in the SDK: the SDK fetches the current fee for the receiver's rail from Liquid Gate before signing. Each budget holds a maximum fee; admission refuses a fee below the current one or above the maximum. The budget hold covers amount + fee. Fee amounts and who pays what stay parked. |
| Batching | One organisation **and one rail** per batch. **(rails)** A batch the ledger definitely rejects is **requeued**, not dropped: nothing executed, so only the payment that fails on its own is dropped (see A3.5). |
| Reservations | Canton only: holdings reserved at admission, in the same DB transaction as the budget hold. Arc has account balances, not coins: admission checks balance and allowance instead (§10.4). **(rails)** |
| Amounts | Integer **base units** per instrument: `NUMERIC(38,0)` in Postgres, `i128` in Rust, and each instrument's `decimals` in the `instruments` table (CC: 10; USDC on Arc: 6, to confirm). Decimal strings on the wire. Never floats. Over-precise values refused, never rounded. Canton's `show @Decimal` rendering is computed from base units. **(rails)** |
| Storage | One Postgres cluster: primary, synchronous standby, read replica (analysis), PITR backups. Fresh baseline migration. |
| Memo | Signed, required; carries the payment's purpose. On Arc only its hash goes on-chain and the text stays with us, because Arc transactions are public. **(rails)** |
| SDK | Python first; exposes two tools to the model: `pay()` and `payment_status()`. No fee values in the SDK. It picks the signing scheme from the receiver's rail, and takes receivers (rail + address) from its own config, written by the org at registration, never from Liquid Gate, so a compromised Liquid Gate can't redirect a payment. **(rails)** |
| Deferred | Setup contracts, withdrawal / org-signed transfers, child scopes, holding maintenance, on-ledger capped delegations ("Option C"), fees model, moving funds between rails (bridges), Arc's opt-in privacy features. **(rails)** |

### 2.1 Arc decisions (proposed, confirm before Stage 6)

| Area | Proposal | Why |
|---|---|---|
| Delegation | Our own small Solidity contract, `LiquidGateDelegation`, mirroring `SignedTransferDelegation`: the org registers an agent address and a registration id; the agent signs EIP-712 payments with a per-agent nonce; only the relayer may execute; the org revokes alone (§10.3). | Same model as Canton, small audit surface. **Rejected:** smart accounts with session keys (ERC-4337): depends on a bundler and paymaster being available on Arc, larger audit surface. **Rejected:** a funded wallet per agent paying with EIP-3009 `transferWithAuthorization`: same reason as no party per agent (fragments funds, key too powerful). |
| Funding | Funds stay in the org's own address. The org approves the contract for a USDC amount (ERC-20 `approve`); the contract pulls with `transferFrom`. | The org keeps custody. The allowance is an on-chain cap on total exposure, which Canton doesn't give us. |
| Revocation | `revoke(agent)` sent from the org's wallet: on-chain, effective in the next block, needs no one else. Setting the allowance to 0 stops every agent at once. | On Arc this settles the question still open on Canton (who controls the archive). |
| Batching | `executeBatch` runs each payment in its own sub-call; a failing payment emits `Skipped(reason)` and the rest continue. | One bad payment can't stop the batch, so the requeue-and-split search (A3.5) is needed only when a whole transaction reverts. |
| Finality | A mined transaction's receipt is final. | Arc's BFT consensus gives deterministic finality, so there is no confirmation depth (to confirm). |
| Upgrades | Non-upgradeable contract; a new version is a new deployment and a re-registration. | No proxy, no admin key: the smallest audit surface. |
| Tooling | Foundry for the contract (`forge` tests, fuzz and invariant tests, `anvil` locally); `alloy` in Rust; `eth-account` in the Python SDK; OpenZeppelin's `ECDSA`, `EIP712` and `SafeERC20`. | The standard EVM stack; all of it works on any EVM-compatible chain. |
| Network | Arc testnet for v0.2; mainnet only once it is live and the contract is audited. | The contract moves money and is new code. |

---

## 3. Port map from wallet-backend

Paths are relative to the wallet-backend repo. **Port** = take the logic (and SQL/tests) as they are, in Rust. **Change** = what differs for Liquid Gate. Sections 3.1–3.6 build the **Canton** rail. Section 3.7 maps the same files to the **Arc** rail, where we reuse the pattern but not the code.

### 3.1 Ledger communication

| wallet-backend | Liquid Gate | Change |
|---|---|---|
| `common/services/ledger/ledger_api_base_client.py` | `lg-canton`: HTTP client, retry and error contract | One Rust error type: **definitely rejected** vs **outcome unknown**. The type lives in `lg-rail` and every rail maps its errors onto it (Arc's mapping: §10.5). |
| `tests/unit/test_ledger_api_base_client.py` | Rust tests for the client | Port as the executable spec of the retry contract (table below). |
| `common/services/ledger/ledger_api/client.py` (`prepare`, `execute_prepared_and_signed`) | Interactive submission | Keep the write-ahead: record offset lower bound + pending command *before* execute. |
| `common/services/idp/auth_headers_manager.py` | Keycloak token cache | Our own Keycloak client + ledger user. Refresh 30 s before expiry, one refresher at a time. |
| `common/services/token_standard_api.py`, `common/util/registry_choice_context.py` | Registry client | Only if the drain needs registry context (open question). Failover across addresses; dialect trait. |
| `common/services/validator_api.py` | Validator API client | Open/issuing mining rounds (Amulet holding valuation). |
| Network config JSON | `config/` | Reuse as is (synchronizer, registries, dialects, template ids). |
| Participant `openapi.yaml` | Generated Rust types | Reuse directly; generate, don't hand-write. |

**Retry and error contract (port exactly):**

| Situation | Client | For a submission |
|---|---|---|
| 500, read/connect timeout | Retry | Outcome unknown |
| 400, 401, 403 | Never retry | Definitely rejected |
| 404 | Not-found, takes priority | Definitely rejected |
| 409 | No retry unless call allows retry-on-conflict | Definitely rejected (allocation checks visibility) |
| Canton gRPC `UNAVAILABLE` | No retry | Outcome unknown |
| Canton `FAILED_PRECONDITION` | Retry only known causes | Depends |
| Canton error in plain 500 body | Retry | Outcome unknown |
| Short-circuit callback | Abort retries with ledger error | As callback decides |

### 3.2 Onboarding and the organisation's signature

| wallet-backend | Liquid Gate | Change |
|---|---|---|
| `common/services/ledger/ledger_api/onboarding.py` (`generate_external_party_topology`, `allocate_external_party`) | Party allocation | Allocation runs as a durable job; 409 or final failure = success if the party is visible. |
| `common/services/ledger/ledger_api/_util.py` (`fingerprint_from_party_id`) | Party record check | Party id suffix must equal the key fingerprint. |
| `tests/helpers/utils.py` (`sign_transaction_hash_b64`) | Org-side signing helper (browser/SDK/signing service) | Raw Ed25519 over the base64-decoded hash; `SIGNATURE_FORMAT_RAW`, `signedBy` = fingerprint. |
| `common/services/ledger/tx_types/prepare_runtime.py` (`run_definition_prepare`), `common/services/transfer/service.py` (`prepare_transfer_tx` guard) | Prepare path for org signatures | Command id + idempotency key; block in-flight/completed commands. |
| `backend/routes/transaction.py` (`execute_transaction`, `/command/{id}/status`) | Execute + status for org signatures | Byte-match the signed transaction against the stored prepare. 120 s dedup on execute. |

### 3.3 Delegation and signed payments

| wallet-backend | Liquid Gate | Change |
|---|---|---|
| `common/services/signed_batch/intent.py` (`canonical_message`, `sign_intent`, `generate_signing_key`, `public_key_der_hex`) | `lg-core` canonical message; SDK signing | Signing is **deterministic ECDSA (RFC 6979)**; the reference randomises. Message must match the Daml byte for byte. |
| `tests/unit/test_signed_batch_intent.py`, `contracts/contracts-test/daml/TestSignedBatch.daml` | `tests/golden/` | **Port first.** Compare canonical messages; verify the Daml signatures (`ALICE_PUB`, `ALICE_LEG1_SIG`, `ALICE_MEMO_SIG`); never compare signature bytes. |
| `backend/routes/signed_batch.py` (`register_delegation`, `submit_intent`) | `POST /v1/agents`, `POST /v1/payments` | Agent registration takes one public key + budget. A payment carries its payment id, the idempotency key (D48). New: `GET /v1/fees` for the current fee. |
| `common/services/ledger/tx_types/transfer/signed_batch_delegation.py` (`prepare_payload`) | Delegation create | `user` = org party, `provider` = C8 validator party, agent public key, new registration id, nonce 0. |
| C8 `SignedTransferDelegation` (package `transfer-with-fee-v117`, module `Cantor8.SignedBatch`) | Used as is | Read the Daml for `_Execute`, `TransferWithFee_ExecuteSignedGrouped` and the **archive choice** (not yet read). |

**Canonical message (v3):**
```
c8/signed-batch/v3|sender|provider|registration_id|receiver|amount|instrument_admin|instrument_id|fees|nonce|expiry_micros|memo
```
ECDSA secp256k1 over SHA-256 of the UTF-8 bytes; DER signature and key, hex. Amounts rendered like Daml `show @Decimal` (`10` → `10.0`, `15.000` → `15.0`, max 10 decimals). Memo last. Agent requests use a **different prefix** (e.g. `lg/request/v1|…`) with a timestamp and nonce, so they can never verify as payments.

### 3.4 Send (the agent rail)

| wallet-backend | Liquid Gate step | Change |
|---|---|---|
| `common/services/signed_batch/pool.py` (`admit`) | **A2 Admit** | One DB transaction: budget hold + holding reservations + pooled intent + decision row. Checks: signature, nonce chain, agent status, expiry within the agent's maximum, fee, receiver allowlist, duplicates, limits. |
| `common/services/signed_batch/assembly.py` (`run_assembled_drain`) | **A3.1 Take a batch** | **One organisation per batch.** Batch id = command id = fencing token; `SKIP LOCKED` + lease. Re-point intents at the delegation's current contract id. |
| — (new) | **A3.2 Gather inputs** | Use the holdings reserved at admission; replace only inactive ones. |
| `common/services/signed_batch/preflight.py` (`preflight`) | **A3.3 Preflight** | Per delegation, nonce order; 60 s expiry margin; nonce ahead waits, behind drops; add agent-status check. One bad intent drops its delegation's group. |
| `common/services/ledger/tx_types/transfer/signed_batch_gtwf.py` | **A3.4 Submit** | `TransferWithFee_ExecuteSignedGrouped`, actAs provider only, readAs senders. |
| `common/services/signed_batch/drain.py` (`drain_once`) | **A3.5 Record** | Executed → post holds, consume reservations. Definite rejection (400/403/404/409/422) → nothing executed, so **requeue**: intents back to `pending`, holds and reservations kept (inactive holdings are replaced at A3.2). Find the failing intent with smaller batches: split by agent, then shorter prefixes of that agent's nonce chain. If the error names an inactive holding or delegation contract, refresh and retry. Drop only an intent that fails on its own or passes its attempt limit, plus its agent's later intents (void, release). Unknown → leave `draining`. |
| `common/services/signed_batch/drain.py` (`reconcile_stale_draining`) | **A4 Reconcile** | Transaction log first; else the ledger's delegation nonce decides (below = executed, rest back to pending). |
| `automation/tx_status_tracking/` | Confirmations | Not yet read. Follow completions from the recorded offset. |

### 3.5 Locking (holding reservations)

| wallet-backend | Liquid Gate | Change |
|---|---|---|
| `common/services/holding_input_reservations.py` (`reserve_amount_inputs`, `handle_execute_failure`) | Reserve / settle | Reserve **at admission**, keyed by intent; largest-first per party; explicit `state` column; atomic replacement at the drain. |
| `common/services/ledger/methods/holdings.py` (`get_balance`) | Read holdings | Token-standard holding interface. |
| `common/services/db/repo/holding_input_reservations.py` | Repo | `UNIQUE (holding_cid)`. |
| `common/services/transaction_outcome_hooks.py` | Outcome hooks | Release on definite non-commit, hold on unknown. |
| `automation/jobs/holding_input_reservation_reconciliation.py` | Cleanup job | Pending submission protects its rows; 10 s cooldown after consume. |

### 3.6 Storage

| wallet-backend | Becomes | Change |
|---|---|---|
| `0050_signed_batch`, `0051` | `intents`, `intent_fees` | As built (D39): one live intent per **`(delegation_id, nonce)`** (the contract id changes every payment); intents point at their delegation, receiver and instrument instead of copying them; `organisation_id`, `agent_id`, `idempotency_key` (the payment id, `UNIQUE (agent_id, idempotency_key)`), `attempts`; memo `NOT NULL`; signed fields can't change; the fee legs in `intent_fees`. |
| `0039` | `reservations` | Explicit state column; owner = intent; no bucket column. No `held` state and no clock expiry: a row follows its intent, and consumed rows stay, so no cooldown is needed (D38). |
| `0029` | `jobs` | One table for all background steps, with `kind`; each job leased to one worker and reclaimed when its lease runs out (ADR 0005). |
| `common/services/db/transaction_log.py` (+ `0011` offset bound) | `submissions`, `transaction_log` | Split (D36): `submissions` holds each command's current state (compare-and-set), its offset bound and the prepared transaction's hash; `transaction_log` keeps every move, written by trigger, chained by `from_status`. The prepare guard and the write-ahead are ported in `lg-store/src/submissions.rs`. |
| `signed_batch_parties` | — | Dropped: readiness replaces the allowlist. |

Everything else in the wallet-backend schema is out of scope for v0.1. Rail columns and the new tables (`rail_accounts`, `instruments`, `receivers`, `relayers`, `rail_cursors`) have no wallet-backend source: see §4.

### 3.7 Arc: what carries over from wallet-backend

wallet-backend is Canton-only, so nothing here is a code port. Read each file for the **pattern**: the order of steps, the failure handling, the tests. Then build the Arc version in `lg-arc` or `contracts/arc/`.

| wallet-backend | Pattern reused on Arc | What's different on Arc |
|---|---|---|
| `common/services/ledger/ledger_api_base_client.py` + `tests/unit/test_ledger_api_base_client.py` | One client, one retry policy, two failure classes, a test table as the executable spec | JSON-RPC errors instead of HTTP + Canton codes. New table: §10.5. |
| `common/services/ledger/ledger_api/client.py` (`prepare`, `execute_prepared_and_signed`) | Write-ahead before every external write | The relayer signs first, so the transaction hash is known before sending. Record hash + account nonce, then broadcast. Re-sending the same signed bytes can't execute twice. |
| `common/services/signed_batch/intent.py` (`canonical_message`, `sign_intent`) | One canonical encoding, deterministic signing, key helpers | EIP-712 typed data instead of a pipe string; keccak256 instead of SHA-256; 65-byte `r‖s‖v` instead of DER; the agent is identified by its address, not its public key. |
| `tests/unit/test_signed_batch_intent.py`, `contracts/contracts-test/daml/TestSignedBatch.daml` | Golden vectors shared by every implementation | `tests/golden/eip712/`: the same digests from Solidity (`forge test`), Rust (`alloy`) and Python (`eth-account`). |
| `backend/routes/signed_batch.py` (`register_delegation`, `submit_intent`) | `POST /v1/agents`, `POST /v1/payments` | Registration is the org's own wallet transaction; we confirm it from the `Registered` event. Intents carry `rail`. |
| `common/services/ledger/tx_types/transfer/signed_batch_delegation.py` (`prepare_payload`) | Building the authority grant | No prepare/execute round trip for the org: the wallet builds and sends the transaction. |
| `common/services/ledger/ledger_api/onboarding.py` | Proving the org controls its ledger identity | Replaced: no party to allocate. The org signs a sign-in message (EIP-4361) and we verify it recovers to its address. |
| `common/services/signed_batch/pool.py` (`admit`) | A2: every check plus the budget hold in one DB transaction | Funds check uses balance and allowance minus open holds; no holding reservations. On-chain reads happen *before* the DB transaction (rule 2). |
| `common/services/signed_batch/assembly.py` (`run_assembled_drain`) | A3.1: one batch, fencing token, `SKIP LOCKED` + lease | Unchanged, except a batch is one org **and** one rail. |
| `common/services/signed_batch/preflight.py` (`preflight`) | A3.3: per-agent nonce order, expiry margin, drop the group on a bad intent | Nonces come from the contract's `nonceOf(agent)`. |
| `common/services/ledger/tx_types/transfer/signed_batch_gtwf.py` | A3.4: one grouped submission | One `executeBatch` call, encoded with `alloy`'s `sol!` bindings. |
| `common/services/signed_batch/drain.py` (`drain_once`) | A3.5: record outcomes; requeue on definite rejection | Simpler: per-payment outcomes come from `Executed`/`Skipped` events. A reverted transaction (receipt status 0) executed nothing: requeue. |
| `common/services/signed_batch/drain.py` (`reconcile_stale_draining`) | A4: transaction log first, else the delegation nonce decides | Same rule: transaction hash → receipt first; else the contract nonce (below = executed, rest back to pending). |
| `common/services/db/transaction_log.py` | Append-only submission log with its ledger position | Columns for relayer, account nonce, transaction hash, block number. |
| `automation/tx_status_tracking/` | Follow completions from a recorded position | Follow contract events with `eth_getLogs` from a block cursor (`rail_cursors`). |
| `common/services/holding_input_reservations.py`, `common/services/ledger/methods/holdings.py` | — | Not used: an account chain has balances, not coins to reserve. |
| `common/services/idp/auth_headers_manager.py` | — | Not needed unless the RPC provider requires an API key header. |

---

## 4. Data model (as built: migrations 0001 and 0002)

Built in milestone 4 (`crates/lg-store/migrations`). This section describes what the migrations do; if the two ever disagree, the migrations win. A merged migration never changes: a change is a new migration (D43).

Every customer row carries `organisation_id` and points at other customer rows through composite keys that include it, so no row can point at another organisation's (D41). The shared reference tables (`rails`, `instruments`, `relayers`, `rail_cursors`) carry none. Every row tied to a ledger carries `rail` (`canton` | `arc`). Ids are UUIDv7, made by the database (D35). Amounts are `NUMERIC(38,0)` base units and cross into Rust as text, in one place: `lg-store/src/units.rs` (D42). Statuses change only by compare-and-set. The Arc tables and columns are in the baseline although v0.1 fills only the Canton ones: adding a column now is cheap, migrating live money tables later is not.

| Group | Tables |
|---|---|
| Customers and agents | `organisations`, `memberships`, `api_keys` (only an HMAC of the key), `agents`, `request_nonces`, `rail_accounts` (one per organisation per rail: a Canton party id or an Arc address) |
| What each agent may spend | `delegations` (one live per agent per rail), `receivers` (the allowlist: rail, address, label), `budgets` (one per agent per instrument), `budget_holds` and `budget_settlements` (two-phase and append-only, with no stored totals: D37) |
| Rails | `rails`, `instruments` (rail, ledger id: Canton admin + instrument id, or Arc token address; `decimals`), `relayers` (Arc: address, KMS key id, next account nonce), `rail_cursors` (the last Canton offset or Arc block a follower read) |
| Payments in progress | `intents` and `intent_fees` (the signed payment; it points at its delegation, receiver and instrument instead of copying them: D39), `reservations` (Canton holdings, following their intent: D38), `submissions` (every command sent to a ledger, with its current state) and `transaction_log` (every move, written by trigger: D36), `jobs` (background steps) |
| Record | `decisions` (every admission decision, findable by its payment id: D48, D58, migration 0002) |

**Invariants the database enforces.** Each is broken on purpose, with plain SQL, by a test named after its scenario in `crates/lg-store/tests/l1_invariants.rs`; every refusal names its constraint, and `StoreError` maps the name to a rule (D40).

- **Ownership and rails:** composite keys tie every row to its organisation; an intent's rail equals its receiver's, its instrument's and its delegation's; reservations exist only on Canton (OWN-01, RAL-01).
- **One of each:** one live rail account per organisation per rail, and one owner per ledger account; one live delegation per agent per rail, and a registration id used once per rail; one budget per agent per instrument; one row per ledger instrument (RAL-02, AGT-01, BUD-01, INS-01).
- **Intents:** `UNIQUE (agent_id, idempotency_key)`, where the key is the payment id (D48); one live intent per `(delegation_id, nonce)`, so a dropped or executed intent's nonce can be signed again; signed fields never change; batch, drop reason and settled time follow the status; at most 16 fees, one per instrument, each above zero and on the intent's rail (INT-01..04, FEE-01).
- **Budgets:** a hold at most once per budget per intent, and only on its own agent's budget; posted or voided at most once (HLD-01). The limits are checked under a row lock on the agent's budget for that instrument, inside the admission transaction (`lg-store/src/budgets.rs`): the per-payment cap; the rolling 24-hour sum of open and posted holds, plus amount and fee, within the daily limit; the fee within the maximum (HLD-02..05, the last a property test).
- **Reservations:** one live reservation per holding; a released one frees it; a consumed or replaced one never does (RSV-01).
- **Submissions:** a Canton submission reaches `preflight` only with its offset bound (the write-ahead); an Arc one always has its relayer, account nonce and hash; one Arc transaction per relayer account nonce; every move is logged, chained by the status it came from (SUB-01, SUB-02).
- **Jobs:** one per kind and request hash; a lease only while processing; attempts never above the maximum (JOB-01).
- **Keys:** an API key is stored only as a unique 32-byte HMAC; a request nonce is accepted once per agent (KEY-01).
- **Decisions:** an admitted decision names its intent and no reason, a refused one a reason and no intent; one decision per agent and payment id (DEC-01, DEC-02).
- **Append-only:** `intent_fees`, `budget_holds`, `budget_settlements`, `transaction_log` and `decisions` refuse UPDATE and DELETE (APP-01).

**State machines** (one trigger function, `lg_status_moves`: every status starts in its first state and moves only along these arrows; staying put is always allowed; any other move is refused by name, STM-01):

| Row | Moves |
|---|---|
| agent | `pending → active → revoked`; `pending → revoked` |
| rail account | `pending → active \| failed` (Canton: party allocation; Arc: sign-in proof verified). A failed row stays; a new attempt is a new row |
| delegation | `prepared → active → archived`; `prepared → archived` (on Arc, `active` and `archived` come only from the contract's `Registered` and `Revoked` events) |
| intent | `pending → draining → executed \| dropped`; `pending → dropped`; `draining → pending` (requeue after a definite rejection) |
| budget hold | open → posted \| voided (a hold's state is its settlement row) |
| reservation | `reserved → consumed \| released \| replaced` |
| Canton submission | `prepare_allowed → prepare_recorded → preflight → submitted → confirmed \| failed`. A drain batch starts at `preflight`; `preflight → confirmed` when the completion arrives before the submit answer; `failed` from any state not yet final. A failed submission stays failed: a retry is a new submission (D59) |
| Arc submission | `signed → broadcast → executed \| reverted` (`signed` is the write-ahead: hash recorded, not yet sent) |
| job | `pending → processing → completed \| failed`; `processing → retrying → processing` |

---

## 5. Rules for every line of code

1. **Never send a payment twice.** Retry only reads, prepares, and executes under participant deduplication. A batch the ledger definitely rejected may go out again in new batches: nothing executed, and the delegation nonce lets each payment execute at most once. On Arc, a stuck transaction is re-sent as the same signed bytes, or replaced under the **same relayer account nonce**; never sent again under a new one. Only one transaction per account nonce can ever be mined.
2. **No DB transaction open across a network call.** Write ahead before every external write; record the outcome in its own transaction; unknown outcomes belong to reconciliation. On Arc this includes the balance, allowance and nonce reads at admission: read first, then open the transaction.
3. **Two failure classes only:** definitely rejected (nothing happened: requeue or release) vs outcome unknown (hold, reconcile). Every rail maps its errors onto these two; no rail adds a third.
4. **No floats on the money path.** `i128` base units / `NUMERIC(38,0)` / decimal strings, with each instrument's `decimals` from the `instruments` table.
5. **Private keys that can move funds never reach the backend.** Org keys stay with the org; agent keys stay in the SDK; the model never sees either. The one key we hold is the Arc relayer's, in a KMS: it pays gas and cannot move an org's funds without an agent's signature.
6. **Golden vectors before anything that signs**, one set per signing scheme (Canton v3, EIP-712).
7. **Fail closed.** If a credential, budget, agent status, balance or allowance can't be read, refuse.
8. **One clock:** leases, expiries, windows and cooldowns use the database's clock. On Arc the contract also checks expiry against block time; the 60 s preflight margin covers the gap.
9. **Rails don't leak.** Only `lg-canton` and `lg-arc` know chain details. `pay()` never names a chain. Funds never cross rails.

---

## 6. First proposed layout and stack

> This was the proposal of 28 Oct. The repo's layout is in `README.md` and `docs/architecture.md`, and who may depend on whom in `tools/archcheck/rules.toml`. The `Rail` trait below is the first sketch; the real one is in `crates/lg-rail/src/rail.rs` (signing schemes use associated types, D7).

```
liquid-gate/
  crates/
    lg-core/      amounts (i128 base units + decimals), shared types,
                  signing schemes (canton_v3, eip712), signature checks
    lg-rail/      the Rail trait, the two-class error type, shared retry policy
    lg-canton/    participant, Keycloak, validator API, registry clients (was lg-ledger)
    lg-arc/       JSON-RPC client (alloy), contract bindings, relayer + nonce
                  manager, event follower                                   [v0.2]
    lg-store/     migrations, repositories, invariants
    lg-api/       HTTP API: onboarding, agents, intents, fees, status
    lg-worker/    drain, reconcile, allocation jobs, reservation cleanup, confirmations
  contracts/arc/  LiquidGateDelegation.sol, Foundry tests and scripts       [v0.2]
  sdk/python/     liquidgate: Agent, pay(), payment_status()
  config/
    canton/       network JSON (from wallet-backend)
    arc/          chain id, RPC URLs, USDC address, contract address        [v0.2]
  tests/golden/
    canton_v3/    vectors shared with C8's Daml test
    eip712/       vectors shared by Solidity, Rust and Python               [v0.2]
```

**The `Rail` trait** (sketch; the real one is settled in milestone 2):

```rust
#[async_trait]
pub trait Rail: Send + Sync {
    fn id(&self) -> RailId;                                   // Canton | Arc
    fn scheme(&self) -> &dyn SigningScheme;                   // builds and verifies the signed message
    async fn funds(&self, acct: &RailAccount, inst: &Instrument) -> Result<Funds, LedgerError>;
    async fn delegation(&self, d: &DelegationRef) -> Result<DelegationState, LedgerError>; // active + nonce
    async fn submit(&self, batch: &Batch) -> Result<SubmissionRef, LedgerError>;
    async fn outcome(&self, s: &SubmissionRef) -> Result<Outcome, LedgerError>;
    async fn follow(&self, cursor: &Cursor) -> Result<(Vec<RailEvent>, Cursor), LedgerError>;
}

pub enum LedgerError { DefinitelyRejected(Reason), OutcomeUnknown(Reason) }
```

Onboarding and registration differ too much between rails to share one method (a party allocation vs. a wallet transaction), so each rail crate exposes its own, and `lg-api` calls the one for the rail the org chose.

Candidate crates: `tokio`, `axum`, `sqlx` (migrations + compile-time checked queries), `reqwest`, `serde`, `k256` (secp256k1 ECDSA, RFC 6979), `ed25519-dalek`, `sha2`, `hmac`; for Arc, `alloy` (providers, signers, `sol!` contract bindings, EIP-712) and a KMS signer (`alloy`'s AWS signer, if we use AWS KMS). Python SDK: port `intent.py`, sign with a deterministic secp256k1 library (e.g. `coincurve`) or the Rust core via PyO3; for Arc, `eth-account` (`sign_typed_data`). Either way it must pass the same golden vectors. Solidity: Foundry, OpenZeppelin Contracts.

---

## 7. Build order

Seventeen milestones in six stages. Stages 1–5 (milestones 0–11) build v0.1 on Canton, with the rail seam built in. Stage 6 (milestones 12–16) adds Arc for v0.2. Each milestone belongs to exactly one stage. A stage says what becomes true once its milestones are done, so finishing a stage retires one kind of risk.

The numbers changed twice, and tags follow the new ones: `lg-rail` and `lg-canton` became separate milestones (2 and 3), and the agent API contract was inserted as milestone 5, before milestone 4 closed (D47).

### 7.1 The stages

| Stage | Milestones | What it builds | What finishing it indicates |
|---|---|---|---|
| 1. Ground | 0 | Repo, CI, access to a ledger | We can build, test and reach the ledger. |
| 2. Building blocks | 1–5 | `lg-core`, `lg-rail`, `lg-canton`, `lg-store`, the agent API | The contracts every later part leans on are pinned by tests: message bytes, failure classes, database invariants, the `Rail` seam, and what the model and the SDK see. No feature yet. |
| 3. Authority | 6, 7 | The organisation's signed actions | An organisation controls who may spend: it has a rail account, grants an agent, revokes it. The first real ledger writes. |
| 4. Money path | 8, 9 | Admission and the drain | A payment is checked, held, submitted and settled exactly once, within budget. The highest-risk stage. |
| 5. Agent and proof | 10, 11 | The SDK and the testbed | An LLM pays through tool calls without seeing a key, and the key scenario runs end to end. **v0.1 done.** |
| 6. Second rail: Arc | 12–16 | Contract, `lg-arc`, Arc onboarding, Arc money path | The same key scenario runs on Arc in USDC, and nothing above the rail had to change. **v0.2 done.** |

### 7.2 v0.1 on Canton (Stages 1–5)

The "Rail seam" column is the only new work the Arc integration adds to v0.1. It costs a trait, some columns and a screen; it is what makes Stage 6 a new crate instead of a rewrite.

| # | Stage | Milestone | Rail seam added | Done when |
|---|---|---|---|---|
| 0 | Ground | Repo skeleton, CI, local Canton (LocalNet) or DevNet access | `config/canton/`, leaving room for `config/arc/` | CI runs; the participant answers with our token |
| 1 | Building blocks | `lg-core`: canonical message, amounts, golden vectors | Amounts in base units + per-instrument decimals; a `SigningScheme` trait with `canton_v3` as its first implementation | All vectors pass, including the "must fail" and "decimals refused" cases |
| 2 | Building blocks | `lg-rail` + testkit: `Rail`, `LedgerError`, the retry contract, `FakeRail` | `lg-rail` holds the `Rail` trait and `LedgerError` | Ported retry tests pass; `FakeRail` passes the shared `Rail` conformance suite |
| 3 | Building blocks | `lg-canton`: participant client, Canton error mapping, token cache | `lg-canton` maps every Canton answer onto `LedgerError` | Ported client tests pass; the participant answers with our token on LocalNet (LNT-01) |
| 4 | Building blocks | `lg-store`: baseline migration, invariants, repositories | `rail` columns, `rail_accounts`, `instruments`, `receivers`, `relayers`, `rail_cursors` (§4) | Every §4 invariant is refused by name; random holds never pass the daily limit (property test) |
| 5 | Building blocks | Agent API: the model's two tools, the reason codes, the HTTP routes, agent request signatures (D47–D55) | Receivers by label: the model never sees a rail | Every worked case in `spec/api.openapi.json` runs through the real routes |
| 6 | Authority | Onboarding: sign-up, API key, "Fund your account", party allocation, the organisation's signing tool | The funding step lists rails (v0.1: Canton only) | An org gets an API key and a party it alone can sign for |
| 7 | Authority | Agent registration and revocation (delegation create/archive) | Delegations keyed by agent **and** rail | Org signs; delegation active on ledger; revoke refuses at once |
| 8 | Money path | Admission (A2): signature, nonce chain, expiry, fee, duplicates, budget hold, reservation, pool | Rail resolved from the receiver; refusal `rail_not_funded`; budgets per instrument | Over-budget, non-allowlisted, over-long expiry, wrong-fee and duplicate payments refused with reasons; the daily limit holds across midnight |
| 9 | Money path | Drain + reconcile (A3, A4) + confirmations | A batch is one org and one rail; the worker loops over rails | Payments settle; one bad payment in a batch doesn't stop the others; crash-point tests leave no payment in doubt |
| 10 | Agent and proof | Python SDK: `pay()`, `payment_status()`, `agent init`, `org …`, Ollama example | Receivers (rail + address) from the SDK's config; signing scheme chosen by rail | An Ollama model pays via tool call without seeing a key; a repeated `pay()` doesn't pay twice |
| 11 | Agent and proof | Testbed harness + `decisions` export | Each decision records its rail | The key scenario runs end to end and its data is queryable |

**v0.1 is done** when the key scenario (section 1) runs end to end on DevNet in CC, and cETH once confirmed.

### 7.3 v0.2: Arc (Stage 6)

Each milestone below says what we build, the technical detail, which wallet-backend files show the pattern, and when it is done. §10 explains the Arc concepts these milestones use.

#### Milestone 12 — Arc ground

**Build.** A Foundry project in `contracts/arc/` (`forge init`), with `anvil` (a local EVM node) started in CI. `config/arc/testnet.json`: chain id, primary and fallback RPC URLs, USDC's ERC-20 address and decimals, explorer URL, and later the contract address. A relayer key: a throwaway key for `anvil`, and a secp256k1 key in a KMS for testnet (AWS KMS supports the key spec `ECC_SECG_P256K1`). Test wallets for one org and one agent. Testnet USDC for the relayer and the org, from Circle's faucet (to confirm).

**Done when** CI runs `forge test`, and a Rust smoke test (`alloy`) sends a USDC transfer on Arc testnet and reads its receipt.

**wallet-backend:** none. Milestone 0 is the Canton equivalent.

#### Milestone 13 — The delegation contract and EIP-712 golden vectors

**Build.** `LiquidGateDelegation.sol` (interface and checks in §10.3), built on OpenZeppelin's `EIP712`, `ECDSA` and `SafeERC20`. The `eip712` signing scheme in `lg-core` (digest via `alloy-sol-types`, signature recovery via `k256`). `tests/golden/eip712/`: JSON vectors holding a domain, payment fields, the expected digest and a signature that must verify, plus must-fail cases (wrong chain id, wrong contract address, high-`s` signature, wrong nonce, expired, wrong registration id).

**Tests.** Unit tests for every check and every skip reason. Fuzz tests: random payments never execute twice, and the nonce moves only when a payment executes. Invariant tests (Foundry handlers): total pulled from an org never exceeds its allowance, a revoked agent never pays, only the relayer can execute. Static analysis with `slither` is optional but cheap.

**Done when** the Foundry tests pass, the same digests come out of Solidity, Rust and Python, and the contract is deployed to Arc testnet and verified on the explorer.

**wallet-backend:** `common/services/signed_batch/intent.py`, `tests/unit/test_signed_batch_intent.py`, `contracts/contracts-test/daml/TestSignedBatch.daml`. Read them for the method: one encoding, vectors shared by every implementation, compare messages and verify signatures.

#### Milestone 14 — `lg-arc`: the rail crate

**Build.** An `alloy` provider with a fallback RPC. `sol!` bindings for the contract and for ERC-20 (`balanceOf`, `allowance`). The error mapping of §10.5 onto `LedgerError`. A relayer nonce manager: one transaction in flight per relayer account, `relayers.next_nonce` advanced by compare-and-set, checked at start-up against `eth_getTransactionCount`. Gas from `eth_estimateGas` plus headroom, fee fields from the node's fee history (Arc's fee mechanism: to confirm). The write-ahead: sign → compute hash → `transaction_log` row in state `signed` → broadcast → `broadcast`. Receipt polling, and an event follower using `eth_getLogs` from the block in `rail_cursors`. All of it behind the `Rail` trait.

**Tests.** The error table as a test table against a mocked RPC, as in wallet-backend. Crash tests against `anvil`: kill the process after signing, after broadcasting, and before recording the receipt. After a restart, each case must resolve with no payment in doubt.

**Done when** those tests pass and `lg-arc` passes the same `Rail` conformance test as `lg-canton`.

**wallet-backend:** `common/services/ledger/ledger_api_base_client.py` + `tests/unit/test_ledger_api_base_client.py` (retry contract), `common/services/ledger/ledger_api/client.py` (write-ahead), `common/services/db/transaction_log.py`, `automation/tx_status_tracking/`.

#### Milestone 15 — Arc authority: onboarding, registration, revocation

**Build.** The Arc option in "Fund your account": connect wallet (the browser's EIP-1193 wallet provider), sign an EIP-4361 sign-in message (our domain, a one-time nonce, an expiry), and we verify it recovers to the address; the rail account becomes `active`. Then one wallet transaction to approve the contract for a USDC amount; we read the allowance back. Agent registration: the SDK generates the agent's Arc key; Liquid Gate creates the delegation row (`prepared`, new registration id); the dashboard asks the wallet to send `register(agent, registrationId)`; the follower sees `Registered` and marks it `active`. Revocation: the dashboard sends `revoke(agent)`. Liquid Gate marks the agent revoked in its database the moment the org asks, so admission refuses at once; the follower then records the `Revoked` event, the on-chain layer.

**Done when** an org on Arc registers an agent from its own wallet and revokes it, and the agent's next payment is refused both at admission and by the contract.

**wallet-backend:** `common/services/ledger/ledger_api/onboarding.py` (the step it replaces), `backend/routes/signed_batch.py` (`register_delegation`), `common/services/ledger/tx_types/transfer/signed_batch_delegation.py`.

#### Milestone 16 — Arc money path and SDK

**Build.** Admission for Arc: read balance, allowance and the agent's contract nonce first, then one DB transaction with every A2 check, the EIP-712 signature check and the funds check (§10.4). The drain: A3.1 unchanged; A3.3 with `nonceOf`; A3.4 an `executeBatch` call sent by the relayer; A3.5 from `Executed` and `Skipped` events; A4 reconcile by transaction hash, then by contract nonce. The SDK's Arc scheme: typed data built from the fee quote (`GET /v1/fees?rail=arc`), the receiver from its own config, signed with `eth-account`. Idempotency keys and `payment_status()` unchanged.

**Done when** the Arc key scenario (section 1) runs end to end on Arc testnet, crash-point tests leave no payment in doubt, and an org funded on both rails has the same agent pay a Canton receiver and an Arc receiver with identical model calls.

**wallet-backend:** `common/services/signed_batch/pool.py` (`admit`), `assembly.py` (`run_assembled_drain`), `preflight.py`, `common/services/ledger/tx_types/transfer/signed_batch_gtwf.py`, `drain.py` (`drain_once`, `reconcile_stale_draining`).

### 7.4 How the Arc milestones are coupled

Milestones 12 and 13 depend on nothing in v0.1, so they can start at any time, even beside Stages 1–5. Milestone 14 needs milestones 1 and 2 (the `SigningScheme` and `Rail` traits). Milestone 15 needs 14 and reuses the organisation's routes from 6 and 7. Milestone 16 needs 15 and reuses 8–10. The tightest link is 13 → 16: the contract's events and skip reasons are exactly what the drain records, so design them together, the way 8 and 9 are designed together on Canton.

**v0.2 is done** when the Arc key scenario runs end to end on Arc testnet (and on mainnet once it is live and the contract is audited), and a two-rail organisation works.

---

## 8. Open questions (resolve early; several block milestones)

| Question | Blocks | Who |
|---|---|---|
| **Answered 3 Nov** by C8's DAR (`PROGRESS.md` §5): the organisation archives the delegation alone, so revoke is on-ledger and immediate; execute checks nonce, expiry, signature, memo and fee legs; a grouped batch is all or nothing; `fees` lists the fee legs (D6). Still to ask C8: why the instrument allowlist check is commented out, and what changed in v119-0.0.2. | 7, 9 | Yash → C8 |
| Does the drain need registry context? | 9 | C8's Daml |
| **cETH:** registry address/dialect, and does the grouped transfer accept it? | v0.1 scope | C8 |
| Ledger rights for our user: act as C8's validator party, readAs our parties, execute signed submissions, allocate parties | 6, 7, 9 | C8 |
| Keycloak audience the participant expects | 0 | C8 |
| **Deposits:** a party receives CC automatically only with a transfer preapproval; otherwise the org must sign to accept each deposit. **Proposed:** transfer preapproval, created at onboarding with one org signature (check whether it expires and who renews it). | 6 | Us + C8 |
| Fees model: who pays traffic, any Liquid Gate fee (the mechanism is decided; the amounts are parked) | parked | PM |
| Postgres provider for DevNet and later (the migration tool is settled: `sqlx`, D34) | 11 | Us |
| Defaults still open: budget expiry, rate limits, attempts per intent before it is dropped (the reservation cooldown is gone, D38) | 8, 9 | Us |
| Self-reported model name/version on each payment (testbed data; `decisions.model` holds it) | 10, 11 | Proposed; confirm |
| Receivers in the SDK's config: who writes the file, and how it reaches the agent's host | 10 | Us |
| **Arc status:** is mainnet live? Chain ids, RPC endpoints, explorer, testnet faucet | 12 | Arc docs |
| **USDC on Arc:** ERC-20 address; decimals of the ERC-20 interface vs the native gas balance (believed 6 vs 18); any difference from standard USDC (e.g. transfers to blocklisted addresses revert, which we'd see as `Skipped`) | 13 | Arc docs |
| Arc's fee mechanism: how to estimate gas in USDC; how the base fee moves | 14, 16 | Arc docs |
| EVM differences on Arc that touch the contract: opcodes, block time, timestamp granularity, the finality guarantee | 13 | Arc docs |
| Contract audit before mainnet: who, and on which commit | v0.2 mainnet | Us |
| Relayer key custody: which KMS | 14 | Us |
| **Public payments:** on Arc anyone can see the org's address, the receiver and the amount (the memo text stays off-chain). Acceptable for the testbed? | 16 | Us + PM |
| Fee on Arc: reimburse the relayer's gas through the signed `fee` field, or absorb it (follows the parked fees model) | 16 | PM |

---

## 9. Glossary

- **Party** — an owner on the ledger. One per organisation; agents are not parties.
- **Participant** — the Canton node hosting our parties (C8's).
- **Delegation** — `SignedTransferDelegation`: the org's one-time grant to one agent key. Holds the key, provider, registration id and nonce.
- **Provider** — the only submitter on a rail: C8's validator party on Canton, Liquid Gate's relayer on Arc.
- **Delegation nonce** — per-agent counter on the ledger; each payment signs the next number, so it executes once and in order.
- **Request nonce** — one-time value in an agent's non-payment request; stops replay.
- **Signing nonce** — the secret inside each ECDSA signature; derived deterministically (RFC 6979).
- **Idempotency key** — sent with each payment so a retry returns the first payment instead of creating a second.
- **Intent / signed payment** — the agent's signed canonical message.
- **Holding** — a contract recording an amount of one instrument (a "coin").
- **Reservation** — our lock on a holding for one payment.
- **Hold / post / void** — the two-phase budget entries.
- **Rolling window** — the last 24 hours, measured from now; the daily limit applies to it.
- **Drain** — the worker that batches and submits one organisation's pending payments on one rail.
- **Requeue** — putting a definitely rejected batch's intents back to `pending` so they go out in new batches.

**Rails and Arc**

- **Rail** — one ledger plus its signing scheme and its submitter: Canton or Arc.
- **Rail account** — an organisation's identity and funds on one rail: a Canton party or an Arc address.
- **Instrument** — an asset on a rail (CC, cETH, USDC), with its number of decimals.
- **Base units** — an amount as a whole number of the instrument's smallest unit. At 6 decimals, 1 USDC = 1,000,000 base units.
- **EVM** — the Ethereum Virtual Machine. Arc runs Ethereum-compatible contracts, so Ethereum's tools work on it.
- **Account model** — addresses hold balances (Arc). Canton instead has holdings: separate contracts, like coins.
- **Address** — 20 bytes identifying an account: the last 20 bytes of the keccak256 hash of a secp256k1 public key.
- **keccak256** — Ethereum's hash function (the original Keccak, a close relative of SHA-3).
- **EIP / ERC** — Ethereum Improvement Proposal; an ERC is one that defines an application standard.
- **EIP-712** — the standard for signing typed, structured data. Its domain ties a signature to one chain and one contract.
- **ERC-20, allowance** — the token standard. `approve` lets a contract pull up to an amount from an address with `transferFrom`.
- **Relayer** — Liquid Gate's Arc account that sends transactions and pays their gas. Arc's provider.
- **Gas** — the fee for running a transaction. Paid in USDC on Arc.
- **Account nonce** — an address's transaction counter. Separate from the delegation nonce: the relayer has one, each agent has a delegation nonce in our contract.
- **Receipt** — the record of a mined transaction: status (1 succeeded, 0 reverted), gas used, events.
- **Event (log)** — data a contract emits during a transaction; how we learn what happened inside it.
- **Revert** — a failing EVM call undoes everything it changed; a reverted transaction executed nothing.
- **SIWE (EIP-4361)** — Sign-In with Ethereum: a signed message proving control of an address.
- **Finality** — the point after which a transaction can't be undone. On Arc, once it is in a block (to confirm).
- **Foundry, anvil, forge** — the Solidity toolkit, its local node, and its test runner.
- **alloy** — the Rust library for EVM chains: RPC, signing, contract bindings, EIP-712.

---

## 10. The Arc rail in detail

### 10.1 Arc in one paragraph

Arc is a Layer-1 blockchain from Circle, the issuer of USDC, announced in August 2025 and built for stablecoin payments. It is EVM-compatible, so Ethereum's contracts, wallets and tools work on it. Three things matter for Liquid Gate. **Gas is paid in USDC**, so the relayer needs only one asset and fees are in dollars. Its consensus engine, Malachite (a Rust BFT engine in the Tendermint family), gives **deterministic finality**: a transaction in a block is final. **Validators are permissioned at launch.** A public testnet has run since late 2025; whether mainnet is live was not confirmed when this README was written. Check all of this in Arc's docs before milestone 12.

### 10.2 Canton and Arc, side by side

| | Canton | Arc |
|---|---|---|
| Ledger model | Contracts; funds are holdings (coins) | Accounts; funds are balances |
| Who sees a payment | Only its stakeholders | Everyone: it is a public chain |
| Org identity | External party on C8's participant | The org's own EVM address |
| Org key | Ed25519 | secp256k1 (a normal Ethereum wallet) |
| Authority | C8's `SignedTransferDelegation` (Daml) | Our `LiquidGateDelegation` (Solidity) |
| Signed payment | v3 pipe string, SHA-256, DER signature | EIP-712 typed data, keccak256, 65-byte `r‖s‖v` |
| Domain separation | The `c8/signed-batch/v3` prefix | EIP-712 domain: name, version, chain id, contract address |
| Funds at admission | Holdings reserved per payment | Balance and allowance checked, minus open holds |
| Exposure cap on the ledger | None | The org's ERC-20 allowance |
| Submitter | C8's validator party, via our ledger user | Our relayer account, paying gas in USDC |
| We talk to | JSON Ledger API v2 + Keycloak | Ethereum JSON-RPC |
| Nonces | Delegation nonce | Delegation nonce in the contract + the relayer's account nonce |
| Batch with a bad payment | Ledger rejects all; we requeue and split | Contract skips that payment; the rest execute |
| Finality | Completion at a ledger offset | A receipt in a block |
| Revocation | The archive choice (who controls it: open) | `revoke()` from the org's wallet, alone |
| Local testing | LocalNet | `anvil`, then Arc testnet |

### 10.3 The delegation contract

The contract does on Arc what `SignedTransferDelegation` does on Canton: it holds each agent's authority and nonce, checks every signature, and lets only the provider submit. Interface sketch (the real one is written in milestone 13):

```solidity
interface ILiquidGateDelegation {
    struct Payment {
        address org;            // the org's rail account; funds are pulled from here
        address agent;          // address of the agent's Arc key
        bytes32 registrationId; // new on each registration; old signatures die with it
        address receiver;
        address token;          // USDC's ERC-20 address on Arc
        uint256 amount;         // base units
        uint256 fee;            // base units, paid to the provider; 0 while fees are parked
        uint256 nonce;          // must equal nonceOf(agent)
        uint64  expiry;         // unix seconds, checked against block.timestamp
        bytes32 memoHash;       // keccak256(bytes(memo)); the memo text stays off-chain
    }

    // Sent by the org's own wallet
    function register(address agent, bytes32 registrationId) external;
    function revoke(address agent) external;

    // Sent only by the relayer (the provider)
    function executeBatch(Payment[] calldata payments, bytes[] calldata signatures) external;

    function nonceOf(address agent) external view returns (uint256);

    event Registered(address indexed org, address indexed agent, bytes32 registrationId);
    event Revoked(address indexed org, address indexed agent);
    event Executed(address indexed org, address indexed agent, uint256 nonce,
                   address receiver, uint256 amount, uint256 fee, bytes32 memoHash);
    event Skipped(address indexed org, address indexed agent, uint256 nonce, uint8 reason);
}
```

**What `executeBatch` checks.** First, once for the whole batch: the caller is the provider, or the whole call reverts. Then, for each payment in order:

1. The agent is registered to `p.org`, active, under `p.registrationId`.
2. The EIP-712 signature recovers to `p.agent` (OpenZeppelin's `ECDSA.recover`, which rejects high-`s` and malformed signatures).
3. `p.nonce == nonceOf(p.agent)`.
4. `block.timestamp <= p.expiry`.
5. Advance the nonce, then `transferFrom(org, receiver, amount)` and `transferFrom(org, provider, fee)`.

Steps 1–5 run in a sub-call (`try this.executeOne(...)`, callable only by the contract itself), so a payment's nonce and transfers commit together or roll back together. A failure emits `Skipped(reason)` and leaves the nonce where it was. The agent's next payment then fails its nonce check and is skipped too, which matches the Canton rule that a dropped intent takes its agent's later intents with it. An org that spent its USDC elsewhere, or lowered its allowance, shows up as a `Skipped` transfer, not as a stuck batch.

**The signed message (EIP-712).** This replaces the v3 canonical string on Arc:

```
EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)
  name = "LiquidGate", version = "1", chainId = Arc's chain id, verifyingContract = the contract

Payment(address org,address agent,bytes32 registrationId,address receiver,address token,uint256 amount,uint256 fee,uint256 nonce,uint64 expiry,bytes32 memoHash)

domainSeparator = keccak256(abi.encode(DOMAIN_TYPEHASH, keccak256("LiquidGate"), keccak256("1"), chainId, contract))
structHash      = keccak256(abi.encode(PAYMENT_TYPEHASH, org, agent, registrationId, receiver,
                                       token, amount, fee, nonce, expiry, memoHash))
digest          = keccak256(0x19 ‖ 0x01 ‖ domainSeparator ‖ structHash)
signature       = secp256k1 over digest, RFC 6979, low-s, encoded r ‖ s ‖ v (65 bytes, v = 27 or 28)
```

The chain id and contract address in the domain do the job of Canton's `c8/signed-batch/v3` prefix: a signature made for one chain or one contract can't verify on another. Agent requests to Liquid Gate keep their `lg/request/v1|…` prefix (§3.3), so they can never verify as payments on either rail. The golden-vector rule is the same as on Canton: compare digests and verify signatures; never compare signature bytes.

### 10.4 A payment's life on Arc

1. **SDK.** The model calls `pay(receiver, amount, memo)`. The SDK looks the receiver up in its own config (rail `arc`, address), gets the current fee from `GET /v1/fees?rail=arc`, takes the next nonce it tracks (admission always returns the next expected one), builds the typed data, signs it, and sends `POST /v1/payments` under its payment id.
2. **A2 Admit.** First, outside any DB transaction: read `balanceOf(org)`, `allowance(org, contract)` and `nonceOf(agent)`. If any read fails, refuse (rule 7). Then one DB transaction: every A2 check from §3.4, the EIP-712 signature check, the budget hold, and the funds check: open holds on this rail account for this instrument + amount + fee ≤ min(balance, allowance). No reservations: there are no coins to lock.
3. **A3.1 Take a batch.** One organisation, one rail; `SKIP LOCKED` + lease; batch id = fencing token. Unchanged.
4. **A3.3 Preflight.** Per-agent nonce order using `nonceOf`; 60 s expiry margin; agent status. Optionally simulate `executeBatch` with `eth_call` to predict skips. The simulation predicts but never decides, because state can change before the transaction is mined.
5. **A3.4 Submit.** Encode `executeBatch`; estimate gas; take the relayer's next account nonce; the KMS signs, giving raw bytes and the transaction hash. **Write ahead:** a `transaction_log` row in state `signed` with batch id, relayer, account nonce, hash and raw bytes is committed *before* `eth_sendRawTransaction`. Then broadcast, and mark the row `broadcast`.
6. **A3.5 Record.** Receipt status 1: each `Executed` event marks its intent executed and posts its hold; each `Skipped` event drops its intent with the reason, voids its hold, and drops the agent's later intents. Receipt status 0: the EVM undid the whole transaction, so nothing executed; requeue with holds kept, as on Canton.
7. **A4 Reconcile.** For each `broadcast` row with no recorded outcome: look up a receipt for each of its hashes. Found: record it as in step 6. Not found and the relayer's account nonce on-chain hasn't passed ours: re-send the same bytes. Not found but the nonce has passed: one of our hashes for that nonce was mined, so keep polling until its receipt appears. As a last resort, the contract nonce decides: payments below `nonceOf(agent)` executed (confirm from `Executed` events); the rest go back to `pending`.

**Confirmations** follow `Executed`, `Skipped`, `Registered` and `Revoked` with `eth_getLogs` from the block stored in `rail_cursors`. A receipt is final, so there is no confirmation depth.

### 10.5 Arc's error contract

The same two classes as §3.1, mapped from JSON-RPC. Error strings differ between node clients, so match on codes where they exist, and pin the strings with tests recorded from Arc's own nodes.

| Situation | Client | For a submission |
|---|---|---|
| Read fails: HTTP 5xx, timeout, connection reset | Retry, then fail over to the backup RPC | (reads only) |
| HTTP 429, rate limited | Retry with backoff | (reads only) |
| JSON-RPC invalid request or params (`-32600`, `-32602`) | Never retry | Definitely rejected: a bug, nothing sent |
| `eth_estimateGas` or `eth_call` reverts | Never retry | Definitely rejected: nothing sent; preflight drops or requeues |
| `eth_sendRawTransaction` times out or returns 5xx | Re-send the same bytes | Outcome unknown until a receipt or reconcile |
| "already known" | Don't re-send | Outcome unknown: the node has it; wait for the receipt |
| "nonce too low" | Don't re-send | Outcome unknown: this account nonce was used; reconcile by hash |
| "replacement transaction underpriced" | Raise the fee and replace under the same account nonce | Outcome unknown |
| "insufficient funds for gas" (the relayer) | Never retry; alert | Definitely rejected: nothing executed; requeue; the account nonce is reused |
| Receipt, status 0 (reverted) | — | Definitely rejected: the revert undid everything; requeue |
| Receipt, status 1 | — | Executed; each payment's outcome comes from its `Executed` or `Skipped` event |
| No receipt after the wait | Re-send the same bytes, then reconcile | Outcome unknown |

### 10.6 Reading list

These links were written from memory and haven't been checked here, so verify them before relying on them.

- Arc documentation: https://docs.arc.network
- EIP-712, typed structured data signing: https://eips.ethereum.org/EIPS/eip-712
- ERC-20, the token standard (`approve`, `transferFrom`): https://eips.ethereum.org/EIPS/eip-20
- EIP-155, chain id in transactions (replay protection): https://eips.ethereum.org/EIPS/eip-155
- EIP-1559, the fee market most EVM chains use: https://eips.ethereum.org/EIPS/eip-1559
- EIP-4361, Sign-In with Ethereum: https://eips.ethereum.org/EIPS/eip-4361
- EIP-1193, the browser wallet interface: https://eips.ethereum.org/EIPS/eip-1193
- EIP-3009, `transferWithAuthorization` (the per-agent-wallet design we rejected): https://eips.ethereum.org/EIPS/eip-3009
- ERC-4337, account abstraction (the smart-account design we rejected): https://eips.ethereum.org/EIPS/eip-4337
- alloy, Rust: https://alloy.rs
- Foundry book: https://book.getfoundry.sh
- OpenZeppelin Contracts (`ECDSA`, `EIP712`, `SafeERC20`): https://docs.openzeppelin.com/contracts

---

## 11. Working with Yash

- Plain, simple English; tell the story before the detail. No filler.
- Deliver files, not walls of pasted text.
- Port from wallet-backend first; invent only where this README says something changes.
- When a decision is open, say so and propose one answer; don't stall.
