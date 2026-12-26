-- Milestones 7 and 9: registering agents, accepting deposits, and sending payments
-- (ADR 0010).

-- Whether deposits arrive without a signature each: on Canton, a transfer preapproval
-- for the party, as last seen on the ledger.
ALTER TABLE rail_accounts
    ADD COLUMN accepts_deposits boolean NOT NULL DEFAULT false;

-- A budget names its instrument by symbol, so a symbol means one instrument on a rail.
ALTER TABLE instruments
    ADD CONSTRAINT instruments_symbol UNIQUE (rail, symbol);

-- The model names a receiver by its label, so a label means one address on a rail.
CREATE UNIQUE INDEX receivers_label ON receivers (organisation_id, rail, label)
    WHERE removed_at IS NULL;

-- One agent, one key: registering a key that already has a live delegation in this
-- organisation is refused, so a repeated request can't make a second agent.
CREATE UNIQUE INDEX delegations_live_key ON delegations (organisation_id, rail, agent_key)
    WHERE status <> 'archived';

CREATE INDEX signing_requests_by_agent ON signing_requests (agent_id, created_at)
    WHERE agent_id IS NOT NULL;
