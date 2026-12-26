# Scenarios

Every behaviour we promise has an ID here and a test named after it (P7).
`tools/scenarios_check.py` runs in CI and fails if an `active` scenario has no test,
or a test names a scenario that isn't listed.

## Test levels

| Level | Runs against | Needs |
|---|---|---|
| L0 | Pure code: unit, property, interop | Nothing |
| L1 | A real Postgres | Docker or a local Postgres |
| L2 | FakeRail: a scripted ledger with injected faults (`tests/testkit`) | L1 |
| L3 | A mock participant over HTTP | Nothing external |
| L4 | LocalNet: a local Canton network | Docker; C8's DAR for delegations |
| L5 | DevNet | C8's participant and Keycloak |

CI runs L0–L3 on every push; L4 and L5 on demand.

## Rules

- ID: three capital letters, a dash, two digits (`AMT-03`). The letters name the area.
- Test name: the ID in lower case with `_`, then words: `amt_03_over_precise_is_refused`.
- Status: `active` (a test with that prefix must exist in the Test path), `pending` (written down, not yet testable), `tool` (enforced by the tool in the Test path).

## Catalogue

| ID | Scenario | Level | Test | Status |
|---|---|---|---|---|
| AMT-01 | A valid decimal string parses to the exact base units | L0 | crates/lg-core/src/amount.rs | active |
| AMT-02 | Malformed text is refused: sign, exponent, whitespace, leading zeros, non-ASCII digits | L0 | crates/lg-core/src/amount.rs | active |
| AMT-03 | More precision than the instrument's decimals is refused, never rounded; trailing zeros are accepted | L0 | crates/lg-core/src/amount.rs | active |
| AMT-04 | Amounts are never negative and never above 10^38 − 1 base units; at most 18 decimals | L0 | crates/lg-core/src/amount.rs | active |
| AMT-05 | Plain and Daml renderings: `10` on the wire, `10.0` in the message | L0 | crates/lg-core/src/amount.rs | active |
| AMT-06 | Rendering then parsing returns the same amount, for every amount and decimals (property) | L0 | crates/lg-core/tests/amount_properties.rs | active |
| AMT-07 | Parsing never panics, whatever the input (property) | L0 | crates/lg-core/tests/amount_properties.rs | active |
| AMT-08 | A payment amount must be above zero | L0 | crates/lg-core/src/amount.rs | active |
| FLD-01 | Ids that are empty, too long or contain a forbidden character are refused; the memo may be empty and may contain the separator, but no control characters | L0 | crates/lg-core/src/canton_v3/fields.rs | active |
| FLD-02 | The nonce fits Daml's Int; the expiry is above zero; a Canton instrument has at most 10 decimals | L0 | crates/lg-core/src/canton_v3/fields.rs | active |
| FLD-03 | Fees render as `admin:id:amount` joined by commas (empty when none); at most 16 and at most one per instrument (as the ledger requires); instrument ids can't contain `:` or `,`, so every fee list renders uniquely | L0 | crates/lg-core/src/canton_v3/fields.rs | active |
| MSG-01 | The message has the v3 field order and the Daml amount rendering | L0 | crates/lg-core/src/canton_v3/mod.rs | active |
| MSG-02 | Two different payments never produce the same message (property) | L0 | crates/lg-core/tests/message_properties.rs | active |
| MSG-03 | The message and decimal rendering match C8's Daml byte for byte (golden vectors) | L0 | crates/lg-core/tests/golden_canton_v3.rs | active |
| SIG-01 | Signing is deterministic (RFC 6979) and always low-s | L0 | crates/lg-core/src/canton_v3/mod.rs | active |
| SIG-02 | High-s signatures verify; Python's signatures verify in Rust; Rust's verify in Python (CI) | L0 | crates/lg-core/src/canton_v3/mod.rs, crates/lg-core/tests/interop_python.rs | active |
| SIG-03 | Any change to the message, or another key, fails verification | L0 | crates/lg-core/src/canton_v3/mod.rs, crates/lg-core/tests/interop_python.rs | active |
| SIG-04 | Malformed or oversized keys, signatures and secrets are refused without panicking | L0 | crates/lg-core/src/canton_v3/mod.rs | active |
| SIG-05 | Public keys encode as DER SubjectPublicKeyInfo, byte for byte as Python does | L0 | crates/lg-core/src/canton_v3/mod.rs, crates/lg-core/tests/interop_python.rs | active |
| SIG-06 | C8's Daml signatures verify, and fail on any change, exactly as on-ledger (golden vectors) | L0 | crates/lg-core/tests/golden_canton_v3.rs | active |
| SCH-01 | The `SigningScheme` trait gives the same bytes and verdict as the scheme's own functions | L0 | crates/lg-core/src/canton_v3/mod.rs | active |
| SEC-01 | The backend can't sign: `signer` is off by default, forbidden in normal dependencies (archcheck), and a signing key never prints | L0 | crates/lg-core/src/canton_v3/mod.rs, tools/archcheck/rules.toml | active |
| LER-01 | Every failed ledger call is exactly one of two outcomes, and the outcome alone says whether money may be released; its kind can be read back | L0 | crates/lg-rail/src/error.rs | active |
| LER-02 | Error details are bounded, cut on a character boundary, so a huge response can't flood logs or the database | L0 | crates/lg-rail/src/error.rs | active |
| LER-03 | "Already submitted" is an unknown outcome, never a rejection; "busy" is a rejection (nothing committed) | L0 | crates/lg-rail/src/error.rs | active |
| RTY-01 | A definite rejection is not retried, except a busy ledger, or a 409 when the call opts in (party allocation) | L0 | crates/lg-rail/src/retry.rs | active |
| RTY-02 | A write without deduplication never repeats an unknown outcome | L0 | crates/lg-rail/src/retry.rs | active |
| RTY-03 | Reads, prepares and deduplicated writes retry timeouts, lost connections and server errors up to the limit; never "unavailable" or "duplicate"; busy rejections retry for every call | L0 | crates/lg-rail/src/retry.rs | active |
| RTY-04 | Wait ceilings follow wallet-backend's `loop_backoff`, min(10 s, 0.5 s × 2^n), without overflow; bad policies are refused when built | L0 | crates/lg-rail/src/retry.rs | active |
| RTY-05 | The retry loop returns the first success or the last error, and sleeps each ceiling in between | L0 | crates/lg-rail/src/retry.rs | active |
| BAT-01 | A batch has at least one leg and at most 50 | L0 | crates/lg-rail/src/rail.rs | active |
| BAT-02 | One organisation per batch | L0 | crates/lg-rail/src/rail.rs | active |
| BAT-03 | No intent appears twice in a batch | L0 | crates/lg-rail/src/rail.rs | active |
| BAT-04 | A registration's legs carry consecutive nonces, in order | L0 | crates/lg-rail/src/rail.rs | active |
| BAT-05 | Contract refs, intent refs and batch ids are checked when built | L0 | crates/lg-rail/src/rail.rs | active |
| CNF-01 | A valid batch commits; the delegation's nonce moves by one and its contract is recreated | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-02 | A wrong nonce is definitely rejected and changes nothing | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-03 | A signature from another key is definitely rejected and changes nothing | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-04 | Resubmitting a committed batch never executes again and never reports "definitely rejected" | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-05 | A revoked delegation is gone, and a payment naming its old contract is rejected as stale | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-06 | A batch is all or nothing: one bad leg rejects it and the good legs don't execute | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-07 | Legs of one delegation chain inside a batch, in nonce order | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| CNF-08 | An expired payment is definitely rejected | L2 | tests/testkit/src/conformance.rs, tests/testkit/tests/fake_rail.rs | active |
| FAK-01 | FakeRail: an answer lost after commit still moved the money; the nonce shows it; a retry is a duplicate | L2 | tests/testkit/tests/fake_rail.rs | active |
| FAK-02 | FakeRail: an answer lost before commit moved nothing, and the batch can go again | L2 | tests/testkit/tests/fake_rail.rs | active |
| FAK-03 | FakeRail: an injected rejection moves nothing | L2 | tests/testkit/tests/fake_rail.rs | active |
| FAK-04 | FakeRail: an injected read failure fails once | L2 | tests/testkit/tests/fake_rail.rs | active |
| FAK-05 | FakeRail: the sender cannot pay itself (C8's "Sender cannot be receiver") | L2 | tests/testkit/tests/fake_rail.rs | active |
| CER-01 | Timeouts, lost connections and 5xx are unknown; Canton's `UNAVAILABLE` is unknown and never retried; Canton's `DEADLINE_EXCEEDED` is unknown whatever the HTTP status | L0 | crates/lg-canton/src/error.rs | active |
| CER-02 | Busy causes (sequencer backpressure or overload, not sequenced in time, mediator timeout, no synchronizer) are definite rejections, retried for every call | L0 | crates/lg-canton/src/error.rs | active |
| CER-03 | `CONTRACT_NOT_FOUND` is a stale contract, even on a 404; a bare 404 is not found | L0 | crates/lg-canton/src/error.rs | active |
| CER-04 | 400 and 422 are invalid requests, or ledger rules when Canton says `FAILED_PRECONDITION`; 401 and 403 are unauthorized; 409 is a conflict, retried only on opt-in; any other 4xx is unknown; a request that was never sent is an invalid request | L0 | crates/lg-canton/src/error.rs | active |
| CER-05 | "Already submitted" (`DUPLICATE_COMMAND`, `SUBMISSION_ALREADY_IN_FLIGHT`) is unknown, even on a 409 | L0 | crates/lg-canton/src/error.rs | active |
| CER-06 | When Canton says `definiteAnswer: false`, the answer is never a rejection; a definite answer never turns a 5xx into one | L0 | crates/lg-canton/src/error.rs | active |
| CER-07 | Only a 4xx can be a definite rejection, and any status and body map without panicking (property) | L0 | crates/lg-canton/src/error.rs | active |
| CER-08 | The detail names the status and Canton's code and cause, else the body's message or text; Canton's body is read only when it has a code and a cause | L0 | crates/lg-canton/src/error.rs | active |
| CLI-01 | A success returns the body as JSON, text or bytes | L0 | crates/lg-canton/src/client.rs | active |
| CLI-02 | Every attempt carries the current token; a caller's own `Authorization` header replaces it | L0 | crates/lg-canton/src/client.rs | active |
| CLI-03 | Reads retry server errors, timeouts and lost connections as the policy allows, waiting each ceiling in between | L0 | crates/lg-canton/src/client.rs | active |
| CLI-04 | 400, 403, 404, Canton's `UNAVAILABLE` and an unknown failed precondition are not retried; a 409 only on opt-in; a busy ledger is | L0 | crates/lg-canton/src/client.rs | active |
| CLI-05 | A write the participant doesn't deduplicate is never sent again after an unknown outcome | L0 | crates/lg-canton/src/client.rs | active |
| CLI-06 | A 401 fetches a fresh token and tries once more, for any call; a second 401 is a definite rejection | L0 | crates/lg-canton/src/client.rs | active |
| CLI-07 | The method, path, query, headers, body and timeout reach the transport unchanged | L0 | crates/lg-canton/src/client.rs | active |
| CLI-08 | Without a token nothing is sent | L0 | crates/lg-canton/src/client.rs | active |
| CLI-09 | A success whose JSON can't be read is an unknown outcome | L0 | crates/lg-canton/src/client.rs | active |
| TOK-01 | A token is reused until 30 s before it expires, then fetched again | L0 | crates/lg-canton/src/auth.rs | active |
| TOK-02 | When many callers need a fresh token at once, one fetches it and the others wait for it | L0 | crates/lg-canton/src/auth.rs | active |
| TOK-03 | Invalidating forgets the token, so the next call fetches a fresh one | L0 | crates/lg-canton/src/auth.rs | active |
| TOK-04 | Failing to get a token is a definite rejection: busy when the identity provider is unreachable or failing, unauthorized when it refuses; nothing is cached | L0 | crates/lg-canton/src/auth.rs | active |
| TOK-05 | The client-credentials grant posts its form fields to the token path, without an `Authorization` header, and reads the token and its lifetime | L0 | crates/lg-canton/src/auth.rs | active |
| TOK-06 | Tokens and client secrets never appear in debug output or error details | L0 | crates/lg-canton/src/auth.rs | active |
| NET-01 | A call reaches the participant with the token, query, headers and JSON body | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-02 | A server error is retried over real HTTP, then succeeds | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-03 | Canton's error bodies map end to end: a busy ledger is retried even for a write; `UNAVAILABLE` is unknown and not retried | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-04 | A participant that answers too slowly is a timeout: outcome unknown | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-05 | Nothing listening is a lost connection: outcome unknown | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-06 | A request that can't be built is never sent: a definite rejection | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-07 | A Keycloak token is fetched once, reused across calls, and refreshed after a 401 | L3 | crates/lg-canton/tests/l3_http.rs | active |
| NET-08 | The wait between attempts is random and below the ceiling | L0 | crates/lg-canton/src/http.rs | active |
| LNT-01 | The LocalNet participant answers with our token and runs Canton 3.4 (run on demand) | L4 | crates/lg-canton/tests/l4_localnet.rs | active |
| MIG-01 | The baseline migration applies to an empty Postgres 18 and creates every table | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| MIG-02 | The migrations are numbered 1, 2, 3… without gaps and each runs in a transaction; the first is the baseline | L0 | crates/lg-store/src/lib.rs | active |
| OWN-01 | No row can point at another organisation's agent, rail account, delegation, receiver, budget, intent or submission | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| RAL-01 | A rail column holds only a known rail; an intent's rail equals its receiver's, instrument's and delegation's | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| RAL-02 | One live rail account per organisation per rail; a ledger account belongs to one organisation; a failed one can be retried | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| INS-01 | An instrument has at most 18 decimals; a Canton one at most 10, an admin party and no `:` or `,` in its id; one row per ledger instrument | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| AGT-01 | One live delegation per agent per rail; a registration id is used once per rail; an intent's delegation belongs to its own agent | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| AGT-02 | An owner registers an agent with its key, its budgets and its receivers; one signature puts its delegation on the ledger and makes it active; a member can't register one | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-03 | A registration that makes no sense (its key, budgets, limits, instruments, receivers or expiry) is refused before the ledger is asked, and nothing is written | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-04 | One key has one live delegation in an organisation, and a registration is all or nothing: a receiver whose label or address is taken by another refuses the whole | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-05 | A registration left unsigned past its expiry, or refused by the ledger, can be made again with the same key | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-06 | Revoking stops an agent at once, before anyone signs; the organisation's signature then takes its delegation off the ledger; asking again gives the same request; a member may revoke | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-07 | Revoking an agent the ledger doesn't have (never signed for, or already taken off) needs no signature; with the ledger away the agent is still stopped | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-08 | A signed action whose answer was lost is finished once, by a read or by the worker: from the ledger's record, or by sending the same signed bytes again | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| AGT-09 | What the organisation registered is what admission checks and what the ledger holds: the key, the budgets, the receivers, the longest expiry | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| BUD-01 | One budget per agent per instrument; its limits are above zero and the per-payment limit is within the daily limit | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| INT-01 | One agent can't store two intents under one idempotency key | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| INT-02 | Two live intents can't share a delegation and nonce; once one is executed or dropped, the nonce can be signed again | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| INT-03 | An intent's signed fields never change once stored; its amount is above zero and its memo 1–1024 bytes | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| INT-04 | A pending intent names no batch; a draining or executed one does; a dropped one has a reason; a settled one has a time | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| FEE-01 | An intent signs at most 16 fees, at most one per instrument, each above zero and on the intent's rail; they never change | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| STM-01 | Every status starts in its first state and moves only along the state machines of BUILD_README §4; any other move is refused, by name | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| HLD-01 | A budget hold is posted or voided at most once; it uses only its own agent's budget, at most once per budget per intent | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| APP-01 | Budget holds and settlements, intent fees, the transaction log and decisions refuse updates and deletes | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| RSV-01 | A holding has at most one live reservation; a released holding can be reserved again, a consumed or replaced one never; reservations are Canton only | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| SUB-01 | Every move of a submission lands in the transaction log, chained by the status it came from | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| SUB-02 | A Canton submission can't reach preflight without its offset bound; an Arc one always has its relayer, account nonce and hash; one Arc transaction per relayer nonce | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| JOB-01 | One job per kind and request; a processing job holds a lease and no other does; attempts never pass the maximum | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| KEY-01 | An API key is stored only as a unique 32-byte HMAC; a request nonce is accepted once per agent | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| DEC-01 | An admitted decision names its intent and no reason; a refused one names a reason and no intent | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| DBE-01 | Each kind of database refusal is its own `Rule` (taken, unmatched, invalid, illegal move, immutable), and the engine can test for a named rule | L0 | crates/lg-store/src/error.rs | active |
| DBE-02 | A rolled-back transaction is safe to retry; a lost connection or a commit of unknown outcome is unavailable (fail closed); anything else is a bug | L0 | crates/lg-store/src/error.rs | active |
| DBE-03 | Every constraint the code names is defined in the migration | L0 | crates/lg-store/src/error.rs | active |
| DBE-04 | Amounts cross the database as exact whole base units in text; anything else read back is refused as a bug | L0 | crates/lg-store/src/units.rs | active |
| HLD-02 | A hold within its limits is placed, covering amount and fee; one over the per-payment limit, the maximum fee or with no budget writes nothing | L1 | crates/lg-store/tests/l1_money.rs | active |
| HLD-03 | The rolling 24-hour window counts open and posted holds, not voided ones; an intent's holds are settled once | L1 | crates/lg-store/tests/l1_money.rs | active |
| HLD-04 | Two payments racing for one budget queue on its row lock and can't both fit | L1 | crates/lg-store/tests/l1_money.rs | active |
| INT-05 | A repeated request returns the first intent; a different payment under a used idempotency key is refused; fees are stored once, in order | L1 | crates/lg-store/tests/l1_money.rs | active |
| INT-06 | Intents move into a batch, back to pending on a requeue (counting the attempt), and out to executed or dropped only from the state each step expects | L1 | crates/lg-store/tests/l1_money.rs | active |
| API-01 | The model sees exactly two tools, `pay` and `payment_status`, with closed inputs; `pay` answers pending, refused or unconfirmed, and `payment_status` any of the five statuses | L0 | tools/spec_check.py | active |
| API-02 | The tools' amount, memo and payment-id rules match lg-core's and the database's | L0 | tools/spec_check.py | active |
| API-03 | Every reason code is unique, fits the database's pattern, and its message tells the model that nothing was paid | L0 | tools/spec_check.py | active |
| API-04 | Every refusal a budget hold gives is in the reasons catalogue | L0 | crates/lg-store/src/budgets.rs | active |
| API-05 | lg-core's reason codes and statuses are exactly those in spec/, both ways | L0 | crates/lg-core/src/payment.rs | active |
| API-06 | A payment id is `pay_` and a lowercase, hyphenated UUID; anything else is refused | L0 | crates/lg-core/src/payment.rs | active |
| API-07 | `GET /v1/fees` answers the fee legs to sign; a missing rail is `invalid_request` and never reaches the engine | L0 | crates/lg-api/tests/l0_agent_routes.rs | active |
| API-08 | `POST /v1/payments` answers 200 when accepted and 422 with the reason and next nonce when refused; a malformed body, unknown field or bad payment id is 400 and never reaches the engine | L0 | crates/lg-api/tests/l0_agent_routes.rs | active |
| API-09 | `GET /v1/payments/{id}` needs the agent's signed `lg-` headers (else 401, engine never asked); not received is 404; unavailable is 503; internal errors show no internals | L0 | crates/lg-api/tests/l0_agent_routes.rs | active |
| API-10 | Every worked case in the HTTP API matches its schemas; the API's reason codes, statuses, payment-id and amount rules match the tools and the reasons list | L0 | tools/spec_check.py | active |
| API-11 | Every worked case in the HTTP API runs through the real routes, the agent's and the organisation's, and gets exactly the documented status and body | L0 | crates/lg-api/tests/l0_agent_routes.rs, crates/lg-api/tests/l0_organisation_routes.rs | active |
| REQ-01 | An agent request's message is `lg/request/v1` and six fields in order, the body as its SHA-256; a field that can't be signed is refused | L0 | crates/lg-core/src/request_v1.rs | active |
| REQ-02 | Request messages match an independent implementation byte for byte, and its signatures verify exactly when they should: never for another path, another body, another key, or a payment's message | L0 | crates/lg-core/tests/golden_request_v1.rs | active |
| API-12 | Every route in the HTTP API is built (with worked cases) or planned (naming its milestone, or the website); every reference resolves; organisation routes take the API key or a person's token, GETs and revokes are open to members and everything else to owners only; sign-up needs an invite; agent routes take neither | L0 | tools/spec_check.py | active |
| RSV-02 | A reservation locks every holding of its list or none; a taken holding rolls back only that step, and the caller's transaction carries on | L1 | crates/lg-store/tests/l1_money.rs | active |
| RSV-03 | A dropped intent's holdings can be reserved again, an executed one's never; a replacement swaps both holdings or neither; replacing a holding that isn't reserved is an error | L1 | crates/lg-store/tests/l1_money.rs | active |
| DEC-02 | A decision is recorded once per agent and payment id; a payment is found by its id: refused with its reason, admitted with its intent's state, or not at all | L1 | crates/lg-store/tests/l1_money.rs | active |
| JOB-02 | Asking for a job again finds the first one; a request hash another organisation used is an error, never its job | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| JOB-03 | Workers racing take only the due jobs of their kind, each job once; taking counts the attempt and sets the lease | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| JOB-04 | A failed attempt retries after its delay until the attempts run out, then the job fails; a job completes once; only the worker holding it (owner and attempt) can complete, retry or fail it | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| JOB-05 | A job whose lease ran out goes to a new owner, counting the attempt, or fails as `lease_expired` with no attempts left; the old holder can no longer move it; a live lease is never taken | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| JOB-06 | An error detail is cut to the schema's 2048 bytes on a character boundary, so recording a failure never fails for its length | L0 | crates/lg-store/src/jobs.rs | active |
| SUB-03 | An organisation-signed command is prepared once; it executes only with the transaction prepared, recording its offset bound as it does (the write-ahead); in flight or failed it can't be prepared again; another organisation can neither see nor move it | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| SUB-04 | A drain batch starts in preflight with its offset bound and lease; a confirmation that beats the submit response wins and the late response changes nothing; a confirmation is recorded once; a final submission holds no lease; the history follows the chain of moves | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| SUB-05 | Reconcilers racing take only submissions sent but not settled whose lease ran out, each once; only a lease's owner renews it | L1 | crates/lg-store/tests/l1_jobs_submissions.rs | active |
| HLD-05 | Random holds, posts and voids never let the rolling day pass the daily limit, and the database's window always equals a simple model of it (property) | L1 | crates/lg-store/tests/l1_invariants.rs | active |
| API-13 | Every planned route has worked examples that match its schemas and its roles: a caller outside them gets 403, and only then; every signing request in them carries its content, never a bare hash | L0 | tools/spec_check.py | active |
| ORG-01 | An admin command makes the organisation, its first owner and its first API key, shown once and never printed again; a bad input writes nothing | L1 | crates/lg-engine/tests/l1_onboarding.rs | active |
| KEY-02 | An API key is `lg_live_` or `lg_test_` and 256 bits from the operating system, shown once; only its HMAC under a pepper is stored; a wrong, revoked or differently peppered key is refused, and a second key lets keys rotate | L1 | crates/lg-engine/src/keys.rs, crates/lg-store/tests/l1_onboarding.rs, crates/lg-engine/tests/l1_onboarding.rs | active |
| AUT-01 | Organisation routes take the API key, which acts as an owner; no key or a wrong one is 401 and a malformed body 400 before any use case runs; a member reads but can't open an account or sign (403); every engine failure has its status and internals never show | L0 | crates/lg-api/tests/l0_organisation_routes.rs, crates/lg-engine/tests/l1_onboarding.rs | active |
| ACC-01 | Opening a Canton account asks the ledger for the topology of the organisation's key; nothing is offered for signing unless the party id ends with the fingerprint the ledger gives for that key | L3 | crates/lg-canton/src/authority.rs, crates/lg-canton/tests/l3_authority.rs | active |
| ACC-02 | After the signature the party is allocated; a 409 or a lost answer counts as success once the party is visible, and an outcome still unknown is finished on the next read; a definite refusal with no party is reported as nothing happened | L3 | crates/lg-canton/tests/l3_authority.rs, crates/lg-engine/tests/l1_onboarding.rs | active |
| ACC-03 | Once the account is active, the organisation asks for a deposits signing request (the transfer preapproval, provider C8), which it signs once; asking again makes one only if none is waiting and deposits aren't yet accepted | L2 | crates/lg-engine/tests/l2_agents.rs | active |
| SGN-01 | A signing request carries everything to be signed (the topology, or the prepared transaction and its hashing scheme) and the ledger's hash for it; another organisation can neither see nor sign it | L1 | crates/lg-engine/tests/l1_onboarding.rs | active |
| SGN-02 | A signature is checked with the account's key over the stored hash before anything is sent; one that doesn't verify is 400 and nothing is sent | L1 | crates/lg-engine/tests/l1_onboarding.rs | active |
| SGN-03 | A verified signature sends only the stored topology, written ahead (offset bound and signature first, every move logged); a second signature is 409; an expired request can't be signed, and opening again replaces it | L1 | crates/lg-engine/tests/l1_onboarding.rs | active |
| SGN-04 | A ledger refusal marks the request and the account failed, with what the ledger said; nothing happened, and a new account can be opened | L2 | crates/lg-engine/tests/l1_onboarding.rs | active |
| SGN-05 | The organisation's tool recomputes the hash from a request's content and refuses to sign when it differs, when the content doesn't do what the purpose says, or when it acts for another party | L0 | sdk/python/tests/test_org_sign.py | active |
| LNT-02 | On LocalNet, with the real programs: an organisation opens its account, accepts deposits and registers its agent, signing with its own key; the agent pays a vendor and the ledger shows the money, once, even when the worker dies on the way; a revoked agent pays no more (run on demand) | L4 | tests/localnet/test_complete_run.py | active |
| LNT-03 | On LocalNet, a payment that carries a fee settles: the vendor gets the amount, the provider the fee, in one transaction (run on demand) | L4 | tests/localnet/test_complete_run.py | active |
| OKY-01 | An organisation's key is 32 bytes of Ed25519, sent to Canton as a DER SubjectPublicKeyInfo; a signature verifies only over the exact hash with that key, strictly | L0 | crates/lg-core/src/org_key.rs | active |
| SGN-06 | What a signing request asks never changes and is never deleted; its signature is written once; unsigned past its expiry, it is expired | L1 | crates/lg-store/tests/l1_onboarding.rs | active |
| SGN-07 | Registering an agent, revoking one and accepting deposits are prepared by the participant as the organisation alone, under the command id we can ask about later, and executed as exactly the bytes that were signed; an agent the ledger doesn't have can't be revoked there | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| RUN-01 | The API's settings come from the environment; a missing or malformed one stops start-up by its name, never its value; the admin commands need no ledger | L0 | crates/lg-runtime/src/config.rs | active |
| ADM-01 | Nothing is recorded before a payment is authenticated: a registration id unknown on its rail, or a signature that doesn't verify with the delegation's key, is unauthenticated; an unknown rail or a field lg-core can't read is `invalid_request`; an instrument we don't list is `no_budget` | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-02 | Each authenticated payment id gets one decision, and the first stands: the same payment again gets the first answer, as the payment stands now; a different payment under a used id is `invalid_request` and changes nothing | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-03 | A refusal writes only its decision (no intent, hold or reservation), uses no nonce, and answers the next nonce | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-04 | The first failing check gives the reason, in a fixed order: signed sender and provider, agent, rail account, receiver, budget, expiry, queue, nonce, fee, duplicate, limits, funds | L0 | crates/lg-engine/src/admission | active |
| ADM-05 | A signed sender or provider that isn't the delegation's is `invalid_request` | L0 | crates/lg-engine/src/admission | active |
| ADM-06 | A pending agent, or a delegation not yet on the ledger, is `agent_not_active`; a revoked agent or an archived delegation is `agent_revoked`; a rail account that isn't active is `rail_not_funded` | L0 | crates/lg-engine/src/admission | active |
| ADM-07 | A receiver not on the organisation's allowlist for the payment's rail, or removed from it, is `receiver_not_allowed` | L0 | crates/lg-engine/src/admission | active |
| ADM-08 | An instrument the agent has no budget for is `no_budget`: the ledger doesn't check instruments, so admission does | L0 | crates/lg-engine/src/admission | active |
| ADM-09 | By the database's clock, a payment with less than 60 s left is `expired`, and one valid for longer than the agent's maximum plus 30 s is `expiry_too_long` | L0 | crates/lg-engine/src/admission | active |
| ADM-10 | An agent with 20 payments pending or draining on a rail is `too_many_pending` | L0 | crates/lg-engine/src/admission | active |
| ADM-11 | The nonce must be one past the highest pending or draining nonce, and never below the stored ledger nonce; any other is `wrong_nonce` | L0 | crates/lg-engine/src/admission | active |
| ADM-12 | The fees must be the quote's instruments, each at least the quoted amount; anything else is `fee_changed` | L0 | crates/lg-engine/src/admission | active |
| ADM-13 | The same receiver, amount and memo from the same agent within the budget's window is `possible_duplicate`; a dropped payment or a refusal doesn't count; a window of 0 turns it off | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-14 | Amount and fee are held on the payment instrument's budget, and a fee in another instrument on that instrument's budget; one limit failing refuses the whole payment and leaves no hold | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-15 | One agent's payments on a rail are admitted one at a time: two racing for one nonce, or for the last of a budget, can't both be admitted, and payments in two instruments don't deadlock | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-16 | An admitted payment is pending, holds its budget and answers the next nonce; the key scenario's budget holds end to end: 50 per payment, 500 per rolling day, three receivers, a revoked agent refused | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-17 | The organisation's holdings are read through the rail before the transaction; admission reserves enough unreserved ones, largest first, for amount and fees, or refuses `insufficient_funds`; a holding taken meanwhile is skipped | L2 | crates/lg-engine/tests/l1_admission.rs | active |
| ADM-18 | A holdings read that fails admits nothing and records nothing: unavailable, to retry under the same payment id (fail closed) | L2 | crates/lg-engine/tests/l1_admission.rs | active |
| DRN-01 | An admitted payment is sent and settles: the money moves once, the budget hold is posted, the holdings are consumed, and the next payment signs the next nonce | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| DRN-02 | A batch holds one organisation's payments, each agent's in nonce order | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| DRN-03 | A payment the ledger refuses is found by sending smaller batches, and dropped with its agent's later ones; the others settle; a dropped payment gives back its budget and its holdings | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| DRN-04 | Before anything is sent, payments that can't execute any more are dropped with their reason: expiring too soon, behind an earlier one that failed, a revoked agent, a delegation gone from the ledger | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| DRN-05 | A reserved holding the organisation has spent elsewhere is replaced, or the payment dropped as `insufficient_funds` | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| DRN-06 | A ledger that is busy or away costs a payment nothing: it waits; one refused again and again, alone, for no known reason is dropped as `too_many_attempts` | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| RCN-01 | A payment whose answer was lost is settled from the ledger's record of its command, and nothing more of its agent is sent until then | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| RCN-02 | A worker that dies at any point leaves no payment paid twice or in doubt: the next one settles its batch once its lease has run out | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| RCN-03 | When the ledger has no record of a command that can't still arrive, the delegation's nonce decides: passed, it executed; not passed, it goes back to wait; a ledger that can't be asked settles nothing | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| RCN-04 | Two workers at once send each payment once | L2 | crates/lg-engine/tests/l2_payments.rs | active |
| RGY-01 | A transfer the registry can't make directly (the receiver has no preapproval) is refused, never sent as an offer; an answer missing any part is refused | L0 | crates/lg-canton/src/registry.rs | active |
| RGY-02 | An organisation's delegations and holdings are read as its own party: only its own, for our provider; locked holdings and other instruments don't count | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| RGY-03 | A batch is one command, by the provider alone: each leg exactly as its agent signed it, the reason equal to the memo, legs of one delegation naming all they spend together; the registry is asked once per receiver and never sees our token | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| RGY-04 | Nothing is submitted when the receiver has no preapproval, the registry is away (busy: later) or the setup command wasn't run | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| RGY-05 | A submission is sent once; an answer lost or unreadable is an unknown outcome, never a rejection | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| RGY-06 | What became of a command is read from the ledger's completions since the recorded offset; a repeat refused as a duplicate never hides the one that ran | L3 | crates/lg-canton/tests/l3_rail.rs | active |
| WRK-01 | A chore runs again at once while there is work, waits when there is none, and backs off when there is trouble, up to a limit | L0 | crates/lg-worker/src/lib.rs | active |
| WRK-02 | Stopping the worker lets the pass in hand finish, for 10 s at most; a chore that dies ends the worker, so it is started again whole | L0 | crates/lg-worker/src/lib.rs | active |
| FEE-02 | The fee quote for a rail is the configured legs, none when no fee is set, and admission checks payments against the same quote | L1 | tests/scenarios/tests/l1_serve.rs | active |
| STS-01 | `payment_status` needs the agent's `lg/request/v1` signature with its delegation's key, a timestamp within 5 minutes of the database's clock and a nonce never used before; anything else is unauthenticated and spends no nonce; a revoked agent may still ask | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| STS-02 | An agent sees only its own payments: refused with the reason; pending while pending or draining; settled once executed; failed with the drop reason; `not_received` if never seen or another agent's | L1 | crates/lg-engine/tests/l1_admission.rs | active |
| RUN-02 | `liquid-gate-api serve` answers the agent's routes, backed by admission, beside the organisation's and `/healthz`, over one database (`lg_api::app` with the real engines) | L1 | tests/scenarios/tests/l1_serve.rs | active |
| RUN-03 | The complete run through the HTTP API with the worker beside it: an organisation opens its account, registers its agent, and the agent's payments settle, each once, even when the ledger's answers are lost | L2 | tests/scenarios/tests/l2_complete_run.rs | active |
| SDK-01 | The SDK's messages and signatures match the golden vectors, read from `tests/golden/`: Canton v3 messages byte for byte, decimals like Daml's `show`, `lg/request/v1`; signatures verify exactly when they should | L0 | sdk/python/tests/test_golden.py | active |
| SDK-02 | The SDK signs deterministically (RFC 6979) and low-s, the same bytes as `lg-core`'s signer, verifies high-s, never prints the secret, and writes the public key as DER SubjectPublicKeyInfo | L0 | sdk/python/tests/test_signing.py | active |
| SDK-03 | The SDK refuses the fields and amounts `lg-core` refuses: ids, memo, fees (16, one per instrument), nonce, expiry; amounts strict, never rounded | L0 | sdk/python/tests/test_fields.py | active |
| SDK-04 | The tools and reasons the SDK ships are byte-identical to `spec/` | L0 | sdk/python/tests/test_spec.py | active |
| SDK-05 | The model's tools list receivers by label with their currency, carry no rail, address, party or registration id, and come in the OpenAI/Ollama and Anthropic formats; a call runs from JSON text or an object | L0 | sdk/python/tests/test_tools.py | active |
| SDK-06 | `pay()` makes the payment id first, fetches the fee, signs and submits; the next payment signs the nonce Liquid Gate gave back; the model sees no rail, fee, nonce, key or address | L3 | sdk/python/tests/test_agent.py | active |
| SDK-07 | A lost answer, a 500 or a 503 is retried with the same bytes under the same id, three tries in all, then the model is told `unconfirmed`; a 400 or 401 is not retried | L3 | sdk/python/tests/test_agent.py | active |
| SDK-08 | `wrong_nonce`, `fee_changed` and `expired` (`sdk_retries`) are re-signed under a new id, at most twice; other refusals reach the model with their message; the next nonce survives a restart through the state file | L3 | sdk/python/tests/test_agent.py | active |
| SDK-09 | `payment_status` signs every request afresh, maps every answer (pending, settled, failed; refused as 422; `not_received` as 404) and shows a receiver only by its label | L3 | sdk/python/tests/test_agent.py | active |
| SDK-10 | `liquidgate agent init` makes a key readable only by its owner, prints the public key as Liquid Gate registers it and never the secret, and never overwrites a key | L0 | sdk/python/tests/test_cli.py | active |
| SDK-11 | The model's mistakes (an unknown receiver, a malformed or over-precise amount, a bad memo) are refused locally with their reason, and nothing is sent | L3 | sdk/python/tests/test_agent.py | active |
