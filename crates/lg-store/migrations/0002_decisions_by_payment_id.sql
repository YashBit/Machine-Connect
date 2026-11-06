-- Refused payments are findable by their payment id (decision D48).
--
-- The SDK makes each payment's id before calling Liquid Gate, and the id is also the
-- payment's idempotency key. An admitted payment is an intent, found by that key; a
-- refused one writes only a decision. So every decision now carries the key, and a
-- repeated request finds the first decision instead of recording a second.
--
-- A payment id belongs to one signed payment: when the SDK must re-sign (a changed fee,
-- a nonce out of order, an expired signature), it makes a new id.

ALTER TABLE decisions
    ADD COLUMN idempotency_key text NOT NULL
        CHECK (octet_length(idempotency_key) BETWEEN 1 AND 255);

CREATE UNIQUE INDEX decisions_idempotency_key ON decisions (agent_id, idempotency_key);
