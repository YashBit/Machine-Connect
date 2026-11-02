//! Scenario MSG-02: two different payments never produce the same message.
//!
//! The proof is constructive: for random payments, including memos full of `|` and
//! lists of fees, the message splits back into exactly the fields it was built from,
//! every fee splits back into its admin, id and amount, and every amount parses back
//! to the same value. A message that can always be decoded can't be shared by two
//! different payments.

#![allow(clippy::unwrap_used, missing_docs)]

use lg_core::canton_v3::{
    ExpiryMicros, Instrument, InstrumentId, Memo, Nonce, PREFIX, PartyId, PaymentFields,
    RegistrationId, SignedFee, SignedFees, canonical_message,
};
use lg_core::{Amount, Decimals, PositiveAmount};
use proptest::prelude::*;

const PARTY: &str = "[A-Za-z0-9:_-]{1,40}";
const ID: &str = "[!-{}~]{1,40}"; // visible ASCII except `|`
const INSTRUMENT_ID: &str = "[!-+--9;-{}~]{1,20}"; // visible ASCII except `|`, `:` and `,`
const MEMO: &str = "[a-z| é✓]{0,40}";

fn fee() -> impl Strategy<Value = SignedFee> {
    (PARTY, INSTRUMENT_ID, 0u8..=10, 0i128..=10i128.pow(20)).prop_map(|(admin, id, dec, units)| {
        SignedFee {
            instrument: Instrument::new(
                PartyId::new(admin).unwrap(),
                InstrumentId::new(id).unwrap(),
                Decimals::new(dec).unwrap(),
            )
            .unwrap(),
            amount: Amount::from_units(units).unwrap(),
        }
    })
}

fn payment() -> impl Strategy<Value = PaymentFields> {
    (
        (PARTY, PARTY, ID, PARTY, PARTY, INSTRUMENT_ID),
        (
            1i128..=10i128.pow(30),
            prop::collection::vec(fee(), 0..=3).prop_filter("one fee per instrument", |fees| {
                fees.iter().enumerate().all(|(i, f)| {
                    fees[..i].iter().all(|g| {
                        g.instrument.admin() != f.instrument.admin()
                            || g.instrument.id() != f.instrument.id()
                    })
                })
            }),
            0u8..=10,
        ),
        (0u64..=i64::MAX as u64, 1i64..=i64::MAX, MEMO),
    )
        .prop_map(
            |(
                (sender, provider, reg, receiver, admin, inst),
                (amt, fees, dec),
                (nonce, exp, memo),
            )| {
                let decimals = Decimals::new(dec).unwrap();
                PaymentFields {
                    sender: PartyId::new(sender).unwrap(),
                    provider: PartyId::new(provider).unwrap(),
                    registration_id: RegistrationId::new(reg).unwrap(),
                    receiver: PartyId::new(receiver).unwrap(),
                    amount: PositiveAmount::new(Amount::from_units(amt).unwrap()).unwrap(),
                    instrument: Instrument::new(
                        PartyId::new(admin).unwrap(),
                        InstrumentId::new(inst).unwrap(),
                        decimals,
                    )
                    .unwrap(),
                    fees: SignedFees::new(fees).unwrap(),
                    nonce: Nonce::new(nonce).unwrap(),
                    expiry: ExpiryMicros::new(exp).unwrap(),
                    memo: Memo::new(memo).unwrap(),
                }
            },
        )
}

proptest! {
    #[test]
    fn msg_02_every_message_decodes_back_to_its_payment(p in payment()) {
        let message = canonical_message(&p);
        let parts: Vec<&str> = message.splitn(12, '|').collect();
        prop_assert_eq!(parts.len(), 12);
        let d = p.instrument.decimals();

        prop_assert_eq!(parts[0], PREFIX);
        prop_assert_eq!(parts[1], p.sender.as_str());
        prop_assert_eq!(parts[2], p.provider.as_str());
        prop_assert_eq!(parts[3], p.registration_id.as_str());
        prop_assert_eq!(parts[4], p.receiver.as_str());
        prop_assert_eq!(Amount::parse(parts[5], d).unwrap(), p.amount.get());
        prop_assert_eq!(parts[6], p.instrument.admin().as_str());
        prop_assert_eq!(parts[7], p.instrument.id().as_str());
        // Fees: split on `,`, then each fee from the right on `:` (admin may contain `::`).
        let fees = p.fees.as_slice();
        let segments: Vec<&str> = if parts[8].is_empty() { vec![] } else { parts[8].split(',').collect() };
        prop_assert_eq!(segments.len(), fees.len());
        for (segment, fee) in segments.iter().zip(fees) {
            let mut pieces = segment.rsplitn(3, ':');
            let (amount, id, admin) = (pieces.next().unwrap(), pieces.next().unwrap(), pieces.next().unwrap());
            prop_assert_eq!(admin, fee.instrument.admin().as_str());
            prop_assert_eq!(id, fee.instrument.id().as_str());
            prop_assert_eq!(Amount::parse(amount, fee.instrument.decimals()).unwrap(), fee.amount);
        }
        prop_assert_eq!(parts[9].parse::<u64>().unwrap(), p.nonce.get());
        prop_assert_eq!(parts[10].parse::<i64>().unwrap(), p.expiry.get());
        prop_assert_eq!(parts[11], p.memo.as_str());
    }

    #[test]
    fn msg_02_changing_any_one_field_changes_the_message(p in payment(), extra in "[a-z]{1,3}") {
        let base = canonical_message(&p);
        let mut q = p.clone();
        q.memo = Memo::new(format!("{}{extra}", p.memo.as_str())).unwrap();
        prop_assert_ne!(canonical_message(&q), base.clone());
        let mut q = p.clone();
        q.nonce = Nonce::new(p.nonce.get() ^ 1).unwrap();
        prop_assert_ne!(canonical_message(&q), base.clone());
        let mut q = p.clone();
        q.receiver = PartyId::new(format!("{}{extra}", p.receiver.as_str())).unwrap();
        prop_assert_ne!(canonical_message(&q), base);
    }
}
