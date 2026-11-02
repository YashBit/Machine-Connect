//! The fields of a v3 payment, each as its own type.
//!
//! Every type checks its value once, when it is built, and can't be built any other
//! way. So a [`PaymentFields`] value is always valid, and turning it into the
//! canonical message cannot fail ("parse, don't validate"). Callers (admission, the
//! SDK) get a precise [`FieldError`] at the edge instead of a bad message later.
//!
//! These types describe the message **format**: they accept everything C8's Daml
//! accepts that we can render unambiguously, nothing more. Product rules, such as
//! "a memo is required", belong to admission (milestone 6), not here.
//!
//! The rules keep the message's field split unique (decision D5): no field before the
//! memo may contain the separator `|`, and the memo comes last, so a `|` inside it is
//! unambiguous. Inside the fees field, `,` separates fees and `:` separates a fee's
//! parts; instrument ids may contain neither, so every fee list renders uniquely
//! (decision D17).

use std::fmt;

use thiserror::Error;

use crate::amount::{Amount, Decimals, PositiveAmount};

/// The longest party id, registration id or instrument id, in bytes: Daml-LF's limit
/// for party identifiers.
pub const MAX_ID_LEN: usize = 255;

/// The longest memo, in bytes of UTF-8 (decision D14).
pub const MAX_MEMO_LEN: usize = 1024;

/// The most decimals a Canton instrument may have: Daml's `Decimal` holds 10, and v3
/// amounts are rendered as `Decimal`.
pub const MAX_CANTON_DECIMALS: u8 = 10;

/// The most fees one payment may sign (decision D18). Liquid Gate quotes the fees, so
/// this bounds our own input; C8's Daml sets no limit we know of.
pub const MAX_SIGNED_FEES: usize = 16;

/// Why a field was refused.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FieldError {
    /// The value is empty.
    #[error("{0} is empty")]
    Empty(&'static str),
    /// The value is longer than its limit.
    #[error("{field} is longer than {max} bytes")]
    TooLong {
        /// Which kind of field.
        field: &'static str,
        /// Its limit in bytes.
        max: usize,
    },
    /// The value contains a character its field may not contain.
    #[error("{field} contains {found:?}, which it may not contain")]
    BadCharacter {
        /// Which kind of field.
        field: &'static str,
        /// The first offending character.
        found: char,
    },
    /// The nonce doesn't fit Daml's `Int` (a signed 64-bit integer).
    #[error("nonce {0} is above Daml's Int range")]
    NonceOutOfRange(u64),
    /// The expiry is zero or negative.
    #[error("expiry must be above zero")]
    BadExpiry,
    /// The instrument has more decimals than Daml's `Decimal` holds.
    #[error("instrument has {0} decimals; Daml's Decimal holds at most {MAX_CANTON_DECIMALS}")]
    TooManyDecimals(u8),
    /// More fees than [`MAX_SIGNED_FEES`].
    #[error("{0} fees is more than the maximum of {MAX_SIGNED_FEES}")]
    TooManyFees(usize),
    /// Two fees in the same instrument. C8's Daml refuses this ("Duplicate fee
    /// instrument in intent"): a signed fee is the total for its instrument.
    #[error("two fees in instrument {0}; one signed fee per instrument")]
    DuplicateFeeInstrument(String),
}

/// Checks one text field: at most `max` bytes, every character `allowed`, and
/// non-empty unless `may_be_empty`.
fn check(
    field: &'static str,
    value: &str,
    may_be_empty: bool,
    max: usize,
    allowed: fn(char) -> bool,
) -> Result<(), FieldError> {
    if value.is_empty() && !may_be_empty {
        return Err(FieldError::Empty(field));
    }
    if value.len() > max {
        return Err(FieldError::TooLong { field, max });
    }
    match value.chars().find(|&c| !allowed(c)) {
        Some(found) => Err(FieldError::BadCharacter { field, found }),
        None => Ok(()),
    }
}

/// Party ids: Daml-LF's party alphabet without the space (letters, digits, `:`, `-`, `_`).
/// No `|` and no `,`, so a party id is safe in every field, fees included.
fn party_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '_')
}

/// Registration ids: any visible ASCII character except the separator.
fn id_char(c: char) -> bool {
    c.is_ascii_graphic() && c != '|'
}

/// Instrument ids: like registration ids, and also without `:` and `,`, which delimit
/// fees (decision D17). Real ids (`Amulet`, `CBTC`, `cETH`) use neither.
fn instrument_id_char(c: char) -> bool {
    id_char(c) && c != ':' && c != ','
}

/// The memo: any character except control characters. `|` is allowed: the memo is last.
fn memo_char(c: char) -> bool {
    !c.is_control()
}

/// Defines a checked text type. One definition, four types (P3).
macro_rules! text_field {
    ($(#[$doc:meta])* $name:ident, $label:literal, $may_be_empty:expr, $max:expr, $allowed:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        pub struct $name(String);

        impl $name {
            /// Checks and wraps the value.
            pub fn new(value: impl Into<String>) -> Result<Self, FieldError> {
                let value = value.into();
                check($label, &value, $may_be_empty, $max, $allowed)?;
                Ok(Self(value))
            }

            /// The value as text.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

text_field!(
    /// A Canton party id, such as `alice::1220ab…`.
    PartyId, "party id", false, MAX_ID_LEN, party_char
);
text_field!(
    /// The registration id of an agent's delegation; new for every registration.
    RegistrationId, "registration id", false, MAX_ID_LEN, id_char
);
text_field!(
    /// An instrument id, such as `Amulet` for CC.
    InstrumentId, "instrument id", false, MAX_ID_LEN, instrument_id_char
);
text_field!(
    /// The payment's purpose: signed, last in the message. May be empty in the
    /// format (C8's own vector signs an empty memo); admission requires one.
    Memo, "memo", true, MAX_MEMO_LEN, memo_char
);

impl Memo {
    /// True when the memo is empty. Admission refuses such payments (BUILD_README §2).
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The delegation nonce a payment consumes. Fits Daml's `Int`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Nonce(u64);

impl Nonce {
    /// Refuses values above `i64::MAX`.
    pub const fn new(value: u64) -> Result<Self, FieldError> {
        if value > i64::MAX as u64 {
            Err(FieldError::NonceOutOfRange(value))
        } else {
            Ok(Nonce(value))
        }
    }

    /// The nonce.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A payment's expiry: microseconds since the Unix epoch (Daml `Time`), above zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExpiryMicros(i64);

impl ExpiryMicros {
    /// Refuses zero and negative values.
    pub const fn new(micros: i64) -> Result<Self, FieldError> {
        if micros <= 0 {
            Err(FieldError::BadExpiry)
        } else {
            Ok(ExpiryMicros(micros))
        }
    }

    /// Microseconds since the Unix epoch.
    pub const fn get(self) -> i64 {
        self.0
    }
}

/// A Canton instrument: its admin party, its id, and its decimals (at most 10).
/// The decimals travel with the instrument, so an amount is always read at the right
/// scale.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Instrument {
    admin: PartyId,
    id: InstrumentId,
    decimals: Decimals,
}

impl Instrument {
    /// Refuses more decimals than Daml's `Decimal` holds.
    pub fn new(admin: PartyId, id: InstrumentId, decimals: Decimals) -> Result<Self, FieldError> {
        if decimals.get() > MAX_CANTON_DECIMALS {
            return Err(FieldError::TooManyDecimals(decimals.get()));
        }
        Ok(Instrument {
            admin,
            id,
            decimals,
        })
    }

    /// The instrument's admin party.
    pub fn admin(&self) -> &PartyId {
        &self.admin
    }

    /// The instrument id.
    pub fn id(&self) -> &InstrumentId {
        &self.id
    }

    /// The instrument's decimals.
    pub fn decimals(&self) -> Decimals {
        self.decimals
    }
}

/// One fee the sender agreed to, quoted by Liquid Gate before signing. It may be in a
/// different instrument from the payment (a CBTC payment with a CC fee).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SignedFee {
    /// The fee's instrument.
    pub instrument: Instrument,
    /// The fee amount; may be zero.
    pub amount: Amount,
}

impl SignedFee {
    /// `admin:id:amount`, the amount rendered like Daml's `show @Decimal`. Matches
    /// `SignedFee.canonical` in wallet-backend and `renderSignedFees` in C8's Daml.
    pub fn render(&self) -> String {
        format!(
            "{}:{}:{}",
            self.instrument.admin().as_str(),
            self.instrument.id().as_str(),
            self.amount.to_daml_show(self.instrument.decimals())
        )
    }
}

/// The fees a payment signs, in order, at most [`MAX_SIGNED_FEES`], at most one per
/// instrument. Order is part of the signed message.
///
/// On-ledger (`SignedTransferDelegation_Execute`), each signed fee is the exact total
/// the provider may charge in that instrument: the provider's fee legs in it must sum
/// to the signed amount, and it may charge nothing in an instrument not signed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct SignedFees(Vec<SignedFee>);

impl SignedFees {
    /// No fees: renders as an empty field.
    pub const NONE: SignedFees = SignedFees(Vec::new());

    /// Refuses more than [`MAX_SIGNED_FEES`] fees, and two fees in one instrument.
    pub fn new(fees: Vec<SignedFee>) -> Result<Self, FieldError> {
        if fees.len() > MAX_SIGNED_FEES {
            return Err(FieldError::TooManyFees(fees.len()));
        }
        for (i, fee) in fees.iter().enumerate() {
            let (admin, id) = (fee.instrument.admin(), fee.instrument.id());
            if fees[..i]
                .iter()
                .any(|f| f.instrument.admin() == admin && f.instrument.id() == id)
            {
                return Err(FieldError::DuplicateFeeInstrument(format!("{admin}:{id}")));
            }
        }
        Ok(SignedFees(fees))
    }

    /// The fees, in signed order.
    pub fn as_slice(&self) -> &[SignedFee] {
        &self.0
    }

    /// Each fee rendered, joined by `,`; empty when there are none. Matches
    /// `render_signed_fees` in wallet-backend.
    pub fn render(&self) -> String {
        self.0
            .iter()
            .map(SignedFee::render)
            .collect::<Vec<_>>()
            .join(",")
    }
}

/// Every field of a v3 payment, in message order. Always valid: each field's type
/// checked it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PaymentFields {
    /// The organisation's party (the delegation's `user`).
    pub sender: PartyId,
    /// C8's validator party.
    pub provider: PartyId,
    /// The delegation's registration id.
    pub registration_id: RegistrationId,
    /// The receiver's party.
    pub receiver: PartyId,
    /// What the payment moves; above zero.
    pub amount: PositiveAmount,
    /// The instrument: admin, id and decimals.
    pub instrument: Instrument,
    /// The fees the sender agreed to; may be none.
    pub fees: SignedFees,
    /// The delegation nonce this payment consumes.
    pub nonce: Nonce,
    /// When the payment stops being valid.
    pub expiry: ExpiryMicros,
    /// The payment's purpose; may be empty here, required at admission.
    pub memo: Memo,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn cc() -> Instrument {
        Instrument::new(
            PartyId::new("dso-party").unwrap(),
            InstrumentId::new("Amulet").unwrap(),
            Decimals::DAML_DECIMAL,
        )
        .unwrap()
    }

    #[test]
    fn fld_01_ids_with_bad_characters_length_or_emptiness_are_refused() {
        assert_eq!(PartyId::new(""), Err(FieldError::Empty("party id")));
        assert!(matches!(
            PartyId::new("x".repeat(MAX_ID_LEN + 1)),
            Err(FieldError::TooLong { .. })
        ));
        for bad in [
            "alice|x", "alice x", "alice\n", "alicé", "alice.x", "alice,x",
        ] {
            assert!(
                matches!(PartyId::new(bad), Err(FieldError::BadCharacter { .. })),
                "{bad:?}"
            );
        }
        assert!(PartyId::new("org-1::1220aaaa").is_ok());
        assert!(PartyId::new("x".repeat(MAX_ID_LEN)).is_ok());

        assert!(matches!(
            RegistrationId::new("reg|1"),
            Err(FieldError::BadCharacter { found: '|', .. })
        ));
        assert!(RegistrationId::new("reg-0001/a.b").is_ok());
        assert!(InstrumentId::new("Amulet").is_ok());
        assert!(InstrumentId::new("cETH").is_ok());
        for (bad, found) in [
            ("Amu let", ' '),
            ("Amu|let", '|'),
            ("Amu:let", ':'),
            ("Amu,let", ','),
        ] {
            assert_eq!(
                InstrumentId::new(bad),
                Err(FieldError::BadCharacter {
                    field: "instrument id",
                    found
                }),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn fld_01_memo_may_be_empty_or_contain_the_separator_but_not_control_characters() {
        assert!(Memo::new("Dataset licence | invoice 42 · café ✓").is_ok());
        let empty = Memo::new("").unwrap();
        assert!(
            empty.is_empty(),
            "the format allows an empty memo; admission does not"
        );
        assert!(matches!(
            Memo::new("line\nbreak"),
            Err(FieldError::BadCharacter { found: '\n', .. })
        ));
        assert!(matches!(
            Memo::new("é".repeat(MAX_MEMO_LEN / 2 + 1)),
            Err(FieldError::TooLong { .. })
        ));
    }

    #[test]
    fn fld_02_nonce_expiry_and_decimals_stay_in_range() {
        assert!(Nonce::new(i64::MAX as u64).is_ok());
        assert_eq!(
            Nonce::new(i64::MAX as u64 + 1),
            Err(FieldError::NonceOutOfRange(i64::MAX as u64 + 1))
        );
        assert_eq!(ExpiryMicros::new(0), Err(FieldError::BadExpiry));
        assert_eq!(ExpiryMicros::new(-5), Err(FieldError::BadExpiry));
        assert!(ExpiryMicros::new(1).is_ok());

        let admin = PartyId::new("dso::1220dddd").unwrap();
        let id = InstrumentId::new("Amulet").unwrap();
        assert!(Instrument::new(admin.clone(), id.clone(), Decimals::DAML_DECIMAL).is_ok());
        assert_eq!(
            Instrument::new(admin, id, Decimals::new(11).unwrap()),
            Err(FieldError::TooManyDecimals(11))
        );
    }

    #[test]
    fn fld_03_fees_render_as_admin_id_amount_joined_by_commas() {
        let fee = |amount: &str| SignedFee {
            instrument: cc(),
            amount: Amount::parse(amount, Decimals::DAML_DECIMAL).unwrap(),
        };
        assert_eq!(SignedFees::NONE.render(), "");
        assert_eq!(
            SignedFees::new(vec![fee("0.01")]).unwrap().render(),
            "dso-party:Amulet:0.01"
        );
        let cbtc_fee = SignedFee {
            instrument: Instrument::new(
                PartyId::new("cbtc-network").unwrap(),
                InstrumentId::new("CBTC").unwrap(),
                Decimals::new(8).unwrap(),
            )
            .unwrap(),
            amount: Amount::parse("0.00001", Decimals::new(8).unwrap()).unwrap(),
        };
        assert_eq!(
            SignedFees::new(vec![fee("2.5"), cbtc_fee])
                .unwrap()
                .render(),
            "dso-party:Amulet:2.5,cbtc-network:CBTC:0.00001"
        );
        // A party id with `::` stays readable: id and amount never contain `:`.
        let real = SignedFee {
            instrument: Instrument::new(
                PartyId::new("DSO::1220be58").unwrap(),
                InstrumentId::new("Amulet").unwrap(),
                Decimals::DAML_DECIMAL,
            )
            .unwrap(),
            amount: Amount::parse("2.5", Decimals::DAML_DECIMAL).unwrap(),
        };
        assert_eq!(real.render(), "DSO::1220be58:Amulet:2.5");
    }

    #[test]
    fn fld_03_at_most_sixteen_fees_one_per_instrument() {
        let fee_in = |id: String| SignedFee {
            instrument: Instrument::new(
                PartyId::new("dso-party").unwrap(),
                InstrumentId::new(id).unwrap(),
                Decimals::DAML_DECIMAL,
            )
            .unwrap(),
            amount: Amount::ZERO,
        };
        let distinct = |n: usize| (0..n).map(|i| fee_in(format!("T{i}"))).collect::<Vec<_>>();
        assert!(SignedFees::new(distinct(MAX_SIGNED_FEES)).is_ok());
        assert_eq!(
            SignedFees::new(distinct(MAX_SIGNED_FEES + 1)),
            Err(FieldError::TooManyFees(MAX_SIGNED_FEES + 1))
        );
        let cc_fee = SignedFee {
            instrument: cc(),
            amount: Amount::ZERO,
        };
        assert_eq!(
            SignedFees::new(vec![cc_fee.clone(), fee_in("CBTC".into()), cc_fee]),
            Err(FieldError::DuplicateFeeInstrument(
                "dso-party:Amulet".into()
            ))
        );
    }
}
