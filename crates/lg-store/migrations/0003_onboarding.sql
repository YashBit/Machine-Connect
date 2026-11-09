-- Milestone 6: opening an organisation's account, and the signing requests behind every
-- signature an organisation gives (ADR 0006, ADR 0007).

-- The organisation's Ed25519 public key, which controls its account. Liquid Gate checks
-- every signature the organisation gives against it before anything is sent (D69). Set
-- for every Canton account opened from milestone 6 on. The private half never reaches
-- Liquid Gate (rule 5).
ALTER TABLE rail_accounts
    ADD COLUMN public_key bytea CHECK (octet_length(public_key) = 32);

-- Something only the organisation can sign (D68). One row per submission: the
-- submission's id is the request's id and the ledger command's, and the submission's
-- status says where the request stands. What was asked to be signed never changes and is
-- never deleted; the signature is written once.
CREATE TABLE signing_requests (
    id                      uuid PRIMARY KEY,
    organisation_id         uuid NOT NULL,
    rail                    text NOT NULL,
    rail_account_id         uuid NOT NULL,
    agent_id                uuid,
    purpose                 text NOT NULL CHECK (purpose IN ('open_account', 'accept_deposits',
                                                             'register_agent', 'revoke_agent')),
    party_id                text NOT NULL CHECK (octet_length(party_id) BETWEEN 1 AND 255),
    summary                 text NOT NULL CHECK (octet_length(summary) BETWEEN 1 AND 500),
    hash                    bytea NOT NULL CHECK (octet_length(hash) BETWEEN 32 AND 64),
    content                 text[] NOT NULL CHECK (cardinality(content) BETWEEN 1 AND 64),
    hashing_scheme_version  text CHECK (octet_length(hashing_scheme_version) BETWEEN 1 AND 64),
    expires_at              timestamptz NOT NULL,
    signature               bytea CHECK (octet_length(signature) = 64),
    created_at              timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT signing_requests_submission FOREIGN KEY (organisation_id, id)
        REFERENCES submissions (organisation_id, id),
    CONSTRAINT signing_requests_account FOREIGN KEY (organisation_id, rail, rail_account_id)
        REFERENCES rail_accounts (organisation_id, rail, id),
    CONSTRAINT signing_requests_agent FOREIGN KEY (organisation_id, agent_id)
        REFERENCES agents (organisation_id, id),
    -- Opening an account signs a topology; everything else signs a prepared transaction,
    -- which comes with its hashing scheme.
    CONSTRAINT signing_requests_content CHECK (
        (purpose = 'open_account') = (hashing_scheme_version IS NULL)),
    CONSTRAINT signing_requests_agent_purpose CHECK (
        (agent_id IS NOT NULL) = (purpose IN ('register_agent', 'revoke_agent')))
);

CREATE INDEX signing_requests_by_account ON signing_requests (rail_account_id, created_at);

CREATE TRIGGER signing_requests_content_fixed
    BEFORE DELETE OR UPDATE OF id, organisation_id, rail, rail_account_id, agent_id, purpose,
                               party_id, summary, hash, content, hashing_scheme_version,
                               expires_at
    ON signing_requests
    FOR EACH ROW EXECUTE FUNCTION lg_refuse('content_fixed');

CREATE TRIGGER signing_requests_signature_once
    BEFORE UPDATE OF signature ON signing_requests
    FOR EACH ROW WHEN (OLD.signature IS NOT NULL)
    EXECUTE FUNCTION lg_refuse('signature_once');
