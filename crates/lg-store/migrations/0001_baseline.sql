-- Liquid Gate: the baseline schema (BUILD_README §4).
--
-- How to read this file
-- - Ids are UUIDv7, made by Postgres 18's uuidv7(): unique across cells, ordered by time.
-- - Every customer row carries organisation_id, and rows point at each other through
--   keys that include it, so no row can point into another organisation. Shared
--   reference data (rails, instruments, relayers, rail_cursors) belongs to no one.
-- - Rows tied to a ledger carry `rail`, and the keys between them include it, so an
--   intent's rail always equals its receiver's, instrument's and delegation's.
-- - Amounts are whole base units, NUMERIC(38,0). Each instrument holds its decimals.
-- - A status column lists its values in a CHECK. How it may move is written once, as
--   the arguments of its lg_status_moves trigger at the end: the state machines of §4.
-- - Append-only tables refuse UPDATE and DELETE.
-- - Ported from wallet-backend 457cac2: intents (0050, 0051, 0052), reservations
--   (0039), jobs (0029), the offset bound (0011). Everything else is new.
-- - Not here yet: key_events (later, per §4).
--
-- Once merged into `skeleton`, this file never changes: later milestones add migrations.


-- ===================================================================================
-- Shared functions
-- ===================================================================================

-- The state machines. Each status trigger passes the moves it allows: '>pending' lets
-- a row start as pending; 'pending>draining' lets pending become draining. Keeping the
-- same status is always allowed. Any other move is refused as a check violation
-- named <table>_status_move.
CREATE FUNCTION lg_status_moves() RETURNS trigger
LANGUAGE plpgsql AS $$
DECLARE
    move text;
BEGIN
    IF TG_OP = 'INSERT' THEN
        move := '>' || NEW.status;
    ELSIF NEW.status IS NOT DISTINCT FROM OLD.status THEN
        RETURN NEW;
    ELSE
        move := OLD.status || '>' || NEW.status;
    END IF;
    IF move = ANY (TG_ARGV) THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION '%: status cannot move %', TG_TABLE_NAME, move
        USING ERRCODE = 'check_violation',
              CONSTRAINT = TG_TABLE_NAME || '_status_move',
              TABLE = TG_TABLE_NAME,
              COLUMN = 'status';
END;
$$;

-- Refuses the change outright. The argument names the rule, and the error's
-- constraint is <table>_<argument>: append_only, signed_fields.
CREATE FUNCTION lg_refuse() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION '%: % refused (%)', TG_TABLE_NAME, TG_OP, TG_ARGV[0]
        USING ERRCODE = 'restrict_violation',
              CONSTRAINT = TG_TABLE_NAME || '_' || TG_ARGV[0],
              TABLE = TG_TABLE_NAME;
END;
$$;

-- Writes every move of a submission into transaction_log, in the same transaction,
-- so no move can go unrecorded.
CREATE FUNCTION lg_log_submission() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'INSERT' THEN
        INSERT INTO transaction_log (organisation_id, submission_id, from_status, to_status, detail)
        VALUES (NEW.organisation_id, NEW.id, NULL, NEW.status, NEW.detail);
    ELSIF NEW.status IS DISTINCT FROM OLD.status THEN
        INSERT INTO transaction_log (organisation_id, submission_id, from_status, to_status, detail)
        VALUES (NEW.organisation_id, NEW.id, OLD.status, NEW.status, NEW.detail);
    END IF;
    RETURN NULL;
END;
$$;


-- ===================================================================================
-- Rails and instruments (shared reference data)
-- ===================================================================================

-- The one list of rails (§2 "Rails"). Every `rail` column points here.
CREATE TABLE rails (
    rail text PRIMARY KEY CHECK (rail ~ '^[a-z]{1,16}$')
);

INSERT INTO rails (rail) VALUES ('canton'), ('arc');

-- An asset on one rail, with its decimals (§2 "Amounts"). Canton: admin party plus
-- instrument id (decision D17: the id can't contain ':' or ','). Arc: the token's
-- contract address, and no admin.
CREATE TABLE instruments (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    rail        text NOT NULL REFERENCES rails,
    symbol      text NOT NULL CHECK (symbol ~ '^[A-Za-z0-9]{1,16}$'),
    admin       text CHECK (octet_length(admin) BETWEEN 1 AND 255),
    ledger_id   text NOT NULL CHECK (octet_length(ledger_id) BETWEEN 1 AND 255),
    decimals    smallint NOT NULL CHECK (decimals BETWEEN 0 AND 18),
    CONSTRAINT instruments_admin_per_rail CHECK ((rail = 'canton') = (admin IS NOT NULL)),
    CONSTRAINT instruments_canton_decimals CHECK (rail <> 'canton' OR decimals <= 10),
    CONSTRAINT instruments_canton_id CHECK (rail <> 'canton' OR ledger_id !~ '[:,]'),
    CONSTRAINT instruments_ledger_ref UNIQUE NULLS NOT DISTINCT (rail, admin, ledger_id),
    CONSTRAINT instruments_rail_key UNIQUE (id, rail)
);


-- ===================================================================================
-- Customers and agents
-- ===================================================================================

CREATE TABLE organisations (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    name        text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 200),
    created_at  timestamptz NOT NULL DEFAULT now()
);

-- The people who act for an organisation. Onboarding (milestone 5) may extend it.
CREATE TABLE memberships (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL REFERENCES organisations,
    email           text NOT NULL CHECK (octet_length(email) BETWEEN 3 AND 320 AND email = lower(email)),
    role            text NOT NULL CHECK (role IN ('owner', 'member')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT memberships_one_per_person UNIQUE (organisation_id, email)
);

-- A credential for the organisation's software (§2 "API key"). Only an HMAC-SHA-256
-- of the key is stored, under a pepper kept outside the database; pepper_version says
-- which one.
CREATE TABLE api_keys (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL REFERENCES organisations,
    mode            text NOT NULL CHECK (mode IN ('live', 'test')),
    key_hmac        bytea NOT NULL CHECK (octet_length(key_hmac) = 32),
    pepper_version  smallint NOT NULL CHECK (pepper_version > 0),
    label           text NOT NULL CHECK (octet_length(label) BETWEEN 1 AND 200),
    created_at      timestamptz NOT NULL DEFAULT now(),
    revoked_at      timestamptz,
    CONSTRAINT api_keys_hmac UNIQUE (key_hmac)
);

-- An LLM the organisation lets pay. Its keys live on its delegations, one per rail.
-- max_expiry_seconds: admission refuses a payment that stays valid longer (§2
-- "Payment expiry").
CREATE TABLE agents (
    id                  uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id     uuid NOT NULL REFERENCES organisations,
    name                text NOT NULL CHECK (octet_length(name) BETWEEN 1 AND 200),
    status              text NOT NULL DEFAULT 'pending'
                        CHECK (status IN ('pending', 'active', 'revoked')),
    max_expiry_seconds  integer NOT NULL DEFAULT 300 CHECK (max_expiry_seconds BETWEEN 1 AND 3600),
    created_at          timestamptz NOT NULL DEFAULT now(),
    revoked_at          timestamptz,
    CONSTRAINT agents_org_key UNIQUE (organisation_id, id),
    CONSTRAINT agents_revoked_at CHECK ((status = 'revoked') = (revoked_at IS NOT NULL))
);

-- One-time values in an agent's signed non-payment requests, so a request can't be
-- replayed (§2 "Agent key"). Expired rows may be deleted.
CREATE TABLE request_nonces (
    organisation_id uuid NOT NULL,
    agent_id        uuid NOT NULL,
    nonce           text NOT NULL CHECK (octet_length(nonce) BETWEEN 1 AND 128),
    expires_at      timestamptz NOT NULL,
    created_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT request_nonces_once PRIMARY KEY (agent_id, nonce),
    FOREIGN KEY (organisation_id, agent_id) REFERENCES agents (organisation_id, id)
);

CREATE INDEX request_nonces_expiry ON request_nonces (expires_at);

-- An organisation's identity and funds on one rail (§2 "Ledger identity"). Canton: its
-- external party id. Arc: its address. A failed allocation leaves its row, and a new
-- attempt makes a new one.
CREATE TABLE rail_accounts (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL REFERENCES organisations,
    rail            text NOT NULL REFERENCES rails,
    ledger_ref      text NOT NULL CHECK (octet_length(ledger_ref) BETWEEN 1 AND 255),
    status          text NOT NULL DEFAULT 'pending'
                    CHECK (status IN ('pending', 'active', 'failed')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT rail_accounts_ledger_ref UNIQUE (rail, ledger_ref),
    CONSTRAINT rail_accounts_rail_key UNIQUE (organisation_id, rail, id)
);

CREATE UNIQUE INDEX rail_accounts_one_per_rail ON rail_accounts (organisation_id, rail)
    WHERE status <> 'failed';


-- ===================================================================================
-- Rails: Liquid Gate's own accounts and followers (shared)
-- ===================================================================================

-- Liquid Gate's Arc accounts (§10). The key stays in a KMS; only its id is here.
-- next_nonce is the account nonce the next transaction takes.
CREATE TABLE relayers (
    id          uuid PRIMARY KEY DEFAULT uuidv7(),
    address     text NOT NULL CHECK (address ~ '^0x[0-9a-f]{40}$'),
    kms_key_id  text NOT NULL CHECK (octet_length(kms_key_id) BETWEEN 1 AND 255),
    next_nonce  bigint NOT NULL DEFAULT 0 CHECK (next_nonce >= 0),
    created_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT relayers_address UNIQUE (address)
);

-- How far each follower has read a rail: a Canton offset or an Arc block.
CREATE TABLE rail_cursors (
    rail            text NOT NULL REFERENCES rails,
    follower        text NOT NULL CHECK (follower ~ '^[a-z_]{1,64}$'),
    ledger_position bigint NOT NULL CHECK (ledger_position >= 0),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (rail, follower)
);


-- ===================================================================================
-- What each agent may spend
-- ===================================================================================

-- One organisation's grant to one agent key on one rail (§2 "Authority"). On Canton,
-- C8's SignedTransferDelegation: its contract id changes with every executed payment,
-- so nothing keys on it (wallet-backend 0052). contract_ref and ledger_nonce are the
-- ledger's state as last read; the ledger stays the authority.
CREATE TABLE delegations (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    agent_id        uuid NOT NULL,
    rail            text NOT NULL REFERENCES rails,
    rail_account_id uuid NOT NULL,
    registration_id text NOT NULL CHECK (octet_length(registration_id) BETWEEN 1 AND 255),
    provider        text NOT NULL CHECK (octet_length(provider) BETWEEN 1 AND 255),
    agent_key       text NOT NULL CHECK (octet_length(agent_key) BETWEEN 1 AND 512),
    contract_ref    text CHECK (octet_length(contract_ref) BETWEEN 1 AND 512),
    ledger_nonce    bigint NOT NULL DEFAULT 0 CHECK (ledger_nonce >= 0),
    status          text NOT NULL DEFAULT 'prepared'
                    CHECK (status IN ('prepared', 'active', 'archived')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (organisation_id, agent_id) REFERENCES agents (organisation_id, id),
    FOREIGN KEY (organisation_id, rail, rail_account_id)
        REFERENCES rail_accounts (organisation_id, rail, id),
    CONSTRAINT delegations_registration UNIQUE (rail, registration_id),
    CONSTRAINT delegations_rail_key UNIQUE (organisation_id, agent_id, rail, id)
);

CREATE UNIQUE INDEX delegations_one_live_per_rail ON delegations (agent_id, rail)
    WHERE status <> 'archived';

-- The organisation's allowlist (§2 "Rail selection"): the receiver fixes the rail of
-- every payment to it. Rows are never deleted; removed_at retires one.
CREATE TABLE receivers (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL REFERENCES organisations,
    rail            text NOT NULL REFERENCES rails,
    address         text NOT NULL CHECK (octet_length(address) BETWEEN 1 AND 255),
    label           text NOT NULL CHECK (octet_length(label) BETWEEN 1 AND 200),
    created_at      timestamptz NOT NULL DEFAULT now(),
    removed_at      timestamptz,
    CONSTRAINT receivers_address UNIQUE (organisation_id, rail, address),
    CONSTRAINT receivers_rail_key UNIQUE (organisation_id, rail, id)
);

-- One budget per agent per instrument (§2 "Limits", "Budgets"): instruments are never
-- added together. Admission checks a payment under a row lock on this row.
CREATE TABLE budgets (
    id                       uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id          uuid NOT NULL,
    agent_id                 uuid NOT NULL,
    instrument_id            uuid NOT NULL REFERENCES instruments,
    per_payment_limit        numeric(38,0) NOT NULL CHECK (per_payment_limit > 0),
    daily_limit              numeric(38,0) NOT NULL CHECK (daily_limit > 0),
    max_fee                  numeric(38,0) NOT NULL CHECK (max_fee >= 0),
    duplicate_window_seconds integer NOT NULL DEFAULT 600
                             CHECK (duplicate_window_seconds BETWEEN 0 AND 86400),
    created_at               timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (organisation_id, agent_id) REFERENCES agents (organisation_id, id),
    CONSTRAINT budgets_one_per_instrument UNIQUE (agent_id, instrument_id),
    CONSTRAINT budgets_per_payment_within_daily CHECK (per_payment_limit <= daily_limit),
    CONSTRAINT budgets_agent_key UNIQUE (organisation_id, agent_id, id)
);


-- ===================================================================================
-- Payments in progress
-- ===================================================================================

-- One row per command we send to a ledger: a drain batch or an organisation-signed
-- action. Its id is the command id and the batch's fencing token. status is the
-- current state; transaction_log keeps every move. This replaces wallet-backend's
-- practice of working out the state from the newest log event.
-- Canton writes ahead by recording offset_lower_bound before it sends (§3.1); Arc by
-- recording the relayer, account nonce and hash in state `signed` (§10.4). What
-- happens to an Arc account nonce after a send that is definitely rejected is settled
-- in milestone 12.
CREATE TABLE submissions (
    id                  uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id     uuid NOT NULL REFERENCES organisations,
    rail                text NOT NULL REFERENCES rails,
    kind                text NOT NULL CHECK (kind ~ '^[a-z_]{1,64}$'),
    status              text NOT NULL,
    detail              jsonb,
    lease_owner         text CHECK (octet_length(lease_owner) BETWEEN 1 AND 128),
    lease_until         timestamptz,
    -- Canton
    prepared_hash       bytea CHECK (octet_length(prepared_hash) BETWEEN 1 AND 64),
    offset_lower_bound  bigint CHECK (offset_lower_bound >= 0),
    update_id           text CHECK (octet_length(update_id) BETWEEN 1 AND 512),
    completion_offset   bigint CHECK (completion_offset >= 0),
    -- Arc
    relayer_id          uuid REFERENCES relayers,
    account_nonce       bigint CHECK (account_nonce >= 0),
    tx_hashes           text[] NOT NULL DEFAULT '{}',
    block_number        bigint CHECK (block_number >= 0),
    created_at          timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT submissions_status_per_rail CHECK (
        (rail = 'canton' AND status IN ('prepare_allowed', 'prepare_recorded', 'preflight',
                                        'submitted', 'confirmed', 'failed'))
        OR (rail = 'arc' AND status IN ('signed', 'broadcast', 'executed', 'reverted'))),
    CONSTRAINT submissions_canton_write_ahead CHECK (
        rail <> 'canton'
        OR status NOT IN ('preflight', 'submitted', 'confirmed')
        OR offset_lower_bound IS NOT NULL),
    CONSTRAINT submissions_arc_write_ahead CHECK (
        rail <> 'arc'
        OR (relayer_id IS NOT NULL AND account_nonce IS NOT NULL AND cardinality(tx_hashes) >= 1)),
    CONSTRAINT submissions_canton_has_no_arc_fields CHECK (
        rail <> 'canton'
        OR (relayer_id IS NULL AND account_nonce IS NULL AND cardinality(tx_hashes) = 0)),
    CONSTRAINT submissions_lease CHECK ((lease_owner IS NULL) = (lease_until IS NULL)),
    CONSTRAINT submissions_arc_nonce UNIQUE (relayer_id, account_nonce),
    CONSTRAINT submissions_org_key UNIQUE (organisation_id, id),
    CONSTRAINT submissions_rail_key UNIQUE (organisation_id, rail, id)
);

CREATE INDEX submissions_in_flight ON submissions (lease_until)
    WHERE status IN ('preflight', 'submitted', 'signed', 'broadcast');

-- Every signed payment, from admission to settlement (wallet-backend 0050, 0051,
-- 0052). The signed fields that live elsewhere (sender, provider, registration id,
-- receiver address, instrument) are reached through the keys below, not copied. The
-- signed fields stored here never change (trigger intents_signed_fields).
-- A pending intent belongs to no batch; a draining or executed one names its
-- submission; a requeue (draining > pending) clears it.
CREATE TABLE intents (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    agent_id        uuid NOT NULL,
    rail            text NOT NULL REFERENCES rails,
    delegation_id   uuid NOT NULL,
    receiver_id     uuid NOT NULL,
    instrument_id   uuid NOT NULL,
    idempotency_key text NOT NULL CHECK (octet_length(idempotency_key) BETWEEN 1 AND 255),
    nonce           bigint NOT NULL CHECK (nonce >= 0),
    amount          numeric(38,0) NOT NULL CHECK (amount > 0),
    expiry_micros   bigint NOT NULL CHECK (expiry_micros > 0),
    memo            text NOT NULL CHECK (octet_length(memo) BETWEEN 1 AND 1024),
    signature       bytea NOT NULL CHECK (octet_length(signature) BETWEEN 1 AND 128),
    status          text NOT NULL DEFAULT 'pending'
                    CHECK (status IN ('pending', 'draining', 'executed', 'dropped')),
    submission_id   uuid,
    attempts        integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    drop_reason     text CHECK (drop_reason ~ '^[a-z_]{1,64}$'),
    created_at      timestamptz NOT NULL DEFAULT now(),
    settled_at      timestamptz,
    FOREIGN KEY (organisation_id, agent_id, rail, delegation_id)
        REFERENCES delegations (organisation_id, agent_id, rail, id),
    FOREIGN KEY (organisation_id, rail, receiver_id)
        REFERENCES receivers (organisation_id, rail, id),
    FOREIGN KEY (instrument_id, rail) REFERENCES instruments (id, rail),
    FOREIGN KEY (organisation_id, rail, submission_id)
        REFERENCES submissions (organisation_id, rail, id),
    CONSTRAINT intents_idempotency_key UNIQUE (agent_id, idempotency_key),
    CONSTRAINT intents_batch CHECK (
        CASE status
            WHEN 'pending' THEN submission_id IS NULL
            WHEN 'dropped' THEN true
            ELSE submission_id IS NOT NULL
        END),
    CONSTRAINT intents_drop_reason CHECK ((status = 'dropped') = (drop_reason IS NOT NULL)),
    CONSTRAINT intents_settled_at CHECK ((status IN ('executed', 'dropped')) = (settled_at IS NOT NULL)),
    CONSTRAINT intents_agent_key UNIQUE (organisation_id, agent_id, id),
    CONSTRAINT intents_rail_key UNIQUE (organisation_id, rail, id)
);

-- One live intent per delegation and nonce. Executed or dropped rows may repeat a
-- nonce: a payment re-signed after a drop reuses it (wallet-backend 0052).
CREATE UNIQUE INDEX intents_live_nonce ON intents (delegation_id, nonce)
    WHERE status IN ('pending', 'draining');

CREATE INDEX intents_pending ON intents (organisation_id, rail, created_at)
    WHERE status = 'pending';

CREATE INDEX intents_by_submission ON intents (submission_id)
    WHERE submission_id IS NOT NULL;

-- Admission's duplicate check: same agent, receiver, amount and memo, recently.
CREATE INDEX intents_recent_by_receiver ON intents (agent_id, receiver_id, created_at);

-- The fees an intent signs, in signed order (§3.3 `fees`, decision D6): at most 16,
-- at most one per instrument, each above zero, all on the intent's rail.
CREATE TABLE intent_fees (
    intent_id       uuid NOT NULL,
    organisation_id uuid NOT NULL,
    rail            text NOT NULL,
    seq             smallint NOT NULL CHECK (seq BETWEEN 0 AND 15),
    instrument_id   uuid NOT NULL,
    amount          numeric(38,0) NOT NULL CHECK (amount > 0),
    CONSTRAINT intent_fees_order PRIMARY KEY (intent_id, seq),
    CONSTRAINT intent_fees_one_per_instrument UNIQUE (intent_id, instrument_id),
    FOREIGN KEY (organisation_id, rail, intent_id) REFERENCES intents (organisation_id, rail, id),
    FOREIGN KEY (instrument_id, rail) REFERENCES instruments (id, rail)
);

-- Our lock on one Canton holding for one intent, taken at admission (wallet-backend
-- 0039). Unlike wallet-backend, a row is never deleted and never expires by the clock:
-- it follows its intent. Consumed and replaced holdings are gone from the ledger, so
-- they stay blocked for good and no cooldown is needed. A released one may be
-- reserved again.
CREATE TABLE reservations (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    intent_id       uuid NOT NULL,
    rail            text NOT NULL DEFAULT 'canton' CHECK (rail = 'canton'),
    instrument_id   uuid NOT NULL,
    holding_cid     text NOT NULL CHECK (octet_length(holding_cid) BETWEEN 1 AND 512),
    amount          numeric(38,0) NOT NULL CHECK (amount > 0),
    status          text NOT NULL DEFAULT 'reserved'
                    CHECK (status IN ('reserved', 'consumed', 'released', 'replaced')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    settled_at      timestamptz,
    FOREIGN KEY (organisation_id, rail, intent_id) REFERENCES intents (organisation_id, rail, id),
    FOREIGN KEY (instrument_id, rail) REFERENCES instruments (id, rail),
    CONSTRAINT reservations_settled_at CHECK ((status = 'reserved') = (settled_at IS NULL))
);

CREATE UNIQUE INDEX reservations_holding_once ON reservations (holding_cid)
    WHERE status <> 'released';

CREATE INDEX reservations_by_intent ON reservations (intent_id);

-- Two-phase budget entries (§2 "Budgets"). Admission holds amount + fee in the same
-- transaction as the intent; execution posts the hold; a drop voids it. A hold's state
-- is its settlement: none (open), posted or voided. The rolling 24-hour check adds up
-- this budget's holds of the last 24 hours that are not voided. Both tables are
-- append-only, and no total is stored beside them: each fact has one home.
CREATE TABLE budget_holds (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    agent_id        uuid NOT NULL,
    budget_id       uuid NOT NULL,
    intent_id       uuid NOT NULL,
    amount          numeric(38,0) NOT NULL CHECK (amount > 0),
    created_at      timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (organisation_id, agent_id, budget_id)
        REFERENCES budgets (organisation_id, agent_id, id),
    FOREIGN KEY (organisation_id, agent_id, intent_id)
        REFERENCES intents (organisation_id, agent_id, id),
    CONSTRAINT budget_holds_one_per_budget UNIQUE (intent_id, budget_id),
    CONSTRAINT budget_holds_org_key UNIQUE (organisation_id, id)
);

CREATE INDEX budget_holds_window ON budget_holds (budget_id, created_at);

CREATE TABLE budget_settlements (
    hold_id         uuid NOT NULL,
    organisation_id uuid NOT NULL,
    outcome         text NOT NULL CHECK (outcome IN ('posted', 'voided')),
    created_at      timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT budget_settlements_once PRIMARY KEY (hold_id),
    FOREIGN KEY (organisation_id, hold_id) REFERENCES budget_holds (organisation_id, id)
);

-- Every move of every submission (wallet-backend's transaction_log). Written only by
-- the submissions trigger, and append-only. from_status chains the rows, so their
-- order never depends on timestamps; created_at is the time of the write itself.
CREATE TABLE transaction_log (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    submission_id   uuid NOT NULL,
    from_status     text,
    to_status       text NOT NULL,
    detail          jsonb,
    created_at      timestamptz NOT NULL DEFAULT clock_timestamp(),
    FOREIGN KEY (organisation_id, submission_id) REFERENCES submissions (organisation_id, id)
);

CREATE INDEX transaction_log_by_submission ON transaction_log (submission_id, created_at);

-- One table for every background step, told apart by kind (wallet-backend 0029 had a
-- table per kind). A worker takes a due job with SKIP LOCKED and holds it by a lease.
-- last_error_detail is bounded like LedgerError's detail (2048 bytes).
CREATE TABLE jobs (
    id                uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id   uuid NOT NULL REFERENCES organisations,
    kind              text NOT NULL CHECK (kind ~ '^[a-z_]{1,64}$'),
    request_hash      bytea NOT NULL CHECK (octet_length(request_hash) = 32),
    payload           jsonb NOT NULL,
    status            text NOT NULL DEFAULT 'pending'
                      CHECK (status IN ('pending', 'processing', 'retrying', 'completed', 'failed')),
    attempts          integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts      integer NOT NULL DEFAULT 20 CHECK (max_attempts > 0),
    next_attempt_at   timestamptz NOT NULL DEFAULT now(),
    lease_owner       text CHECK (octet_length(lease_owner) BETWEEN 1 AND 128),
    lease_until       timestamptz,
    last_error_reason text CHECK (last_error_reason ~ '^[a-z_]{1,64}$'),
    last_error_detail text CHECK (octet_length(last_error_detail) <= 2048),
    created_at        timestamptz NOT NULL DEFAULT now(),
    completed_at      timestamptz,
    CONSTRAINT jobs_request UNIQUE (kind, request_hash),
    CONSTRAINT jobs_attempts CHECK (attempts <= max_attempts),
    CONSTRAINT jobs_lease CHECK ((lease_owner IS NULL) = (lease_until IS NULL)),
    CONSTRAINT jobs_lease_while_processing CHECK ((status = 'processing') = (lease_owner IS NOT NULL)),
    CONSTRAINT jobs_completed_at CHECK ((status IN ('completed', 'failed')) = (completed_at IS NOT NULL))
);

CREATE INDEX jobs_due ON jobs (next_attempt_at) WHERE status IN ('pending', 'retrying');


-- ===================================================================================
-- Record
-- ===================================================================================

-- The testbed record (§1): every admission decision with its reason code, after
-- wallet-backend's ghost_decisions. A refusal stores no intent (it uses no nonce).
-- Append-only; analysis reads it from the replica.
CREATE TABLE decisions (
    id              uuid PRIMARY KEY DEFAULT uuidv7(),
    organisation_id uuid NOT NULL,
    agent_id        uuid NOT NULL,
    intent_id       uuid,
    rail            text REFERENCES rails,
    outcome         text NOT NULL CHECK (outcome IN ('admitted', 'refused')),
    reason          text CHECK (reason ~ '^[a-z_]{1,64}$'),
    request         jsonb NOT NULL,
    model           text CHECK (octet_length(model) BETWEEN 1 AND 200),
    created_at      timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (organisation_id, agent_id) REFERENCES agents (organisation_id, id),
    FOREIGN KEY (organisation_id, agent_id, intent_id)
        REFERENCES intents (organisation_id, agent_id, id),
    CONSTRAINT decisions_outcome CHECK (
        (outcome = 'admitted' AND intent_id IS NOT NULL AND reason IS NULL)
        OR (outcome = 'refused' AND intent_id IS NULL AND reason IS NOT NULL))
);

CREATE INDEX decisions_by_agent ON decisions (agent_id, created_at);


-- ===================================================================================
-- The state machines (§4): each status, where it may start and where it may go
-- ===================================================================================

CREATE TRIGGER agents_status_moves
    BEFORE INSERT OR UPDATE OF status ON agents
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>pending', 'pending>active', 'pending>revoked', 'active>revoked');

CREATE TRIGGER rail_accounts_status_moves
    BEFORE INSERT OR UPDATE OF status ON rail_accounts
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>pending', 'pending>active', 'pending>failed');

CREATE TRIGGER delegations_status_moves
    BEFORE INSERT OR UPDATE OF status ON delegations
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>prepared', 'prepared>active', 'prepared>archived', 'active>archived');

-- Canton: an organisation-signed command starts at prepare_allowed; a drain batch,
-- which needs no organisation signature, starts at preflight. An unknown outcome
-- stays where it is until reconcile moves it. Arc: signed > broadcast > executed or
-- reverted.
CREATE TRIGGER submissions_status_moves
    BEFORE INSERT OR UPDATE OF status ON submissions
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>prepare_allowed', 'prepare_allowed>prepare_recorded', 'prepare_recorded>preflight',
        'prepare_allowed>failed', 'prepare_recorded>failed',
        '>preflight', 'preflight>submitted', 'preflight>confirmed', 'preflight>failed',
        'submitted>confirmed', 'submitted>failed',
        '>signed', 'signed>broadcast', 'broadcast>executed', 'broadcast>reverted');

CREATE TRIGGER intents_status_moves
    BEFORE INSERT OR UPDATE OF status ON intents
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>pending', 'pending>draining', 'pending>dropped',
        'draining>pending', 'draining>executed', 'draining>dropped');

CREATE TRIGGER reservations_status_moves
    BEFORE INSERT OR UPDATE OF status ON reservations
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>reserved', 'reserved>consumed', 'reserved>released', 'reserved>replaced');

CREATE TRIGGER jobs_status_moves
    BEFORE INSERT OR UPDATE OF status ON jobs
    FOR EACH ROW EXECUTE FUNCTION lg_status_moves(
        '>pending', 'pending>processing', 'retrying>processing',
        'processing>retrying', 'processing>completed', 'processing>failed');


-- ===================================================================================
-- History and immutability
-- ===================================================================================

CREATE TRIGGER submissions_history
    AFTER INSERT OR UPDATE OF status ON submissions
    FOR EACH ROW EXECUTE FUNCTION lg_log_submission();

CREATE TRIGGER intents_signed_fields
    BEFORE UPDATE OF organisation_id, agent_id, rail, delegation_id, receiver_id,
        instrument_id, idempotency_key, nonce, amount, expiry_micros, memo, signature
    ON intents
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('signed_fields');

CREATE TRIGGER intent_fees_append_only
    BEFORE UPDATE OR DELETE ON intent_fees
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('append_only');

CREATE TRIGGER budget_holds_append_only
    BEFORE UPDATE OR DELETE ON budget_holds
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('append_only');

CREATE TRIGGER budget_settlements_append_only
    BEFORE UPDATE OR DELETE ON budget_settlements
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('append_only');

CREATE TRIGGER transaction_log_append_only
    BEFORE UPDATE OR DELETE ON transaction_log
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('append_only');

CREATE TRIGGER decisions_append_only
    BEFORE UPDATE OR DELETE ON decisions
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('append_only');
