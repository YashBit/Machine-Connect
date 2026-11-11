//! The admission checks that need nothing but what admission has read: steps 3–12 of
//! ADR 0008's order (D88), as one pure function (D96).
//!
//! Admission reads a [`Snapshot`] inside its transaction, under the delegation's row
//! lock (D89), and calls [`decide`]. Two steps come before it: the signature (D86) and
//! repeats (D87). Two come after it, each under its own row lock in `lg-store`: the
//! budget holds, which check the per-payment limit, the maximum fee and the rolling day
//! (HLD-02..05), and the holdings (milestone 9, D84). The first check that fails gives
//! the reason, so the order below is part of the rules (ADM-04).
//!
//! Times are microseconds since the epoch, by the database's clock (rule 8).

use lg_core::{Amount, Reason};
use lg_store::ids::InstrumentId;

/// At most this many payments pending or draining per delegation (D91, after
/// wallet-backend's `max_live_per_sender`). A drain takes an agent's chain whole, so this
/// keeps one chain inside a batch.
pub const MAX_LIVE_PER_DELEGATION: u32 = 20;

/// A payment needs at least this long left when it is admitted: the drain's preflight
/// margin (D92, BUILD_README §3.4 A3.3).
pub const MIN_TIME_LEFT_MICROS: i64 = 60_000_000;

/// Slack for an agent's clock running ahead of the database's (D92).
pub const CLOCK_SKEW_MICROS: i64 = 30_000_000;

/// An agent's status (`agents.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStatus {
    /// Registered, its delegation not yet on the ledger.
    Pending,
    /// May pay.
    Active,
    /// Stopped by the organisation.
    Revoked,
}

/// A delegation's status (`delegations.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelegationStatus {
    /// Prepared, not yet on the ledger.
    Prepared,
    /// On the ledger.
    Active,
    /// Archived on the ledger: revoked.
    Archived,
}

/// A rail account's status (`rail_accounts.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStatus {
    /// Being opened.
    Pending,
    /// Open.
    Active,
    /// Opening failed.
    Failed,
}

/// One fee leg in base units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    /// The fee's instrument.
    pub instrument: InstrumentId,
    /// The fee, in that instrument's base units.
    pub amount: Amount,
}

/// What the agent signed, as far as these checks need it. Its signature has already
/// been verified over these fields (D86).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// The party the payment says it pays from.
    pub sender: String,
    /// The provider the payment names.
    pub provider: String,
    /// The delegation nonce it signs.
    pub nonce: u64,
    /// When it stops being valid.
    pub expiry_micros: i64,
    /// The fee legs it signs, at most one per instrument (`lg-core` checks that).
    pub fees: Vec<Fee>,
}

/// What admission read about the agent, its delegation and the payment, in its
/// transaction and under the delegation's lock (D89).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// Now, by the database's clock.
    pub now_micros: i64,
    /// The agent's status.
    pub agent: AgentStatus,
    /// The longest an agent's payment may stay valid (`agents.max_expiry_seconds`).
    pub max_expiry_seconds: u32,
    /// The delegation's status.
    pub delegation: DelegationStatus,
    /// The party the delegation pays from: its rail account's ledger id.
    pub sender: String,
    /// The delegation's provider.
    pub provider: String,
    /// The status of the rail account the delegation pays from.
    pub account: AccountStatus,
    /// The delegation's nonce on the ledger, as last read (`delegations.ledger_nonce`).
    pub ledger_nonce: u64,
    /// The highest nonce among the delegation's pending and draining payments.
    pub highest_live_nonce: Option<u64>,
    /// How many of the delegation's payments are pending or draining.
    pub live_count: u32,
    /// The receiver is on the organisation's allowlist for this rail, and not removed.
    pub receiver_allowed: bool,
    /// The agent has a budget for the payment's instrument.
    pub has_budget: bool,
    /// The current fee quote for the rail (D93).
    pub quote: Vec<Fee>,
    /// An intent of this agent with the same receiver, amount and memo, not dropped, is
    /// inside the budget's duplicate window (D95).
    pub duplicate: bool,
}

/// What the checks decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every check passed; the budget holds come next. `next_nonce` is the nonce the
    /// agent's following payment must sign.
    Pass {
        /// One past this payment's nonce.
        next_nonce: u64,
    },
    /// Refused: nothing is written but the decision, and no nonce is used.
    Refuse {
        /// Why.
        reason: Reason,
        /// The nonce the agent's next payment must sign: the one this payment should
        /// have signed.
        next_nonce: u64,
    },
}

/// The nonce the delegation's next payment must sign (D90, after wallet-backend's
/// `next_free_nonce`): one past the highest pending or draining nonce, and never below
/// the ledger's. Not "ledger nonce + count": a draining payment that already executed is
/// still live until it is reconciled, and would be counted twice.
pub fn next_nonce(ledger_nonce: u64, highest_live_nonce: Option<u64>) -> u64 {
    match highest_live_nonce {
        Some(highest) => ledger_nonce.max(highest.saturating_add(1)),
        None => ledger_nonce,
    }
}

/// Runs steps 3–12 of D88 in order. The first that fails gives the reason.
pub fn decide(signed: &Signed, snapshot: &Snapshot) -> Verdict {
    let expected = next_nonce(snapshot.ledger_nonce, snapshot.highest_live_nonce);
    match first_failure(signed, snapshot, expected) {
        Some(reason) => Verdict::Refuse {
            reason,
            next_nonce: expected,
        },
        None => Verdict::Pass {
            next_nonce: expected.saturating_add(1),
        },
    }
}

fn first_failure(signed: &Signed, snapshot: &Snapshot, expected: u64) -> Option<Reason> {
    // 3. The agent signed for its delegation's own sender and provider.
    if signed.sender != snapshot.sender || signed.provider != snapshot.provider {
        return Some(Reason::InvalidRequest);
    }
    // 4. Stopping wins over starting: revoked is checked before not yet active.
    if snapshot.agent == AgentStatus::Revoked || snapshot.delegation == DelegationStatus::Archived {
        return Some(Reason::AgentRevoked);
    }
    if snapshot.agent != AgentStatus::Active || snapshot.delegation != DelegationStatus::Active {
        return Some(Reason::AgentNotActive);
    }
    // 5. The account it pays from is open.
    if snapshot.account != AccountStatus::Active {
        return Some(Reason::RailNotFunded);
    }
    // 6. The receiver is approved.
    if !snapshot.receiver_allowed {
        return Some(Reason::ReceiverNotAllowed);
    }
    // 7. The instrument has a budget: the ledger doesn't check instruments (D94).
    if !snapshot.has_budget {
        return Some(Reason::NoBudget);
    }
    // 8. Enough time left, and not too much.
    if let Some(reason) = expiry_failure(
        signed.expiry_micros,
        snapshot.now_micros,
        snapshot.max_expiry_seconds,
    ) {
        return Some(reason);
    }
    // 9. Room in the agent's queue.
    if snapshot.live_count >= MAX_LIVE_PER_DELEGATION {
        return Some(Reason::TooManyPending);
    }
    // 10. The next nonce in the chain.
    if signed.nonce != expected {
        return Some(Reason::WrongNonce);
    }
    // 11. The fees the quote asks for.
    if !fees_match(&signed.fees, &snapshot.quote) {
        return Some(Reason::FeeChanged);
    }
    // 12. Not the same payment again.
    if snapshot.duplicate {
        return Some(Reason::PossibleDuplicate);
    }
    None
}

/// D92: at least [`MIN_TIME_LEFT_MICROS`] left, and at most the agent's maximum plus
/// [`CLOCK_SKEW_MICROS`]. Computed in `i128`, so no expiry can overflow.
fn expiry_failure(expiry_micros: i64, now_micros: i64, max_expiry_seconds: u32) -> Option<Reason> {
    let left = i128::from(expiry_micros) - i128::from(now_micros);
    if left < i128::from(MIN_TIME_LEFT_MICROS) {
        return Some(Reason::Expired);
    }
    let longest = i128::from(max_expiry_seconds) * 1_000_000 + i128::from(CLOCK_SKEW_MICROS);
    if left > longest {
        return Some(Reason::ExpiryTooLong);
    }
    None
}

/// D93: the signed legs are exactly the quote's instruments, each at least the quoted
/// amount, so a fee that fell after the SDK asked still passes. Order doesn't matter.
/// Whether a fee is above the budget's maximum is the budget hold's check.
fn fees_match(signed: &[Fee], quote: &[Fee]) -> bool {
    let quoted = |fee: &Fee| quote.iter().find(|leg| leg.instrument == fee.instrument);
    signed.len() == quote.len()
        && quote
            .iter()
            .all(|leg| signed.iter().any(|fee| fee.instrument == leg.instrument))
        && signed
            .iter()
            .all(|fee| quoted(fee).is_some_and(|leg| fee.amount >= leg.amount))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use sqlx::types::Uuid;

    use super::*;

    const NOW: i64 = 1_900_000_000_000_000;
    const FIVE_MINUTES: i64 = 300_000_000;

    fn instrument(n: u128) -> InstrumentId {
        InstrumentId(Uuid::from_u128(n))
    }

    fn fee(n: u128, units: i128) -> Fee {
        Fee {
            instrument: instrument(n),
            amount: Amount::from_units(units).unwrap(),
        }
    }

    /// A payment that passes every check: nonce 7 after a ledger nonce of 5 and a live
    /// payment at 6, five minutes to run, one fee leg of 10 units.
    fn passing() -> (Signed, Snapshot) {
        let signed = Signed {
            sender: "org::1220aa".to_owned(),
            provider: "c8-validator::1220c8".to_owned(),
            nonce: 7,
            expiry_micros: NOW + FIVE_MINUTES,
            fees: vec![fee(1, 10)],
        };
        let snapshot = Snapshot {
            now_micros: NOW,
            agent: AgentStatus::Active,
            max_expiry_seconds: 300,
            delegation: DelegationStatus::Active,
            sender: "org::1220aa".to_owned(),
            provider: "c8-validator::1220c8".to_owned(),
            account: AccountStatus::Active,
            ledger_nonce: 5,
            highest_live_nonce: Some(6),
            live_count: 2,
            receiver_allowed: true,
            has_budget: true,
            quote: vec![fee(1, 10)],
            duplicate: false,
        };
        (signed, snapshot)
    }

    fn reason(signed: &Signed, snapshot: &Snapshot) -> Option<Reason> {
        match decide(signed, snapshot) {
            Verdict::Refuse { reason, .. } => Some(reason),
            Verdict::Pass { .. } => None,
        }
    }

    #[test]
    fn adm_04_the_first_failing_check_gives_the_reason_in_a_fixed_order() {
        let (mut signed, mut snapshot) = passing();
        assert_eq!(decide(&signed, &snapshot), Verdict::Pass { next_nonce: 8 });

        // Break every check at once, then mend them one at a time: each answer names the
        // first check still broken.
        signed.provider = "someone-else::1220ff".to_owned();
        snapshot.agent = AgentStatus::Revoked;
        snapshot.account = AccountStatus::Pending;
        snapshot.receiver_allowed = false;
        snapshot.has_budget = false;
        signed.expiry_micros = NOW;
        snapshot.live_count = MAX_LIVE_PER_DELEGATION;
        signed.nonce = 99;
        signed.fees.clear();
        snapshot.duplicate = true;

        assert_eq!(reason(&signed, &snapshot), Some(Reason::InvalidRequest));
        signed.provider = snapshot.provider.clone();
        assert_eq!(reason(&signed, &snapshot), Some(Reason::AgentRevoked));
        snapshot.agent = AgentStatus::Active;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::RailNotFunded));
        snapshot.account = AccountStatus::Active;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::ReceiverNotAllowed));
        snapshot.receiver_allowed = true;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::NoBudget));
        snapshot.has_budget = true;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::Expired));
        signed.expiry_micros = NOW + FIVE_MINUTES;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::TooManyPending));
        snapshot.live_count = 2;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::WrongNonce));
        signed.nonce = 7;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::FeeChanged));
        signed.fees = snapshot.quote.clone();
        assert_eq!(reason(&signed, &snapshot), Some(Reason::PossibleDuplicate));
        snapshot.duplicate = false;
        assert_eq!(decide(&signed, &snapshot), Verdict::Pass { next_nonce: 8 });
    }

    #[test]
    fn adm_05_a_sender_or_provider_other_than_the_delegations_is_invalid() {
        let (signed, snapshot) = passing();
        let mut other_sender = signed.clone();
        other_sender.sender = "other::1220dd".to_owned();
        let mut other_provider = signed.clone();
        other_provider.provider = "other::1220dd".to_owned();
        for wrong in [other_sender, other_provider] {
            assert_eq!(reason(&wrong, &snapshot), Some(Reason::InvalidRequest));
        }
        assert_eq!(reason(&signed, &snapshot), None);
    }

    #[test]
    fn adm_06_agent_delegation_and_account_must_all_be_active_and_stopping_wins() {
        let (signed, mut snapshot) = passing();
        let cases = [
            (
                AgentStatus::Active,
                DelegationStatus::Active,
                AccountStatus::Active,
                None,
            ),
            (
                AgentStatus::Pending,
                DelegationStatus::Prepared,
                AccountStatus::Active,
                Some(Reason::AgentNotActive),
            ),
            (
                AgentStatus::Pending,
                DelegationStatus::Active,
                AccountStatus::Active,
                Some(Reason::AgentNotActive),
            ),
            (
                AgentStatus::Active,
                DelegationStatus::Prepared,
                AccountStatus::Active,
                Some(Reason::AgentNotActive),
            ),
            (
                AgentStatus::Revoked,
                DelegationStatus::Active,
                AccountStatus::Active,
                Some(Reason::AgentRevoked),
            ),
            (
                AgentStatus::Active,
                DelegationStatus::Archived,
                AccountStatus::Active,
                Some(Reason::AgentRevoked),
            ),
            (
                AgentStatus::Pending,
                DelegationStatus::Archived,
                AccountStatus::Active,
                Some(Reason::AgentRevoked),
            ),
            (
                AgentStatus::Revoked,
                DelegationStatus::Prepared,
                AccountStatus::Active,
                Some(Reason::AgentRevoked),
            ),
            (
                AgentStatus::Active,
                DelegationStatus::Active,
                AccountStatus::Pending,
                Some(Reason::RailNotFunded),
            ),
            (
                AgentStatus::Active,
                DelegationStatus::Active,
                AccountStatus::Failed,
                Some(Reason::RailNotFunded),
            ),
        ];
        for (agent, delegation, account, expected) in cases {
            snapshot.agent = agent;
            snapshot.delegation = delegation;
            snapshot.account = account;
            assert_eq!(
                reason(&signed, &snapshot),
                expected,
                "{agent:?} {delegation:?} {account:?}"
            );
        }
    }

    #[test]
    fn adm_07_a_receiver_off_the_allowlist_is_refused() {
        let (signed, mut snapshot) = passing();
        snapshot.receiver_allowed = false;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::ReceiverNotAllowed));
    }

    #[test]
    fn adm_08_an_instrument_without_a_budget_is_refused() {
        let (signed, mut snapshot) = passing();
        snapshot.has_budget = false;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::NoBudget));
    }

    #[test]
    fn adm_09_expiry_needs_60_s_left_and_at_most_the_maximum_plus_30_s() {
        let (mut signed, snapshot) = passing();
        let longest = FIVE_MINUTES + CLOCK_SKEW_MICROS;
        let cases = [
            (MIN_TIME_LEFT_MICROS, None),
            (MIN_TIME_LEFT_MICROS - 1, Some(Reason::Expired)),
            (0, Some(Reason::Expired)),
            (-1, Some(Reason::Expired)),
            (FIVE_MINUTES, None),
            (longest, None),
            (longest + 1, Some(Reason::ExpiryTooLong)),
        ];
        for (left, expected) in cases {
            signed.expiry_micros = NOW + left;
            assert_eq!(reason(&signed, &snapshot), expected, "{left} µs left");
        }
        // The far future can't overflow the arithmetic.
        signed.expiry_micros = i64::MAX;
        assert_eq!(reason(&signed, &snapshot), Some(Reason::ExpiryTooLong));
    }

    #[test]
    fn adm_10_twenty_live_payments_fill_the_queue() {
        let (signed, mut snapshot) = passing();
        snapshot.live_count = MAX_LIVE_PER_DELEGATION - 1;
        assert_eq!(reason(&signed, &snapshot), None);
        for full in [MAX_LIVE_PER_DELEGATION, MAX_LIVE_PER_DELEGATION + 1] {
            snapshot.live_count = full;
            assert_eq!(reason(&signed, &snapshot), Some(Reason::TooManyPending));
        }
    }

    #[test]
    fn adm_11_the_next_nonce_is_one_past_the_highest_live_and_never_below_the_ledger() {
        assert_eq!(next_nonce(0, None), 0);
        assert_eq!(next_nonce(5, None), 5);
        assert_eq!(next_nonce(5, Some(6)), 7);
        assert_eq!(next_nonce(5, Some(9)), 10);
        // A live payment the ledger has already passed (executed, not yet reconciled).
        assert_eq!(next_nonce(9, Some(6)), 9);
        assert_eq!(next_nonce(7, Some(6)), 7);
    }

    #[test]
    fn adm_11_any_other_nonce_is_refused_and_told_the_right_one() {
        let (mut signed, snapshot) = passing();
        for wrong in [0, 5, 6, 8, 100] {
            signed.nonce = wrong;
            assert_eq!(
                decide(&signed, &snapshot),
                Verdict::Refuse {
                    reason: Reason::WrongNonce,
                    next_nonce: 7
                },
                "nonce {wrong}"
            );
        }
        signed.nonce = 7;
        assert_eq!(decide(&signed, &snapshot), Verdict::Pass { next_nonce: 8 });
    }

    #[test]
    fn adm_12_fees_are_the_quotes_instruments_each_at_least_the_quoted_amount() {
        let (mut signed, mut snapshot) = passing();
        let one_leg = [
            (vec![fee(1, 10)], None),
            (vec![fee(1, 11)], None),
            (vec![fee(1, 9)], Some(Reason::FeeChanged)),
            (vec![], Some(Reason::FeeChanged)),
            (vec![fee(2, 10)], Some(Reason::FeeChanged)),
            (vec![fee(1, 10), fee(2, 1)], Some(Reason::FeeChanged)),
        ];
        for (fees, expected) in one_leg {
            signed.fees = fees;
            assert_eq!(reason(&signed, &snapshot), expected, "{:?}", signed.fees);
        }

        snapshot.quote = vec![fee(1, 10), fee(2, 2)];
        let two_legs = [
            (vec![fee(2, 2), fee(1, 10)], None),
            (vec![fee(1, 10), fee(1, 10)], Some(Reason::FeeChanged)),
            (vec![fee(1, 10)], Some(Reason::FeeChanged)),
        ];
        for (fees, expected) in two_legs {
            signed.fees = fees;
            assert_eq!(reason(&signed, &snapshot), expected, "{:?}", signed.fees);
        }

        // No fee quoted: nothing to sign.
        snapshot.quote.clear();
        signed.fees.clear();
        assert_eq!(reason(&signed, &snapshot), None);
    }
}
